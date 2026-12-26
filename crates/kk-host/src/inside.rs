//! What the window asks of a single conversation beyond talking: information screens, going back
//! to an earlier point, finding files, exporting.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use kk_claude::{SessionHandle, facts, history, pages, tool};
use kk_ipc::{Act, Done, Exported, Page, Phase, Row, Section, Topic};
use kk_platform::spawn_detached;
use kk_store::{SavedCut, SavedPane};
use serde_json::Value;
use tokio::sync::oneshot;
use tokio::time::timeout;

use crate::host::{Host, reply};
use crate::session::Command;
use crate::transcript::Transcript;

/// Starting the CLI can take a while on a busy PC.
const WAKE_LIMIT: Duration = Duration::from_secs(90);
/// Lists that are slow to make are kept this long.
const KEEP: Duration = Duration::from_secs(60);
const MAX_EXPORT: usize = 32 * 1024 * 1024;

type Kept<T> = Mutex<Option<(String, Instant, Arc<T>)>>;

/// Remembers the last file list and plugin list, so that typing a search stays quick.
#[derive(Default)]
pub struct Finder {
    files: Kept<Vec<String>>,
    plugins: Kept<tool::Plugins>,
}

fn kept<T>(slot: &Kept<T>, key: &str) -> Option<Arc<T>> {
    let slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
    let fresh = slot.as_ref().filter(|(of, at, _)| of == key && at.elapsed() < KEEP);
    fresh.map(|(_, _, list)| list.clone())
}

fn keep<T>(slot: &Kept<T>, key: &str, list: T) -> Arc<T> {
    let list = Arc::new(list);
    let entry = (key.to_owned(), Instant::now(), list.clone());
    *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(entry);
    list
}

fn forget<T>(slot: &Kept<T>, when: impl Fn(Duration) -> bool) {
    let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
    if slot.as_ref().is_some_and(|(_, at, _)| when(at.elapsed())) {
        *slot = None;
    }
}

impl Finder {
    pub fn names(&self, folder: &str) -> Option<Arc<Vec<String>>> {
        kept(&self.files, folder)
    }

    pub fn keep_names(&self, folder: String, names: Arc<Vec<String>>) {
        let entry = (folder, Instant::now(), names);
        *self.files.lock().unwrap_or_else(PoisonError::into_inner) = Some(entry);
    }

    pub fn forget_names(&self) {
        forget(&self.files, |_| true);
    }

    pub fn forget_old(&self) {
        forget(&self.files, |age| age >= KEEP);
        forget(&self.plugins, |age| age >= KEEP);
    }
}

impl Host {
    /// The running process of a session. Starts it if it is asleep.
    pub async fn borrow(&self, session: &str) -> Result<SessionHandle, String> {
        let (give, take) = oneshot::channel();
        self.tell(session, Command::Borrow(give)).await?;
        let handle = timeout(WAKE_LIMIT, take).await;
        let late = || "The session did not start in time.".to_owned();
        handle.map_err(|_| late())?.map_err(|_| "The session was closed.".to_owned())?
    }

    // ----- waiting messages -----

    pub async fn move_to_background(&self, session: &str, tool: &str) -> Result<Value, String> {
        let handle = self.borrow(session).await?;
        let moved = handle.move_to_background(tool).await.map_err(|error| error.to_string())?;
        Ok(Value::Bool(moved))
    }

    pub async fn take_back(&self, session: &str, message: String) -> Result<Value, String> {
        // Asked first, because the CLI can report the removal before it answers.
        let taken = self.tell(session, Command::Waiting(message.clone())).await?;
        if taken.is_null() {
            return Ok(taken);
        }
        let handle = self.borrow(session).await?;
        if !handle.take_back(&message).await.map_err(|error| error.to_string())? {
            return Ok(Value::Null);
        }
        self.tell(session, Command::Taken(message)).await?;
        Ok(taken)
    }

    pub async fn send_now(&self, session: &str, message: &str) -> Result<Value, String> {
        if self.tell(session, Command::Waiting(message.to_owned())).await?.is_null() {
            return Ok(Value::Bool(false));
        }
        let handle = self.borrow(session).await?;
        self.desktop.release(session);
        handle.send_now(message).await.map(Value::Bool).map_err(|error| error.to_string())
    }

    // ----- going back -----

    pub async fn preview_rewind(&self, session: &str, message: &str) -> Result<Value, String> {
        let handle = self.borrow(session).await?;
        let answer = handle.rewind_files(message, true).await;
        reply(facts::rewind_preview(&answer.map_err(|error| error.to_string())?))
    }

    /// Where a message is in the conversation. `None` if it is the first one.
    async fn place(&self, session: &str, message: &str) -> Result<Option<SavedCut>, String> {
        let (file, _) =
            self.conversation_file(session).ok_or("This conversation is not saved yet.")?;
        let id = message.to_owned();
        let place = tokio::task::spawn_blocking(move || history::find(&file, &id));
        let place = place.await.map_err(|error| error.to_string())?;
        let place = place.map_err(|error| format!("The history could not be read: {error}"))?;
        let place = place.ok_or("This message is not in the saved conversation.")?;
        Ok(place.after.map(|after| SavedCut { after, offset: place.offset }))
    }

    pub async fn rewind(
        &self,
        session: &str,
        message: &str,
        files: bool,
        conversation: bool,
    ) -> Result<Value, String> {
        let working = [Phase::Running, Phase::NeedsYou];
        let busy = self.board.read(|state| {
            state.sessions.iter().any(|s| s.id == session && working.contains(&s.phase))
        });
        if busy {
            return Err("The session is working. Stop it first.".into());
        }
        // Found before anything changes, so that a failure changes nothing.
        let cut = if conversation { Some(self.place(session, message).await?) } else { None };
        if files {
            let handle = self.borrow(session).await?;
            let answer = handle.rewind_files(message, false).await;
            let answer = facts::rewind_preview(&answer.map_err(|error| error.to_string())?);
            if !answer.files {
                return Err(answer.reason.unwrap_or("The files could not be restored.".into()));
            }
        }
        if let Some(cut) = cut {
            self.tell(session, Command::Cut(cut)).await?;
            self.board.transcript(session, Transcript::clear);
            self.load(session).await;
        }
        Ok(Value::Null)
    }

    pub async fn branch(self: &Arc<Self>, session: &str, message: &str) -> Result<Value, String> {
        let cut = self.place(session, message).await?;
        let from = self.pane(session)?;
        let id = self.open_pane(SavedPane {
            // Without anything before the message, the branch is simply a new conversation.
            conversation: if cut.is_some() { from.conversation } else { None },
            cut,
            project: from.project,
            title: from.title,
            model: from.model,
            effort: from.effort,
            no_thinking: from.no_thinking,
            use_chrome: from.use_chrome,
            ..SavedPane::default()
        });
        reply(id)
    }

    // ----- information screens -----

    pub async fn page(&self, session: &str, topic: Topic, search: &str) -> Result<Value, String> {
        let project = self.project_of(session)?;
        match topic {
            Topic::Settings => reply(self.settings(&project.folder)),
            Topic::Plugins => {
                let folder = PathBuf::from(&project.folder);
                let plugins = match kept(&self.finder.plugins, &project.folder) {
                    Some(plugins) => plugins,
                    None => {
                        let program = self.cli().await?.path;
                        let found = tool::list_plugins(&program, &folder).await?;
                        keep(&self.finder.plugins, &project.folder, found)
                    }
                };
                reply(plugins.page(search))
            }
            Topic::Agents => {
                self.borrow(session).await?;
                reply(pages::agents(&self.board.details(&project.id)))
            }
            _ => {
                let handle = self.borrow(session).await?;
                let mut page =
                    pages::page(&handle, topic).await.map_err(|error| error.to_string())?;
                if topic == Topic::Mcp {
                    let levels = self.sharing(Path::new(&project.folder)).await?;
                    for row in page.sections.iter_mut().flat_map(|section| &mut section.rows) {
                        row.sharing = levels.get(&row.label).copied();
                    }
                }
                reply(page)
            }
        }
    }

    fn settings(&self, folder: &str) -> Page {
        let file = |label: &str, path: PathBuf| {
            let path = path.to_string_lossy().into_owned();
            Row {
                label: label.into(),
                note: path.clone(),
                acts: vec![Act::OpenPath { path }],
                ..Row::default()
            }
        };
        let project = Path::new(folder).join(".claude");
        let rows = vec![
            file("@userSettings", self.options.home.join(".claude").join("settings.json")),
            file("@projectSettings", project.join("settings.json")),
            file("@localSettings", project.join("settings.local.json")),
            file("@appFolder", self.options.data.clone()),
        ];
        Page { sections: vec![Section { title: "@files".into(), rows }] }
    }

    pub async fn act(&self, session: &str, act: Act) -> Result<Value, String> {
        let project = self.project_of(session)?;
        let folder = PathBuf::from(&project.folder);
        match &act {
            Act::OpenPath { path } => {
                let path = PathBuf::from(path);
                let open = tokio::task::spawn_blocking(move || open_path(&path));
                open.await.map_err(|error| error.to_string())??;
            }
            Act::Share { server, sharing } => self.share(server, *sharing).await,
            Act::AddRule { .. } | Act::RemoveRule { .. } => {
                tool::edit_rule(&self.cli().await?.path, &folder, &act).await?;
            }
            Act::Plugin { plugin, what, scope } => {
                let program = self.cli().await?.path;
                tool::change_plugin(&program, &folder, plugin, *what, scope.as_deref()).await?;
                forget(&self.finder.plugins, |_| true);
                let handle = self.borrow(session).await?;
                let loaded = handle.request("reload_plugins", Value::Null, KEEP).await;
                let loaded = loaded.map_err(|error| error.to_string())?;
                self.board.edit_details(&project.id, |details| {
                    facts::refresh_details(details, &loaded);
                });
            }
            _ => {
                let handle = self.borrow(session).await?;
                let done = pages::act(&handle, &act).await.ok_or("This cannot be done here.")?;
                let done = done.map_err(|error| error.to_string())?;
                if let Act::Remote { on } = act {
                    let address = done.url.clone().filter(|_| on);
                    self.tell(session, Command::Remote(address)).await?;
                }
                return reply(done);
            }
        }
        reply(Done::default())
    }

    pub async fn export(&self, session: &str, path: Option<String>) -> Result<Value, String> {
        let handle = self.borrow(session).await?;
        let answer = handle.request("export_conversation", Value::Null, WAKE_LIMIT).await;
        let answer = answer.map_err(|error| error.to_string())?;
        let text = |key: &str| answer.get(key).and_then(Value::as_str).unwrap_or_default();
        let exported =
            Exported { name: text("default_filename").into(), text: text("text").into() };
        let Some(path) = path else {
            if exported.text.len() > MAX_EXPORT {
                return Err("This conversation is too long to copy. Save it to a file.".into());
            }
            return reply(exported);
        };
        let write = tokio::task::spawn_blocking(move || std::fs::write(path, exported.text));
        let written = write.await.map_err(|error| error.to_string())?;
        written.map_err(|error| format!("The file could not be written: {error}"))?;
        Ok(Value::Null)
    }
}

/// Opens a folder or text file in its usual program. Anything that could run is refused.
fn open_path(path: &Path) -> Result<(), String> {
    let end = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    if !path.is_absolute() || !(path.is_dir() || matches!(end.as_str(), "md" | "json" | "txt")) {
        return Err("Only folders and text files can be opened here.".into());
    }
    let failed =
        |error: std::io::Error| format!("'{}' could not be opened: {error}", path.display());
    if !path.exists() {
        if end == "txt" {
            return Err("This file does not exist.".into());
        }
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder).map_err(failed)?;
        }
        // Never replaces a file that appeared meanwhile.
        let mut file = std::fs::File::create_new(path).map_err(failed)?;
        if end == "json" {
            std::io::Write::write_all(&mut file, b"{}\n").map_err(failed)?;
        }
    }
    let path = path.to_string_lossy().replace('/', "\\");
    spawn_detached(Path::new("explorer.exe"), &[&path]).map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_are_never_opened() {
        for path in ["C:\\Windows\\notepad.exe", "C:\\x.bat", "C:\\x.md.lnk", "notes.md", ""] {
            assert!(open_path(Path::new(path)).is_err(), "{path}");
        }
    }
}
