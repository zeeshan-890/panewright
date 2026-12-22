//! Files of projects, for the tree, the editor and the search.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use kk_files::{FileError, Query, Watch};
use kk_ipc::{Before, FromHost, HostEvent, Saving, Unsaved};
use kk_store::SavedProject;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::{Notify, mpsc};

use crate::host::{Host, reply};
use crate::server::Outgoing;

/// Programs often write a file in several steps. One message covers them.
const GATHER: Duration = Duration::from_millis(150);
const MAX_CHECKED: usize = 100;
const MAX_WATCHED: usize = 50;

/// Runs file work on the blocking pool.
async fn work<T: Serialize + Send + 'static>(
    run: impl FnOnce() -> Result<T, FileError> + Send + 'static,
) -> Result<Value, String> {
    let done = tokio::task::spawn_blocking(run).await.map_err(|error| error.to_string())?;
    reply(done.map_err(|error| error.to_string())?)
}

fn root(project: &SavedProject) -> PathBuf {
    PathBuf::from(&project.folder)
}

impl Host {
    pub async fn find_files(&self, project: &str, text: String) -> Result<Value, String> {
        let folder = self.project(project)?.folder;
        let known = self.finder.names(&folder);
        let find = move || {
            let new = known.is_none();
            let names = known.unwrap_or_else(|| Arc::new(kk_files::all_names(Path::new(&folder))));
            let found = kk_files::find_names(&names, &text);
            (new.then_some((folder, names)), found)
        };
        let (new, found) =
            tokio::task::spawn_blocking(find).await.map_err(|error| error.to_string())?;
        if let Some((folder, names)) = new {
            self.finder.keep_names(folder, names);
        }
        reply(found)
    }

    pub async fn list_folder(&self, project: &str, folder: String) -> Result<Value, String> {
        let root = root(&self.project(project)?);
        work(move || kk_files::list(&root, &folder)).await
    }

    pub async fn read_file(&self, project: &str, path: String) -> Result<Value, String> {
        let (project, backups) = (self.project(project)?, self.backups.clone());
        // A language server or debugger pointed to this file, so the user may look at it.
        if self.languages.is_named(&path) || self.debuggers.is_named(&path) {
            return work(move || {
                let path = Path::new(&path);
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let mut file = kk_files::read(path.parent().unwrap_or(path), &name)?;
                file.read_only = true;
                Ok(file)
            })
            .await;
        }
        work(move || {
            let mut file = kk_files::read(&root(&project), &path)?;
            if !file.read_only {
                let unsaved = backups.get(&project.id, &path);
                file.unsaved = unsaved.map(|(text, stamp)| Unsaved { text, stamp });
            }
            Ok(file)
        })
        .await
    }

    pub async fn read_picture(&self, path: String) -> Result<Value, String> {
        work(move || kk_files::picture(Path::new(&path))).await
    }

    pub async fn write_file(
        &self,
        project: &str,
        path: String,
        saving: Saving,
    ) -> Result<Value, String> {
        let root = root(&self.project(project)?);
        let name = path.clone();
        let written = work(move || kk_files::write(&root, &path, &saving)).await?;
        if !written.is_null() {
            self.languages.saved(project, &name);
        }
        Ok(written)
    }

    pub async fn keep_unsaved(
        &self,
        project: &str,
        path: String,
        unsaved: Option<Unsaved>,
    ) -> Result<Value, String> {
        let (project, backups) = (self.project(project)?, self.backups.clone());
        let keep = move || {
            let unsaved = unsaved.map(|unsaved| (unsaved.text, unsaved.stamp));
            backups.set(&project.id, &path, unsaved)
        };
        let kept = tokio::task::spawn_blocking(keep).await.map_err(|error| error.to_string())?;
        kept.map_err(|error| format!("Your unsaved changes could not be backed up: {error}"))?;
        Ok(Value::Null)
    }

    pub async fn create_path(
        &self,
        project: &str,
        path: String,
        folder: bool,
    ) -> Result<Value, String> {
        let root = root(&self.project(project)?);
        self.finder.forget_names();
        work(move || kk_files::create(&root, &path, folder)).await
    }

    pub async fn rename_path(
        &self,
        project: &str,
        from: String,
        to: String,
    ) -> Result<Value, String> {
        let root = root(&self.project(project)?);
        self.finder.forget_names();
        let names = (from.clone(), to.clone());
        let renamed = work(move || kk_files::rename(&root, &from, &to)).await?;
        self.debuggers.renamed(project, &names.0, &names.1);
        Ok(renamed)
    }

    /// The full path of something in a project, which is not the project's folder itself.
    fn inside(&self, project: &str, path: &str) -> Result<PathBuf, String> {
        let root = root(&self.project(project)?);
        let full = kk_files::resolve(&root, path).map_err(|error| error.to_string())?;
        if full == root { Err("This is the project's own folder.".into()) } else { Ok(full) }
    }

    pub async fn delete_path(&self, project: &str, path: &str) -> Result<Value, String> {
        let full = self.inside(project, path)?;
        self.finder.forget_names();
        let delete = tokio::task::spawn_blocking(move || {
            // The Recycle Bin understands only backslashes.
            let full = PathBuf::from(full.to_string_lossy().replace('/', "\\"));
            kk_platform::recycle(&full)
        });
        let deleted = delete.await.map_err(|error| error.to_string())?;
        deleted.map_err(|error| format!("'{path}' could not be deleted: {error}"))?;
        Ok(Value::Null)
    }

    pub async fn reveal_path(&self, project: &str, path: &str) -> Result<Value, String> {
        let root = root(&self.project(project)?);
        let full = kk_files::resolve(&root, path).map_err(|error| error.to_string())?;
        let shown = tokio::task::spawn_blocking(move || kk_platform::reveal(&full)).await;
        shown.map_err(|error| error.to_string())?.map_err(|error| error.to_string())?;
        Ok(Value::Null)
    }

    /// Which of some texts, such as words from a terminal, are files of the project.
    pub async fn check_paths(
        &self,
        project: &str,
        mut paths: Vec<String>,
    ) -> Result<Value, String> {
        let root = root(&self.project(project)?);
        paths.truncate(MAX_CHECKED);
        let check = move |path: String| {
            let absolute = Path::new(&path).is_absolute();
            let inner = if absolute {
                kk_files::relative(&root, Path::new(&path))?
            } else {
                path.trim_start_matches("./").trim_start_matches(".\\").replace('\\', "/")
            };
            let full = kk_files::resolve(&root, &inner).ok()?;
            full.is_file().then_some(inner)
        };
        work(move || Ok(paths.into_iter().map(check).collect::<Vec<_>>())).await
    }

    // ----- reviewing what Claude changed -----

    fn with_reviews<T>(&self, edit: impl FnOnce(&mut kk_files::Reviews) -> T) -> T {
        let (result, list) = {
            let mut reviews = self.reviews.lock().unwrap_or_else(PoisonError::into_inner);
            let result = edit(&mut reviews);
            (result, reviews.list().to_vec())
        };
        self.board.update(|state| state.reviews = list);
        result
    }

    /// Remembers what a file was before Claude changed it.
    pub async fn file_changed(self: &Arc<Self>, project: &str, path: &str, before: Option<String>) {
        let Ok(project) = self.project(project) else { return };
        let Some(inner) = kk_files::relative(&root(&project), Path::new(path)) else { return };
        let host = self.clone();
        let remember = move || {
            let before = before.map(|text| text.replace("\r\n", "\n"));
            let done = host.with_reviews(|all| all.changed(&project.id, &inner, before.as_deref()));
            if let Err(error) = done {
                tracing::warn!(%error, "a change could not be kept for review");
            }
        };
        let _ = tokio::task::spawn_blocking(remember).await;
    }

    pub async fn review_before(
        self: &Arc<Self>,
        project: String,
        path: String,
    ) -> Result<Value, String> {
        let host = self.clone();
        work(move || {
            let reviews = host.reviews.lock().unwrap_or_else(PoisonError::into_inner);
            Ok(reviews.before(&project, &path).map(|text| Before { text }))
        })
        .await
    }

    pub async fn accept_part(
        self: &Arc<Self>,
        project: String,
        path: String,
        before: String,
    ) -> Result<Value, String> {
        let host = self.clone();
        let accept = move || host.with_reviews(|all| all.accept_part(&project, &path, &before));
        let accepted = tokio::task::spawn_blocking(accept).await.map_err(|e| e.to_string())?;
        accepted.map_err(|error| format!("The review could not be saved: {error}"))?;
        Ok(Value::Null)
    }

    pub async fn finish_review(
        self: &Arc<Self>,
        project: String,
        path: Option<String>,
    ) -> Result<Value, String> {
        let host = self.clone();
        work(move || {
            host.with_reviews(|all| all.finish(&project, path.as_deref()));
            Ok(())
        })
        .await
    }
}

/// What one window watches and searches. Both end with its connection.
pub struct WindowFiles {
    host: Arc<Host>,
    writer: mpsc::Sender<Outgoing>,
    watches: Mutex<HashMap<String, Watch>>,
    changed: Arc<Notify>,
    /// The search that counts. Older ones stop when they see another number.
    search: Arc<AtomicU32>,
}

impl WindowFiles {
    pub fn new(host: Arc<Host>, writer: mpsc::Sender<Outgoing>) -> Self {
        Self {
            host,
            writer,
            watches: Mutex::default(),
            changed: Arc::default(),
            search: Arc::default(),
        }
    }

    /// Sets which projects are watched.
    pub async fn watch(self: &Arc<Self>, mut projects: Vec<String>) -> Result<Value, String> {
        projects.truncate(MAX_WATCHED);
        let this = self.clone();
        let set = tokio::task::spawn_blocking(move || {
            let mut watches = this.watches.lock().unwrap_or_else(PoisonError::into_inner);
            watches.retain(|id, _| projects.contains(id));
            for id in projects {
                let Ok(project) = this.host.project(&id) else { continue };
                if watches.contains_key(&id) {
                    continue;
                }
                let changed = this.changed.clone();
                match Watch::new(&root(&project), move || changed.notify_one()) {
                    Ok(watch) => drop(watches.insert(id, watch)),
                    // Network folders may not support it. The tree still works, with Refresh.
                    Err(error) => tracing::warn!(%error, "a project cannot be watched"),
                }
            }
        });
        set.await.map_err(|error| error.to_string())?;
        Ok(Value::Null)
    }

    /// Reports changes until the window is gone.
    pub async fn tell_changes(self: Arc<Self>) {
        loop {
            self.changed.notified().await;
            tokio::time::sleep(GATHER).await;
            let news: Vec<_> = {
                let watches = self.watches.lock().unwrap_or_else(PoisonError::into_inner);
                watches.iter().map(|(id, watch)| (id.clone(), watch.take())).collect()
            };
            self.host.finder.forget_names();
            for (project, news) in news {
                if !news.all && !news.git && news.paths.is_empty() {
                    continue;
                }
                let paths: Vec<String> = news.paths.into_iter().collect();
                if !paths.is_empty() {
                    let (host, id, paths) = (self.host.clone(), project.clone(), paths.clone());
                    let tell = move || host.languages.changed_on_disk(&id, &paths);
                    let _ = tokio::task::spawn_blocking(tell).await;
                }
                let (all, git) = (news.all, news.git);
                let event = HostEvent::Files { project, paths, all, git };
                if !self.send(event).await {
                    return;
                }
            }
        }
    }

    async fn send(&self, event: HostEvent) -> bool {
        self.writer.send(Outgoing::Message(FromHost::Event { event })).await.is_ok()
    }

    /// Ends the search that runs, and starts another if there is something to look for.
    pub async fn search(
        &self,
        id: u32,
        projects: Vec<String>,
        query: Query,
    ) -> Result<Value, String> {
        self.search.store(id, Ordering::SeqCst);
        if query.text.is_empty() {
            return Ok(Value::Null);
        }
        let projects: Vec<SavedProject> =
            projects.iter().filter_map(|project| self.host.project(project).ok()).collect();
        let (current, writer) = (self.search.clone(), self.writer.clone());
        let tell = move |project: &str, files, complete| {
            let event = HostEvent::Found { search: id, project: project.into(), files, complete };
            current.load(Ordering::SeqCst) == id
                && writer.blocking_send(Outgoing::Message(FromHost::Event { event })).is_ok()
        };
        work(move || {
            let started = Instant::now();
            let lines = AtomicUsize::new(0);
            let mut complete = true;
            for project in &projects {
                let found = |file| tell(&project.id, vec![file], None);
                complete &= kk_files::search(&root(project), &query, &lines, found)?;
            }
            tell("", Vec::new(), Some(complete));
            tracing::debug!(time = ?started.elapsed(), "searched");
            Ok(())
        })
        .await
    }

    /// Stops everything. Called when the window is gone.
    pub fn end(&self) {
        self.search.store(u32::MAX, Ordering::SeqCst);
        self.watches.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }
}
