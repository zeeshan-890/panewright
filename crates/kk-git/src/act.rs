//! Changing a repository. The caller makes sure that one thing happens at a time.

use std::path::{Path, PathBuf};

use kk_ipc::{GitAct, GitDoing};

use crate::look::{blob, checked, status};
use crate::run::{feed, literal, read, with_paths, write};
use crate::{GitError, Repository, github};

/// A name from the user becomes an argument, so it must not look like an option.
pub(crate) fn name(text: &str) -> Result<&str, GitError> {
    let text = text.trim();
    if text.is_empty() || text.starts_with('-') || text.contains(['\0', '\n']) {
        return Err(GitError::Refused(format!("'{text}' is not a name Git accepts.")));
    }
    Ok(text)
}

fn refused<T>(text: &str) -> Result<T, GitError> {
    Err(GitError::Refused(text.into()))
}

/// Does one thing. Returns what the user should read afterwards, if there is something.
pub async fn act(place: &Repository, act: GitAct) -> Result<Option<String>, GitError> {
    let root = place.root.as_path();
    match act {
        GitAct::Init => {} // needs no repository, so the caller does it
        GitAct::Stage { paths } => with_paths(root, &["add", "--all"], &paths).await?,
        GitAct::Unstage { paths } => {
            let begun = read(root, &["rev-parse", "--verify", "HEAD"]).await.is_ok();
            let args: &[&str] =
                if begun { &["reset", "--quiet"] } else { &["rm", "--cached", "--quiet", "-r"] };
            with_paths(root, args, &paths).await?;
        }
        GitAct::Discard { paths } => discard(place, &paths).await?,
        GitAct::StageText { path, text } => stage_text(root, &path, &text).await?,
        GitAct::Commit { message, all, amend } => commit(root, &message, all, amend).await?,
        GitAct::Fetch => drop(write(root, &["fetch", "--all", "--prune"]).await?),
        GitAct::Pull => drop(write(root, &["pull"]).await?),
        GitAct::Push => push(place).await?,
        GitAct::Switch { branch } => {
            let branch = name(&branch)?;
            let known = format!("refs/heads/{branch}");
            let local = read(root, &["show-ref", "--verify", "--quiet", &known]).await.is_ok();
            // A branch that is only on a server gets a local one that follows it.
            let args: &[&str] =
                if local { &["switch", branch] } else { &["switch", "--track", branch] };
            write(root, args).await?;
        }
        GitAct::CreateBranch { name: new } => {
            write(root, &["switch", "--create", name(&new)?]).await?;
        }
        GitAct::DeleteBranch { name: old, force } => {
            write(root, &["branch", if force { "-D" } else { "-d" }, name(&old)?]).await?;
        }
        GitAct::Merge { branch } => drop(write(root, &["merge", name(&branch)?]).await?),
        GitAct::Continue => {
            let args: &[&str] = match status(place).await?.doing {
                Some(GitDoing::Merge) => &["commit", "--no-edit"],
                Some(GitDoing::Rebase) => &["rebase", "--continue"],
                Some(GitDoing::CherryPick) => &["cherry-pick", "--continue"],
                Some(GitDoing::Revert) => &["revert", "--continue"],
                None => return Ok(None),
            };
            write(root, args).await?;
        }
        GitAct::Abort => {
            let what = match status(place).await?.doing {
                Some(GitDoing::Merge) => "merge",
                Some(GitDoing::Rebase) => "rebase",
                Some(GitDoing::CherryPick) => "cherry-pick",
                Some(GitDoing::Revert) => "revert",
                None => return Ok(None),
            };
            write(root, &[what, "--abort"]).await?;
        }
        GitAct::TakeSide { paths, ours } => {
            let side = if ours { "--ours" } else { "--theirs" };
            with_paths(root, &["checkout", side], &paths).await?;
            with_paths(root, &["add"], &paths).await?;
        }
        GitAct::Stash { message } => {
            let mut args = vec!["stash", "push", "--include-untracked"];
            if !message.trim().is_empty() {
                args.extend(["--message", message.trim()]);
            }
            write(root, &args).await?;
        }
        GitAct::ApplyStash { index, drop } => {
            let which = format!("stash@{{{index}}}");
            write(root, &["stash", if drop { "pop" } else { "apply" }, &which]).await?;
        }
        GitAct::DropStash { index } => {
            write(root, &["stash", "drop", &format!("stash@{{{index}}}")]).await?;
        }
        GitAct::RevertCommit { id } => {
            write(root, &["revert", "--no-edit", checked(&id)?]).await?;
        }
        GitAct::CherryPick { id } => drop(write(root, &["cherry-pick", checked(&id)?]).await?),
        GitAct::CreatePullRequest { title, text, draft } => {
            push(place).await?;
            return github::create_pull_request(root, &title, &text, draft).await.map(Some);
        }
        GitAct::CheckOutPullRequest { number } => github::check_out(root, number).await?,
    }
    Ok(None)
}

/// Makes a folder a repository.
pub async fn init(folder: &Path) -> Result<(), GitError> {
    write(folder, &["init"]).await.map(drop)
}

async fn commit(root: &Path, message: &str, all: bool, amend: bool) -> Result<(), GitError> {
    let empty = message.trim().is_empty();
    if empty && !amend {
        return refused("Write a message for the commit first.");
    }
    if all {
        write(root, &["add", "--all"]).await?;
    }
    let mut args = vec!["commit", "--quiet"];
    if amend {
        args.push("--amend");
    }
    if empty {
        args.push("--no-edit"); // keeps the message it has
        return write(root, &args).await.map(drop);
    }
    args.push("--file=-");
    feed(root, &args, message.as_bytes()).await.map(drop)
}

/// Pushes the current branch, and creates it on the server if it is not there.
async fn push(place: &Repository) -> Result<(), GitError> {
    let root = place.root.as_path();
    let now = status(place).await?;
    let Some(branch) = now.branch else {
        return refused("No branch is checked out, so nothing can be pushed.");
    };
    if now.upstream.is_some() {
        return write(root, &["push"]).await.map(drop);
    }
    let remotes = read(root, &["remote"]).await?;
    let remote = remotes.lines().find(|name| *name == "origin").or(remotes.lines().next());
    let Some(remote) = remote else {
        return refused("This repository has no server to push to. Add one with 'git remote add'.");
    };
    write(root, &["push", "--set-upstream", remote, &branch]).await.map(drop)
}

/// Goes back to what is staged. The versions on disk go to the Recycle Bin first, because Git
/// has no copy of them.
async fn discard(place: &Repository, paths: &[String]) -> Result<(), GitError> {
    let now = status(place).await?;
    // Paths are taken from Git's own list, so they are inside the repository.
    let wanted: Vec<_> = now
        .files
        .into_iter()
        .filter(|file| file.changed.is_some() && paths.contains(&file.path))
        .collect();
    if wanted.iter().any(|file| file.conflict) {
        return refused("Solve the conflict in this file first.");
    }
    let known = wanted.iter().filter(|file| file.changed != Some('U'));
    let known: Vec<String> = known.map(|file| file.path.clone()).collect();
    let root = place.root.clone();
    let recycle = move || {
        for file in wanted {
            let full = root.join(file.path).to_string_lossy().replace('/', "\\");
            let full = PathBuf::from(full);
            if full.is_file() {
                kk_platform::recycle(&full)?;
            }
        }
        std::io::Result::Ok(())
    };
    let failed = |error| GitError::Failed("Moving to the Recycle Bin".into(), error);
    let done = tokio::task::spawn_blocking(recycle).await;
    done.map_err(|error| failed(std::io::Error::other(error)))?.map_err(failed)?;
    with_paths(&place.root, &["restore", "--worktree"], &known).await
}

/// Puts a text into the index. Used to stage or unstage some parts of a file.
async fn stage_text(root: &Path, path: &str, text: &str) -> Result<(), GitError> {
    let source = match blob(root, &format!(":{path}")).await? {
        Some(bytes) => Some(bytes),
        None => blob(root, &format!("HEAD:{path}")).await?,
    };
    let Some(source) = source else {
        return refused("Git does not know this file yet, so stage all of it.");
    };
    let source = String::from_utf8(source).map_err(|_| GitError::NotText)?;
    // The window knows only `\n`. The repository may contain something else, which must stay.
    let crlf = source.matches("\r\n").count() * 2 > source.matches('\n').count();
    let mut text = if crlf { text.replace('\n', "\r\n") } else { text.to_owned() };
    if source.starts_with('\u{feff}') {
        text.insert(0, '\u{feff}');
    }
    let args = ["hash-object", "-w", "--stdin", "--no-filters"];
    let id = feed(root, &args, text.as_bytes()).await?;
    let listed = read(root, &["ls-files", "--stage", "--", &literal(path)]).await?;
    let mode = listed.split(' ').next().filter(|mode| mode.starts_with("100"));
    let entry = format!("{} {}\t{path}\0", mode.unwrap_or("100644"), id.trim());
    feed(root, &["update-index", "-z", "--index-info"], entry.as_bytes()).await.map(drop)
}
