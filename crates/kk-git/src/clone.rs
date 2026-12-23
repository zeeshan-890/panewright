//! Copies a repository from an address into a new folder.

use std::path::Path;

use crate::GitError;
use crate::run::write;

/// Clones `address` into `folder`, which must not exist yet. Only web, ssh and git addresses
/// are taken, and one that starts with a dash is refused, because Git would read it as an option.
pub async fn clone_into(address: &str, folder: &Path) -> Result<(), GitError> {
    let known = ["https://", "http://", "ssh://", "git://", "git@"];
    if address.starts_with('-') || !known.iter().any(|start| address.starts_with(start)) {
        return Err(GitError::Refused(format!("'{address}' is not an address that can be cloned.")));
    }
    if folder.exists() {
        return Err(GitError::Refused(format!("The folder '{}' exists already.", folder.display())));
    }
    let Some(parent) = folder.parent() else {
        return Err(GitError::Refused("There is no place to clone into.".into()));
    };
    std::fs::create_dir_all(parent).map_err(|error| GitError::Refused(error.to_string()))?;
    let target = folder.to_string_lossy();
    write(parent, &["clone", "--", address, &target]).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn odd_addresses_are_refused() {
        let folder = std::env::temp_dir().join("kk-clone-never-made");
        for address in ["--upload-pack=calc", "file:///c:/x", "c:\\x", "ext::sh -c x"] {
            assert!(clone_into(address, &folder).await.is_err(), "{address}");
        }
        assert!(!folder.exists());
    }
}
