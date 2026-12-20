use std::path::Path;

use crate::{FileError, failed, is_name, resolve};

fn check_names(path: &str) -> Result<(), FileError> {
    match path.split(['/', '\\']).find(|name| !is_name(name)) {
        Some(name) => Err(FileError::BadName(name.into())),
        None => Ok(()),
    }
}

/// Makes an empty file or a folder, with the folders it is in. Never replaces anything.
pub fn create(root: &Path, path: &str, folder: bool) -> Result<(), FileError> {
    check_names(path)?;
    let path = resolve(root, path)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(failed(&path, "created"))?;
    }
    if folder {
        std::fs::create_dir(&path).map_err(failed(&path, "created"))
    } else {
        std::fs::File::create_new(&path).map(drop).map_err(failed(&path, "created"))
    }
}

/// Renames or moves a file or folder. Never replaces anything.
pub fn rename(root: &Path, from: &str, to: &str) -> Result<(), FileError> {
    check_names(to)?;
    let (old, new) = (resolve(root, from)?, resolve(root, to)?);
    // Changing only capital letters finds the same file at the new name.
    let same = from.replace('\\', "/").to_lowercase() == to.replace('\\', "/").to_lowercase();
    if !same && new.symlink_metadata().is_ok() {
        return Err(FileError::Exists(to.into()));
    }
    if let Some(parent) = new.parent() {
        std::fs::create_dir_all(parent).map_err(failed(&new, "created"))?;
    }
    std::fs::rename(&old, &new).map_err(failed(&old, "renamed"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Temporary;

    #[test]
    fn nothing_is_ever_replaced() {
        let root = Temporary::new("change");
        root.put("a.txt", "a");
        root.put("b.txt", "b");
        assert!(matches!(create(&root, "a.txt", false), Err(FileError::Exists(_))));
        assert!(matches!(rename(&root, "a.txt", "b.txt"), Err(FileError::Exists(_))));
        assert_eq!(std::fs::read(root.join("b.txt")).unwrap(), b"b");
        create(&root, "new/deep/c.txt", false).unwrap();
        create(&root, "new/folder", true).unwrap();
        rename(&root, "a.txt", "new/A.txt").unwrap();
        rename(&root, "new/A.txt", "new/a.txt").unwrap();
        let listing = crate::list(&root, "new").unwrap();
        let names: Vec<_> = listing.entries.into_iter().map(|entry| entry.name).collect();
        assert_eq!(names, ["deep", "folder", "a.txt"]);
        assert!(matches!(create(&root, "nul.txt", false), Err(FileError::BadName(_))));
        assert!(matches!(create(&root, "../x", false), Err(FileError::BadName(_))));
        assert!(matches!(rename(&root, "gone.txt", "x.txt"), Err(FileError::Gone(_))));
    }
}
