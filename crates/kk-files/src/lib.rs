//! The files of a project: listing, reading, saving, searching, watching, and what they were
//! before Claude changed them. Everything here blocks, so it runs on the blocking pool.
//! Paths from the window are relative to the project's folder and use `/`.

mod change;
mod list;
mod review;
mod search;
mod text;
mod watch;

pub use change::{create, rename};
pub use list::{all_names, find_names, list};
pub use review::Reviews;
pub use search::{Query, search};
pub use text::{Backups, picture, read, write};
pub use watch::{News, Watch};

use std::io;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum FileError {
    #[error("'{0}' is not a path inside the project.")]
    Outside(String),
    #[error("'{0}' is not a name Windows allows.")]
    BadName(String),
    #[error("'{0}' already exists.")]
    Exists(String),
    #[error("'{0}' no longer exists.")]
    Gone(String),
    #[error("'{0}' could not be {1}: {2}")]
    Failed(String, &'static str, io::Error),
    #[error("The search text is not a valid pattern: {0}")]
    Pattern(String),
    #[error("Some characters cannot be saved in this file's old encoding. Save it as UTF-8.")]
    Encoding,
}

/// Names that mean a device, whatever their ending.
const DEVICES: [&str; 8] = ["con", "prn", "aux", "nul", "conin$", "conout$", "clock$", "com¹"];

fn is_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_lowercase();
    let numbered = |kind: &str| {
        stem.strip_prefix(kind)
            .is_some_and(|rest| rest.len() == 1 && rest != "0" && rest.is_ascii())
    };
    !name.is_empty()
        && !name.ends_with(['.', ' '])
        && !name.contains(|c: char| c.is_control() || "<>:\"|?*/\\".contains(c))
        && !DEVICES.contains(&stem.as_str())
        && !numbered("com")
        && !numbered("lpt")
}

/// The full path of something in a project. Refuses every way out of the project's folder.
pub fn resolve(root: &Path, inner: &str) -> Result<PathBuf, FileError> {
    let path = Path::new(inner);
    let plain = path.components().all(|part| matches!(part, Component::Normal(_)));
    // A colon would name a hidden stream of the file.
    if !plain || inner.contains(':') {
        return Err(FileError::Outside(inner.into()));
    }
    Ok(root.join(path))
}

/// The path as the window knows it, if it is in the project.
pub fn relative(root: &Path, path: &Path) -> Option<String> {
    let lower = |path: &Path| path.to_string_lossy().replace('/', "\\").to_lowercase();
    let root = lower(root);
    let root = root.trim_end_matches('\\');
    let text = path.to_string_lossy().replace('/', "\\");
    // Windows does not tell capital letters apart, but `strip_prefix` does.
    let rest = lower(path).strip_prefix(root)?.strip_prefix('\\')?.len();
    let start = text.len().checked_sub(rest)?;
    let inner = text.get(start..)?;
    resolve(Path::new(root), inner).ok()?;
    Some(inner.replace('\\', "/"))
}

fn failed(path: &Path, what: &'static str) -> impl FnOnce(io::Error) -> FileError {
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
    move |error| match error.kind() {
        io::ErrorKind::NotFound => FileError::Gone(name),
        io::ErrorKind::AlreadyExists => FileError::Exists(name),
        _ => FileError::Failed(name, what, error),
    }
}

/// A name for something that is kept about a file.
fn key(project: &str, path: &str) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    (project, path.to_lowercase()).hash(&mut hasher);
    format!("{:016x}.json", hasher.finish())
}

#[cfg(test)]
mod testing {
    use std::path::{Path, PathBuf};

    /// A folder that is removed again.
    pub struct Temporary(pub PathBuf);

    impl Temporary {
        pub fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("kk-files-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        pub fn put(&self, path: &str, bytes: impl AsRef<[u8]>) {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
    }

    impl std::ops::Deref for Temporary {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Temporary {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_leads_out_of_the_project() {
        let root = Path::new("C:\\work");
        assert_eq!(resolve(root, "src/a b.rs").unwrap(), Path::new("C:\\work\\src/a b.rs"));
        for inner in ["..", "a/../..", "C:/x", "C:x", "/x", "\\\\server\\x", "a.txt:hidden"] {
            assert!(resolve(root, inner).is_err(), "{inner}");
        }
    }

    #[test]
    fn full_paths_become_project_paths() {
        let root = Path::new("C:\\Work\\api\\");
        let inner = |path: &str| relative(root, Path::new(path));
        assert_eq!(inner("c:\\work\\API\\Src\\Main.rs").as_deref(), Some("Src/Main.rs"));
        assert_eq!(inner("c:/work/api/x.txt").as_deref(), Some("x.txt"));
        assert_eq!(inner("c:\\work\\api2\\x.txt"), None);
        assert_eq!(inner("c:\\work\\api\\..\\x.txt"), None);
        assert_eq!(inner("c:\\work\\api"), None);
    }

    #[test]
    fn bad_names_are_known() {
        for name in ["a.txt", ".gitignore", "com", "common.rs", "com10", "نوٹس.md"] {
            assert!(is_name(name), "{name}");
        }
        for name in ["", "a.", "a ", "a/b", "nul", "NUL.txt", "com1", "lpt9.log", "a:b", "what?"] {
            assert!(!is_name(name), "{name}");
        }
    }
}
