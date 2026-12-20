//! What files were before Claude changed them, until the user has looked at the changes.

use std::path::{Path, PathBuf};
use std::{fs, io};

use kk_ipc::Review;
use serde::{Deserialize, Serialize};

use crate::key;

const MAX_REVIEWS: usize = 500;
const MAX_TEXT: usize = 5 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Kept {
    project: String,
    path: String,
    /// `None` if Claude created the file.
    before: Option<String>,
}

/// The texts are on disk, so they cost no memory and survive a restart. The list is in memory.
#[derive(Debug)]
pub struct Reviews {
    folder: PathBuf,
    list: Vec<Review>,
}

impl Reviews {
    pub fn load(data: &Path) -> Self {
        let folder = data.join("reviews");
        let mut list: Vec<Review> = fs::read_dir(&folder)
            .into_iter()
            .flatten()
            .flatten()
            .take(MAX_REVIEWS)
            .filter_map(|entry| {
                let kept: Kept = serde_json::from_slice(&fs::read(entry.path()).ok()?).ok()?;
                Some(Review { project: kept.project, path: kept.path, new: kept.before.is_none() })
            })
            .collect();
        list.sort_by(|a, b| (&a.project, &a.path).cmp(&(&b.project, &b.path)));
        Self { folder, list }
    }

    pub fn list(&self) -> &[Review] {
        &self.list
    }

    fn position(&self, project: &str, path: &str) -> Option<usize> {
        let same = |one: &Review| one.project == project && one.path.eq_ignore_ascii_case(path);
        self.list.iter().position(same)
    }

    /// Claude changed a file. Only the first change since the last review counts, because that is
    /// the version the user knows.
    pub fn changed(&mut self, project: &str, path: &str, before: Option<&str>) -> io::Result<()> {
        let fits = before.is_none_or(|text| text.len() <= MAX_TEXT);
        if self.position(project, path).is_some() || self.list.len() >= MAX_REVIEWS || !fits {
            return Ok(());
        }
        self.save(project, path, before)?;
        let new = before.is_none();
        self.list.push(Review { project: project.into(), path: path.into(), new });
        Ok(())
    }

    fn save(&self, project: &str, path: &str, before: Option<&str>) -> io::Result<()> {
        fs::create_dir_all(&self.folder)?;
        let kept =
            Kept { project: project.into(), path: path.into(), before: before.map(str::to_owned) };
        let file = self.folder.join(key(project, path));
        let temporary = file.with_extension("tmp");
        fs::write(&temporary, serde_json::to_vec(&kept)?)?;
        fs::rename(temporary, file)
    }

    /// What the file was before. The outer `None` means there is nothing to review.
    pub fn before(&self, project: &str, path: &str) -> Option<Option<String>> {
        self.position(project, path)?;
        let bytes = fs::read(self.folder.join(key(project, path))).ok()?;
        serde_json::from_slice::<Kept>(&bytes).ok().map(|kept| kept.before)
    }

    /// The user accepted a part: from now on, changes are compared with this text.
    pub fn accept_part(&mut self, project: &str, path: &str, before: &str) -> io::Result<()> {
        let Some(at) = self.position(project, path) else { return Ok(()) };
        self.save(project, path, Some(before))?;
        if let Some(review) = self.list.get_mut(at) {
            review.new = false;
        }
        Ok(())
    }

    /// The user is done with a file, or with all files of a project.
    pub fn finish(&mut self, project: &str, path: Option<&str>) {
        let folder = self.folder.clone();
        self.list.retain(|review| {
            let done = review.project == project
                && path.is_none_or(|path| review.path.eq_ignore_ascii_case(path));
            if done {
                let _ = fs::remove_file(folder.join(key(&review.project, &review.path)));
            }
            !done
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Temporary;

    #[test]
    fn the_first_version_counts_until_the_review_ends() {
        let data = Temporary::new("reviews");
        let mut reviews = Reviews::load(&data);
        reviews.changed("p", "a.rs", Some("one")).unwrap();
        reviews.changed("p", "a.rs", Some("two")).unwrap();
        reviews.changed("p", "new.rs", None).unwrap();
        reviews.changed("q", "a.rs", Some("other")).unwrap();
        assert_eq!(reviews.before("p", "a.rs"), Some(Some("one".into())));
        assert_eq!(reviews.before("p", "new.rs"), Some(None));
        assert_eq!(reviews.before("p", "b.rs"), None);

        // Everything is there again after a restart.
        let mut reviews = Reviews::load(&data);
        assert_eq!(reviews.list().len(), 3);
        assert!(reviews.list()[1].new);
        reviews.accept_part("p", "new.rs", "half").unwrap();
        assert_eq!(reviews.before("p", "new.rs"), Some(Some("half".into())));
        assert!(!reviews.list()[1].new);
        reviews.finish("p", Some("a.rs"));
        assert_eq!(reviews.list().len(), 2);
        reviews.finish("p", None);
        assert_eq!(Reviews::load(&data).list(), reviews.list());
        assert_eq!(reviews.list().len(), 1);
    }
}
