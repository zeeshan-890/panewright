//! Notices changes to the files of a project.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::list::SKIPPED;

/// More changes than this are reported as "everything".
const MAX_PATHS: usize = 500;

/// What changed since it was last asked.
#[derive(Debug, Default, PartialEq)]
pub struct News {
    pub paths: BTreeSet<String>,
    /// Some changes are not known. Everything on screen must be read again.
    pub all: bool,
    /// The repository changed: another branch, commit or staged file.
    pub git: bool,
}

/// Watches one project until it is dropped.
pub struct Watch {
    news: Arc<Mutex<News>>,
    _watcher: RecommendedWatcher,
}

impl Watch {
    /// `changed` is called on another thread, often many times in a row. It must not block.
    pub fn new(root: &Path, changed: impl Fn() + Send + 'static) -> notify::Result<Self> {
        let news = Arc::new(Mutex::new(News::default()));
        let (to, base) = (news.clone(), PathBuf::from(root));
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                let mut news = to.lock().unwrap_or_else(PoisonError::into_inner);
                match event {
                    Ok(event) if event.need_rescan() => news.all = true,
                    Ok(event) if matches!(event.kind, EventKind::Access(_)) => return,
                    Ok(event) => {
                        let known =
                            event.paths.iter().filter_map(|path| crate::relative(&base, path));
                        let wanted: Vec<String> = known.filter(|path| !is_noise(path)).collect();
                        let git = event.paths.iter().any(|path| is_repository_news(&base, path));
                        if wanted.is_empty() && !git {
                            return;
                        }
                        news.git |= git;
                        news.paths.extend(wanted);
                    }
                    Err(error) => {
                        tracing::debug!(%error, "file changes were missed");
                        news.all = true;
                    }
                }
                if news.paths.len() > MAX_PATHS {
                    news.paths.clear();
                    news.all = true;
                }
                drop(news);
                changed();
            })?;
        watcher.watch(root, RecursiveMode::Recursive)?;
        Ok(Self { news, _watcher: watcher })
    }

    pub fn take(&self) -> News {
        std::mem::take(&mut *self.news.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// Changes inside folders such as `node_modules` come in thousands and interest nobody. The
/// folders themselves count, because they appear in the tree.
fn is_noise(path: &str) -> bool {
    let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
    folder.split('/').any(|name| SKIPPED.contains(&name))
}

/// Git writes many files of its own. These few tell that its state changed.
fn is_repository_news(root: &Path, path: &Path) -> bool {
    let Some(inner) = crate::relative(root, path) else { return false };
    inner.strip_prefix(".git/").is_some_and(|inner| {
        ["HEAD", "index", "MERGE_HEAD", "packed-refs", "refs/stash"].contains(&inner)
            || (["refs/heads/", "refs/remotes/"].iter().any(|start| inner.starts_with(start))
                && !inner.ends_with(".lock"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Temporary;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    #[test]
    fn changes_are_seen_without_the_noise() {
        let root = Temporary::new("watch");
        root.put("node_modules/a.js", "");
        let (tell, told) = mpsc::channel();
        let watch = Watch::new(&root, move || {
            let _ = tell.send(());
        })
        .unwrap();
        root.put("node_modules/b.js", "x");
        root.put("src/main.rs", "x");
        let start = Instant::now();
        let mut seen = BTreeSet::new();
        while !seen.contains("src/main.rs") && start.elapsed() < Duration::from_secs(10) {
            let _ = told.recv_timeout(Duration::from_millis(200));
            seen.extend(watch.take().paths);
        }
        assert!(seen.contains("src") && seen.contains("src/main.rs"), "{seen:?}");
        assert!(!seen.iter().any(|path| path.ends_with(".js")), "{seen:?}");
    }
}
