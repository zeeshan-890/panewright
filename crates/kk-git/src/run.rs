//! Starting Git and reading what it says.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use kk_platform::spawn_contained;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::time::{sleep, timeout};

use crate::GitError;

const MAX_OUTPUT: usize = 24 * 1024 * 1024;
const MAX_ERRORS: usize = 64 * 1024;
const QUICK: Duration = Duration::from_secs(30);
/// Hooks, sign-in windows and slow servers are allowed to take a while.
const LONG: Duration = Duration::from_secs(10 * 60);
/// Claude or another program may be using the repository at this moment.
const TRIES: u32 = 5;

struct Output {
    ok: bool,
    out: Vec<u8>,
    err: String,
}

/// Reads up to `limit` bytes. Returns whether there were more; those are thrown away, so that
/// the program does not wait for a reader.
async fn gather(
    mut from: impl AsyncRead + Unpin,
    limit: usize,
) -> std::io::Result<(Vec<u8>, bool)> {
    let mut all = Vec::new();
    let mut more = false;
    let mut piece = vec![0; 64 * 1024];
    loop {
        let count = from.read(&mut piece).await?;
        if count == 0 {
            return Ok((all, more));
        }
        let room = limit.saturating_sub(all.len());
        more |= count > room;
        all.extend(piece.iter().take(count.min(room)));
    }
}

async fn start(
    name: &str,
    command: &mut Command,
    input: Option<&[u8]>,
    limit: Duration,
) -> Result<Output, GitError> {
    command.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let failed = |error| GitError::Failed(name.to_owned(), error);
    let mut contained = spawn_contained(command).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => GitError::NoGit,
        _ => failed(error),
    })?;
    let gone = || failed(std::io::ErrorKind::BrokenPipe.into());
    let child = &mut contained.child;
    let stdin = child.stdin.take();
    let stdout = child.stdout.take().ok_or_else(gone)?;
    let stderr = child.stderr.take().ok_or_else(gone)?;
    let work = async {
        let write = async {
            if let (Some(mut stdin), Some(input)) = (stdin, input) {
                // A program that does not read everything says so in its result.
                let _ = stdin.write_all(input).await;
            }
        };
        let ((), out, err) =
            tokio::join!(write, gather(stdout, MAX_OUTPUT), gather(stderr, MAX_ERRORS));
        Ok::<_, std::io::Error>((out?, err?.0, child.wait().await?))
    };
    // Dropping the job on a timeout also ends what Git started.
    let ((out, more), err, status) =
        timeout(limit, work).await.map_err(|_| GitError::Slow(name.to_owned()))?.map_err(failed)?;
    if more {
        return Err(GitError::TooMuch(name.to_owned()));
    }
    let err = String::from_utf8_lossy(&err).into_owned();
    Ok(Output { ok: status.success(), out, err })
}

fn command(program: &str, folder: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .current_dir(folder)
        // Git must never wait for an answer nobody can type. Sign-in windows still work.
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .env("GIT_PAGER", "cat")
        .env("LC_ALL", "C.UTF-8")
        // Set when this app was started from a hook or a git command.
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE");
    command
}

/// Runs Git and returns its output as it is.
async fn git(
    folder: &Path,
    args: &[&str],
    input: Option<&[u8]>,
    limit: Duration,
    reading: bool,
) -> Result<Vec<u8>, GitError> {
    let name = format!("git {}", args.first().copied().unwrap_or_default());
    let mut tries = 0;
    loop {
        tries += 1;
        let mut command = command("git", folder);
        command.args(["-c", "core.quotepath=off", "-c", "color.ui=false"]).args(args);
        if reading {
            // Looking must not get in the way of Claude's own git commands.
            command.env("GIT_OPTIONAL_LOCKS", "0");
        }
        let output = start(&name, &mut command, input, limit).await?;
        if output.ok {
            return Ok(output.out);
        }
        if !reading && tries < TRIES && output.err.contains(".lock': File exists") {
            sleep(Duration::from_millis(200 * u64::from(tries))).await;
            continue;
        }
        // Some refusals, such as "nothing to commit", are on the normal output.
        let said = format!("{}\n{}", String::from_utf8_lossy(&output.out), output.err);
        return Err(GitError::Refused(tidy(&said, &name)));
    }
}

/// Git's message without its hints about commands to type.
fn tidy(text: &str, name: &str) -> String {
    let lines = text.lines().filter(|line| !line.starts_with("hint:") && !line.trim().is_empty());
    let text: String = lines.collect::<Vec<_>>().join("\n").chars().take(2000).collect();
    if text.is_empty() { format!("'{name}' failed.") } else { text }
}

pub async fn read(folder: &Path, args: &[&str]) -> Result<String, GitError> {
    Ok(String::from_utf8_lossy(&read_bytes(folder, args).await?).into_owned())
}

pub async fn read_bytes(folder: &Path, args: &[&str]) -> Result<Vec<u8>, GitError> {
    git(folder, args, None, QUICK, true).await
}

pub async fn write(folder: &Path, args: &[&str]) -> Result<String, GitError> {
    let out = git(folder, args, None, LONG, false).await?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// Runs a command that reads something from its input.
pub async fn feed(folder: &Path, args: &[&str], input: &[u8]) -> Result<String, GitError> {
    let out = git(folder, args, Some(input), LONG, false).await?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// Runs a command on paths. A command line has a limit; its input has none.
pub async fn with_paths(folder: &Path, args: &[&str], paths: &[String]) -> Result<(), GitError> {
    if paths.is_empty() {
        return Ok(()); // without paths, some commands would mean everything
    }
    let mut all = args.to_vec();
    all.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
    // A name such as `[a].ts` means itself here, not a pattern.
    let input: Vec<String> = paths.iter().map(|path| literal(path)).collect();
    feed(folder, &all, input.join("\0").as_bytes()).await.map(drop)
}

/// A path as Git must read it: from the top of the repository, without patterns.
pub fn literal(path: &str) -> String {
    format!(":(literal,top){path}")
}

/// Runs the GitHub program.
pub async fn gh(folder: &Path, args: &[&str], input: Option<&[u8]>) -> Result<String, GitError> {
    let mut command = command("gh", folder);
    command.args(args).env("GH_PROMPT_DISABLED", "1").env("NO_COLOR", "1");
    let output = start("gh", &mut command, input, Duration::from_secs(60)).await;
    let output = output.map_err(|error| match error {
        GitError::NoGit => GitError::NoProgram("GitHub's program 'gh'"),
        other => other,
    })?;
    if output.ok {
        Ok(String::from_utf8_lossy(&output.out).into_owned())
    } else {
        Err(GitError::Refused(tidy(&output.err, "gh")))
    }
}
