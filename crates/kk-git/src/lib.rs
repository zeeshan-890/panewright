//! Runs the user's own `git.exe` and `gh.exe`, so that settings, hooks and sign-ins are the same
//! as in a terminal. Nothing here may run in a folder the user has not trusted, because a
//! repository can name programs that Git starts.

mod act;
mod clone;
mod github;
mod look;
mod run;
mod worktree;

pub use act::{act, init};
pub use clone::clone_into;
pub use github::pull_requests;
pub use look::{branches, compare, details, history, stashes, status, to_commit};
pub use worktree::{add_worktree, has_changes, remove_worktree};

use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("Git is not installed, or not on the PATH. Get it from https://git-scm.com.")]
    NoGit,
    #[error("This project is not in a Git repository.")]
    NoRepository,
    #[error("{0} is not installed.")]
    NoProgram(&'static str),
    #[error("{0}")]
    Refused(String),
    #[error("'{0}' took too long and was stopped.")]
    Slow(String),
    #[error("'{0}' gave more output than can be shown.")]
    TooMuch(String),
    #[error("'{0}' could not run: {1}")]
    Failed(String, std::io::Error),
    #[error("Some parts of this file are not text, so only the whole file can be staged.")]
    NotText,
}

/// A repository and the place of a project in it.
#[derive(Debug, Clone)]
pub struct Repository {
    pub root: PathBuf,
    /// Ends with `/`, or is empty.
    pub inside: String,
    /// Where Git keeps the state of this working folder.
    pub git: PathBuf,
}

impl Repository {
    /// Finds the repository a folder belongs to.
    pub async fn find(folder: &Path) -> Result<Self, GitError> {
        let args = ["rev-parse", "--show-toplevel", "--show-prefix", "--absolute-git-dir"];
        let text = match run::read(folder, &args).await {
            Ok(text) => text,
            Err(GitError::Refused(text)) if text.contains("not a git repository") => {
                return Err(GitError::NoRepository);
            }
            Err(error) => return Err(error),
        };
        let mut lines = text.lines();
        match (lines.next(), lines.next(), lines.next()) {
            (Some(root), Some(inside), Some(git)) if !root.is_empty() => {
                Ok(Self { root: root.into(), inside: inside.into(), git: git.into() })
            }
            _ => Err(GitError::NoRepository),
        }
    }
}
