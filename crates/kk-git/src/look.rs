//! Reading a repository. Nothing here changes it.

use std::path::Path;

use kk_ipc::{
    GitBranch, GitCommit, GitCompare, GitDetails, GitDoing, GitFile, GitSides, GitStash, GitStatus,
};

use crate::run::{literal, read, read_bytes};
use crate::{GitError, Repository};

const MAX_FILES: usize = 5000;
/// The same limit as in the editor.
const MAX_TEXT: usize = 5 * 1024 * 1024;
/// How much of a change Claude reads to write a message about it.
const MAX_CHANGE: usize = 60_000;
const PAGE: &str = "--max-count=100";
/// Separates fields. It cannot be in a name or a subject.
const UNIT: char = '\x1f';

pub async fn status(place: &Repository) -> Result<GitStatus, GitError> {
    let args =
        ["status", "--porcelain=v2", "-z", "--branch", "--show-stash", "--untracked-files=all"];
    let (text, remotes) = tokio::join!(read(&place.root, &args), read(&place.root, &["remote"]));
    let mut status = parse_status(&text?);
    status.inside.clone_from(&place.inside);
    status.remote = !remotes?.trim().is_empty();
    status.doing = doing(&place.git).await;
    Ok(status)
}

async fn doing(git: &Path) -> Option<GitDoing> {
    let signs = [
        ("rebase-merge", GitDoing::Rebase),
        ("rebase-apply", GitDoing::Rebase),
        ("MERGE_HEAD", GitDoing::Merge),
        ("CHERRY_PICK_HEAD", GitDoing::CherryPick),
        ("REVERT_HEAD", GitDoing::Revert),
    ];
    for (name, doing) in signs {
        if tokio::fs::try_exists(git.join(name)).await.unwrap_or(false) {
            return Some(doing);
        }
    }
    None
}

/// Reads the output of `git status --porcelain=v2 -z`.
fn parse_status(text: &str) -> GitStatus {
    let mut status = GitStatus::default();
    let mut parts = text.split('\0').filter(|part| !part.is_empty());
    while let Some(part) = parts.next() {
        let Some((kind, rest)) = part.split_once(' ') else { continue };
        let letter = |at: usize| rest.chars().nth(at).filter(|letter| *letter != '.');
        // The path is the last field and can contain spaces.
        let path = |fields: usize| rest.splitn(fields, ' ').nth(fields - 1).unwrap_or_default();
        let file = |path: &str, from, staged, changed| GitFile {
            path: path.to_owned(),
            from,
            staged,
            changed,
            conflict: changed == Some('!'),
        };
        let file = match kind {
            "#" => {
                header(&mut status, rest);
                continue;
            }
            "1" => file(path(8), None, letter(0), letter(1)),
            // A renamed file. The old path is a part of its own.
            "2" => file(path(9), parts.next().map(str::to_owned), letter(0), letter(1)),
            "u" => file(path(10), None, None, Some('!')),
            "?" => file(rest, None, None, Some('U')),
            _ => continue,
        };
        if status.files.len() >= MAX_FILES {
            status.more = true;
        } else if !file.path.is_empty() {
            status.files.push(file);
        }
    }
    status
}

fn header(status: &mut GitStatus, line: &str) {
    let Some((name, value)) = line.split_once(' ') else { return };
    let number = |text: &str| text.trim_start_matches(['+', '-']).parse().unwrap_or(0);
    match name {
        "branch.oid" => status.commit = (value != "(initial)").then(|| value.to_owned()),
        "branch.head" => status.branch = (value != "(detached)").then(|| value.to_owned()),
        "branch.upstream" => status.upstream = Some(value.to_owned()),
        "branch.ab" => {
            if let Some((ahead, behind)) = value.split_once(' ') {
                (status.ahead, status.behind) = (number(ahead), number(behind));
            }
        }
        "stash" => status.stashes = number(value),
        _ => {}
    }
}

/// A version of a file, or `None` if it does not exist there.
pub async fn blob(root: &Path, name: &str) -> Result<Option<Vec<u8>>, GitError> {
    match read_bytes(root, &["cat-file", "blob", name]).await {
        Ok(bytes) => Ok(Some(bytes)),
        // Git has no own code for this, only texts such as "does not exist in 'HEAD'".
        Err(GitError::Refused(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

/// An id from the window becomes an argument, so it must not look like an option.
pub fn checked(id: &str) -> Result<&str, GitError> {
    let plain = !id.is_empty() && id.chars().all(|letter| letter.is_ascii_hexdigit());
    plain.then_some(id).ok_or_else(|| GitError::Refused(format!("'{id}' is not a commit.")))
}

pub async fn compare(
    place: &Repository,
    path: &str,
    from: Option<&str>,
    which: &GitCompare,
) -> Result<GitSides, GitError> {
    let root = &place.root;
    let old = from.unwrap_or(path);
    let (before, after) = match which {
        GitCompare::Work => {
            let outside = |part: &str| part.is_empty() || part == ".." || part.contains(':');
            if path.split(['/', '\\']).any(outside) {
                return Err(GitError::Refused(format!("'{path}' is not in the repository.")));
            }
            let file = tokio::fs::read(root.join(path)).await.ok();
            (blob(root, &format!(":{path}")).await?, file)
        }
        GitCompare::Staged => {
            (blob(root, &format!("HEAD:{old}")).await?, blob(root, &format!(":{path}")).await?)
        }
        GitCompare::Commit { id } => {
            let id = checked(id)?;
            let before = blob(root, &format!("{id}^:{old}")).await?;
            (before, blob(root, &format!("{id}:{path}")).await?)
        }
    };
    let text = |bytes: Option<Vec<u8>>| match bytes {
        None => Ok(None),
        Some(bytes) if bytes.len() > MAX_TEXT || bytes.contains(&0) => Err(()),
        Some(bytes) => String::from_utf8(bytes).map(|text| Some(to_lf(&text))).map_err(drop),
    };
    Ok(match (text(before), text(after)) {
        (Ok(before), Ok(after)) => GitSides { before, after, binary: false },
        _ => GitSides { binary: true, ..GitSides::default() },
    })
}

fn to_lf(text: &str) -> String {
    text.trim_start_matches('\u{feff}').replace("\r\n", "\n")
}

pub async fn history(
    place: &Repository,
    skip: u32,
    path: Option<&str>,
) -> Result<Vec<GitCommit>, GitError> {
    let skip = format!("--skip={skip}");
    let mut args = vec!["log", "-z", PAGE, &skip, "--format=%H%x1f%P%x1f%an%x1f%at%x1f%D%x1f%s"];
    let path = path.map(literal);
    if let Some(path) = &path {
        args.extend(["--", path]);
    }
    let text = match read(&place.root, &args).await {
        Err(GitError::Refused(text)) if text.contains("does not have any commits") => String::new(),
        other => other?,
    };
    let commit = |line: &str| {
        let mut fields = line.splitn(6, UNIT);
        Some(GitCommit {
            id: fields.next()?.to_owned(),
            parents: fields.next()?.split_whitespace().map(str::to_owned).collect(),
            author: fields.next()?.to_owned(),
            time: fields.next()?.parse().ok()?,
            refs: {
                let names = fields.next()?.split(", ").filter(|name| !name.is_empty());
                names.map(str::to_owned).collect()
            },
            subject: fields.next()?.to_owned(),
        })
    };
    Ok(text.split('\0').filter_map(commit).collect())
}

pub async fn details(place: &Repository, id: &str) -> Result<GitDetails, GitError> {
    let id = checked(id)?;
    let files = ["show", "-z", "-M", "--first-parent", "-m", "--name-status", "--format=", id];
    let message = ["show", "-s", "--format=%B", id];
    let (files, message) = tokio::join!(read(&place.root, &files), read(&place.root, &message));
    Ok(GitDetails { message: message?.trim().to_owned(), files: parse_names(&files?) })
}

/// Reads `--name-status -z`: a letter and a path, or a letter and two paths.
fn parse_names(text: &str) -> Vec<GitFile> {
    let mut parts = text.split('\0').map(|part| part.trim_start_matches('\n'));
    let mut files = Vec::new();
    while let Some(letter) = parts.by_ref().find(|part| !part.is_empty()) {
        let staged = letter.chars().next();
        let renamed = matches!(staged, Some('R' | 'C'));
        let from = if renamed { parts.next().map(str::to_owned) } else { None };
        let Some(path) = parts.next() else { break };
        if files.len() < MAX_FILES {
            let path = path.to_owned();
            files.push(GitFile { path, from, staged, changed: None, conflict: false });
        }
    }
    files
}

pub async fn branches(place: &Repository) -> Result<Vec<GitBranch>, GitError> {
    let args = [
        "for-each-ref",
        "--count=500",
        "--sort=-committerdate",
        "--format=%(refname)%1f%(HEAD)%1f%(symref)%1f%(subject)",
        "refs/heads",
        "refs/remotes",
    ];
    let text = read(&place.root, &args).await?;
    let branch = |line: &str| {
        let mut fields = line.splitn(4, UNIT);
        let (name, head, symref) = (fields.next()?, fields.next()?, fields.next()?);
        let (short, remote) = match name.strip_prefix("refs/heads/") {
            Some(short) => (short, false),
            None => (name.strip_prefix("refs/remotes/")?, true),
        };
        // `origin/HEAD` only points at another branch.
        symref.is_empty().then(|| GitBranch {
            name: short.to_owned(),
            remote,
            current: head == "*",
            subject: fields.next().unwrap_or_default().to_owned(),
        })
    };
    Ok(text.lines().filter_map(branch).collect())
}

pub async fn stashes(place: &Repository) -> Result<Vec<GitStash>, GitError> {
    let text = read(&place.root, &["stash", "list", PAGE, "--format=%at%x1f%gs"]).await?;
    let stash = |(index, line): (usize, &str)| {
        let (time, text) = line.split_once(UNIT)?;
        Some(GitStash { index: index as u32, time: time.parse().ok()?, text: text.to_owned() })
    };
    Ok(text.lines().enumerate().filter_map(stash).collect())
}

/// What the next commit would contain, as Claude reads it: the staged changes, or all of them.
pub async fn to_commit(place: &Repository) -> Result<String, GitError> {
    let root = &place.root;
    let common = ["diff", "--no-ext-diff", "--no-textconv", "-M", "--stat", "--patch"];
    let staged: Vec<&str> = common.into_iter().chain(["--cached"]).collect();
    let mut text = read(root, &staged).await?;
    if text.trim().is_empty() {
        text = read(root, &common).await?;
        let new = read(root, &["ls-files", "--others", "--exclude-standard"]).await?;
        if !new.trim().is_empty() {
            let names: Vec<&str> = new.lines().take(200).collect();
            text.push_str(&format!("\nNew files:\n{}\n", names.join("\n")));
        }
    }
    if text.trim().is_empty() {
        return Err(GitError::Refused("There is nothing to commit.".into()));
    }
    Ok(text.chars().take(MAX_CHANGE).collect())
}

#[cfg(test)]
#[allow(clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn a_status_is_read() {
        let text = [
            "# branch.oid 1234",
            "# branch.head main",
            "# branch.upstream origin/main",
            "# branch.ab +2 -1",
            "# stash 3",
            "1 .M N... 100644 100644 100644 aa bb src/a b.ts",
            "1 A. N... 000000 100644 100644 aa bb new.ts",
            "2 R. N... 100644 100644 100644 aa bb R100 to.ts",
            "from.ts",
            "u UU N... 100644 100644 100644 100644 a b c both.ts",
            "? notes.txt",
            "",
        ];
        let status = parse_status(&text.join("\0"));
        assert_eq!(status.branch.as_deref(), Some("main"));
        assert_eq!((status.ahead, status.behind, status.stashes), (2, 1, 3));
        let short = |f: &GitFile| (f.path.clone(), f.from.clone(), f.staged, f.changed, f.conflict);
        let files: Vec<_> = status.files.iter().map(short).collect();
        let want = [
            ("src/a b.ts".into(), None, None, Some('M'), false),
            ("new.ts".into(), None, Some('A'), None, false),
            ("to.ts".into(), Some("from.ts".into()), Some('R'), None, false),
            ("both.ts".into(), None, None, Some('!'), true),
            ("notes.txt".into(), None, None, Some('U'), false),
        ];
        assert_eq!(files, want);
    }

    #[test]
    fn names_with_and_without_renames_are_read() {
        let files = parse_names("M\0a.ts\0R090\0old.ts\0new.ts\0D\0gone.ts\0");
        let short: Vec<_> =
            files.iter().map(|f| (f.staged, f.from.as_deref(), f.path.as_str())).collect();
        let want = [
            (Some('M'), None, "a.ts"),
            (Some('R'), Some("old.ts"), "new.ts"),
            (Some('D'), None, "gone.ts"),
        ];
        assert_eq!(short, want);
    }
}
