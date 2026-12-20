//! Copies of a repository in their own folders, so that several sessions do not edit the same
//! files. They share commits and branches with the repository they come from.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::act::name;
use crate::look::status;
use crate::run::{read, write};
use crate::{GitError, Repository};

/// Something can hold files of the folder for a moment after everything in it was stopped.
const TRIES: u32 = 8;

/// Makes a copy on a branch of this name. Returns the folder that matches the project's.
/// Copies are beside the repository, where VS Code puts them too.
pub async fn add_worktree(place: &Repository, branch: &str) -> Result<PathBuf, GitError> {
    let branch = name(branch)?;
    let root = place.root.as_path();
    if read(root, &["rev-parse", "--verify", "HEAD"]).await.is_err() {
        return Err(GitError::Refused(
            "Make a first commit, so that there is something to copy.".into(),
        ));
    }
    let Some(own) = root.file_name() else { return Err(GitError::NoRepository) };
    let mut all = own.to_os_string();
    all.push(".worktrees");
    // A name such as `feature/login` would make folders in folders.
    let folder = root.with_file_name(all).join(branch.replace(['/', '\\'], "-"));
    if folder.exists() {
        let text =
            format!("The folder '{}' exists already. Choose another name.", folder.display());
        return Err(GitError::Refused(text));
    }
    let path = folder.to_string_lossy().into_owned();
    let known = format!("refs/heads/{branch}");
    if read(root, &["show-ref", "--verify", "--quiet", &known]).await.is_ok() {
        write(root, &["worktree", "add", &path, branch]).await?;
    } else {
        write(root, &["worktree", "add", "-b", branch, &path]).await?;
    }
    Ok(folder.join(place.inside.trim_end_matches('/').replace('/', "\\")))
}

/// Whether a copy holds work that is nowhere else.
pub async fn has_changes(folder: &Path) -> Result<bool, GitError> {
    match Repository::find(folder).await {
        Ok(place) => Ok(!status(&place).await?.files.is_empty()),
        Err(error) => Err(error),
    }
}

/// Deletes a copy. The branch stays, with everything that was committed.
pub async fn remove_worktree(place: &Repository, folder: &Path) -> Result<(), GitError> {
    let copy = Repository::find(folder).await?;
    let path = copy.root.to_string_lossy().into_owned();
    if copy.root == place.root {
        return Err(GitError::Refused("This is the repository itself, not a copy.".into()));
    }
    let mut tries = 0;
    loop {
        tries += 1;
        // The caller has made sure that nothing is lost, or the user wants it gone.
        let done = write(&place.root, &["worktree", "remove", "--force", &path]).await;
        if done.is_ok() || !Path::new(&path).exists() {
            write(&place.root, &["worktree", "prune"]).await?;
            return Ok(());
        }
        // Git forgets the copy even if it could not delete all files. The rest goes here.
        let rest = PathBuf::from(&path);
        if !rest.join(".git").exists() {
            let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(rest)).await;
            if !Path::new(&path).exists() {
                continue;
            }
        }
        if tries >= TRIES {
            return done.map(drop);
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
}
