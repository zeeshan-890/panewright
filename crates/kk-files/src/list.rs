use std::collections::VecDeque;
use std::path::Path;
use std::time::{Duration, Instant};

use kk_ipc::{Entry, Listing};

use crate::{FileError, failed, resolve};

/// Entries of one folder that the window receives.
const MAX_ENTRIES: usize = 100_000;
const MAX_NAMES: usize = 100_000;
const MAX_TIME: Duration = Duration::from_millis(1500);
const MAX_FOUND: usize = 50;

/// Folders that hold copies and results, not the user's work.
pub(crate) const SKIPPED: [&str; 14] = [
    ".git",
    ".hg",
    ".svn",
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    "bin",
    "obj",
    ".next",
    ".venv",
    "venv",
    "__pycache__",
];

/// What is in one folder of a project: folders first, then by name.
pub fn list(root: &Path, folder: &str) -> Result<Listing, FileError> {
    let path = resolve(root, folder)?;
    let mut entries = Vec::new();
    let mut more = false;
    for entry in std::fs::read_dir(&path).map_err(failed(&path, "opened"))?.flatten() {
        if entries.len() >= MAX_ENTRIES {
            more = true;
            break;
        }
        let Ok(kind) = entry.file_type() else { continue };
        // A link to a folder opens like a folder.
        let folder = kind.is_dir() || (kind.is_symlink() && entry.path().is_dir());
        entries.push(Entry { name: entry.file_name().to_string_lossy().into_owned(), folder });
    }
    entries.sort_by_cached_key(|entry| (!entry.folder, sortable(&entry.name)));
    Ok(Listing { entries, more })
}

/// Sorts `file2` before `file10`, and ignores capital letters.
fn sortable(name: &str) -> Vec<(u64, String)> {
    let mut parts = Vec::new();
    let mut rest = name;
    while !rest.is_empty() {
        let text_end = rest.find(|c: char| c.is_ascii_digit()).unwrap_or(rest.len());
        let (text, after) = rest.split_at(text_end);
        let digits_end = after.find(|c: char| !c.is_ascii_digit()).unwrap_or(after.len());
        let (digits, after) = after.split_at(digits_end);
        // The text decides first, then the number behind it.
        parts.push((0, text.to_lowercase()));
        parts.push((digits.parse().unwrap_or(u64::MAX), String::new()));
        rest = after;
    }
    parts
}

/// All paths of a project, nearest folders first. Folders end with `/`.
pub fn all_names(root: &Path) -> Vec<String> {
    let started = Instant::now();
    let mut found = Vec::new();
    let mut folders = VecDeque::from([root.to_owned()]);
    while let Some(folder) = folders.pop_front() {
        if found.len() >= MAX_NAMES || started.elapsed() > MAX_TIME {
            break;
        }
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let path = entry.path();
            let Ok(relative) = path.strip_prefix(root) else { continue };
            let mut name = relative.to_string_lossy().replace('\\', "/");
            // Links are listed but not followed, because they can lead in circles.
            if kind.is_dir() {
                if SKIPPED.iter().any(|skipped| entry.file_name() == *skipped) {
                    continue;
                }
                name.push('/');
                folders.push_back(path);
            }
            found.push(name);
        }
    }
    found.truncate(MAX_NAMES);
    found
}

/// The best matches first: the name starts with the text, contains it, the path contains it, or
/// the path has its letters in this order, as in `pcs` for `panes.css`.
pub fn find_names(names: &[String], text: &str) -> Vec<String> {
    let text = text.to_lowercase().replace('\\', "/");
    let mut found: [Vec<&String>; 4] = Default::default();
    let [starts, inside, paths, letters] = &mut found;
    for name in names {
        let path = name.to_lowercase();
        let last = path.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
        let group = if last.starts_with(&text) {
            &mut *starts
        } else if last.contains(&text) {
            &mut *inside
        } else if path.contains(&text) {
            &mut *paths
        } else if in_order(&path, &text) {
            &mut *letters
        } else {
            continue;
        };
        if group.len() < MAX_FOUND {
            group.push(name);
        }
    }
    found.into_iter().flatten().take(MAX_FOUND).cloned().collect()
}

fn in_order(path: &str, text: &str) -> bool {
    let mut path = path.chars();
    text.chars().all(|wanted| path.any(|char| char == wanted))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Temporary;

    #[test]
    fn folders_come_first_and_numbers_count() {
        let root = Temporary::new("list");
        for file in ["b10.txt", "B2.txt", "a.txt", "zoo/x.txt", "Apps/x.txt"] {
            root.put(file, "");
        }
        let listing = list(&root, "").unwrap();
        let names: Vec<&str> = listing.entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["Apps", "zoo", "a.txt", "B2.txt", "b10.txt"]);
        assert_eq!(list(&root, "zoo").unwrap().entries.len(), 1);
        assert!(list(&root, "missing").is_err());
        assert!(list(&root, "..").is_err());
    }

    #[test]
    fn names_come_before_paths() {
        let files = ["main/notes.md", "src/domain.rs", "src/main.rs"].map(str::to_owned);
        assert_eq!(find_names(&files, "main"), ["src/main.rs", "src/domain.rs", "main/notes.md"]);
        assert_eq!(find_names(&files, "SRC\\m"), ["src/main.rs", "src/domain.rs"]);
        assert_eq!(find_names(&files, "srd"), ["src/domain.rs"]);
        assert_eq!(find_names(&files, "").len(), 3);
    }
}
