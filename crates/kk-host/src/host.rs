use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kk_claude::{CliBinary, Event, Launch, PermissionMode, SessionHandle, history, locate, start};
use kk_dap::Debuggers;
use kk_files::{Backups, Reviews};
use kk_ipc::{
    ActionFilter, Arrival, Breakpoint, Call, DebugPhase, DesktopUse, HistoryPage, PauseOn, Phase, Profile,
    Project, SavedSession, Sharing, State,
};
use kk_lsp::Languages;
use kk_mcp::desktop::Desktop;
use kk_mcp::{McpConfig, Pool, ServerSpec, discover};
use kk_platform::system_memory;
use kk_proto::Incoming;
use kk_store::{
    ActionLog, Saved, SavedCut, SavedPane, SavedProject, StateFile, Wanted, list_actions,
};
use kk_term::Terminals;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::{Mutex as AsyncMutex, Notify, mpsc, oneshot};

use crate::board::Board;
use crate::debug::lasting;
use crate::git::Turns;
use crate::inside::Finder;
use crate::session::{self, Command, Message};
use crate::transcript::Transcript;

pub const PAGE: usize = 200;
const MAX_LISTED: usize = 500;
const MAX_ARCHIVED: usize = 5000;
const IDLE_LIMIT: Duration = Duration::from_secs(10 * 60);
const SERVER_IDLE_LIMIT: Duration = Duration::from_secs(5 * 60);

type Servers = HashMap<String, ServerSpec>;

/// What a session needs to start.
pub struct Prepared {
    pub program: PathBuf,
    pub folder: PathBuf,
    pub profile: Profile,
    pub servers: Servers,
}

pub struct Options {
    /// Where the app keeps its files.
    pub data: PathBuf,
    /// The user's home folder, which holds the CLI's configuration and transcripts.
    pub home: PathBuf,
    /// Use this CLI without looking for one or checking its version.
    pub cli: Option<PathBuf>,
}

pub struct Host {
    pub options: Options,
    pub board: Board,
    pub pool: Pool,
    pub desktop: Arc<Desktop>,
    file: StateFile,
    saved: Mutex<Saved>,
    changed: Notify,
    sessions: Mutex<HashMap<String, mpsc::Sender<Message>>>,
    log: Arc<Mutex<ActionLog>>,
    cli: AsyncMutex<Option<CliBinary>>,
    /// Whether Claude Code is set to use Chrome in every session.
    chrome_default: AtomicBool,
    /// Which servers run under which configuration. Found by asking the CLI, once per host run.
    learned: AsyncMutex<Vec<(McpConfig, Servers)>>,
    /// Servers on this PC that the CLI starts because their settings were not found.
    left: Mutex<HashSet<String>>,
    pub finder: Finder,
    pub terminals: Arc<Terminals>,
    pub backups: Backups,
    /// Locked only for small files on the blocking pool.
    pub reviews: Mutex<Reviews>,
    pub turns: Turns,
    pub languages: Arc<Languages>,
    pub debuggers: Arc<Debuggers>,
    pub quit: Notify,
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as u64)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string().chars().take(12).collect()
}

/// The CLI applies its "Chrome on by default" setting only in a terminal, so the app has to pass
/// it on. Without a readable setting, Chrome stays off.
fn chrome_by_default(config: &[u8]) -> bool {
    serde_json::from_slice::<Value>(config)
        .is_ok_and(|config| config.get("claudeInChromeDefaultEnabled") == Some(&Value::Bool(true)))
}

fn view(project: &SavedProject) -> Project {
    let name = Path::new(&project.folder).file_name();
    let name = name.map_or(project.folder.clone(), |name| name.to_string_lossy().into_owned());
    Project {
        id: project.id.clone(),
        // A copy is called like its branch.
        name: project.branch.clone().unwrap_or(name),
        folder: project.folder.clone(),
        trusted: project.trusted,
        profile: project.profile,
        parent: project.parent.clone(),
        branch: project.branch.clone(),
        languages: !project.no_languages,
    }
}

pub fn reply(value: impl Serialize) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

impl Host {
    pub fn start(options: Options) -> Arc<Self> {
        let file = StateFile::new(&options.data);
        let saved = file.load();
        let reviews = Reviews::load(&options.data);
        let config = std::fs::read(options.home.join(".claude.json")).unwrap_or_default();
        let state = State {
            reviews: reviews.list().to_vec(),
            projects: saved.projects.iter().map(view).collect(),
            layout: saved.layout.clone(),
            prompts: saved.prompts.clone(),
            ..State::default()
        };
        let host = Arc::new(Self {
            pool: Pool::new(options.data.join("cache")),
            desktop: Desktop::new(),
            log: Arc::new(Mutex::new(ActionLog::new(&options.data.join("logs")))),
            backups: Backups::new(&options.data),
            languages: Languages::new(options.data.join("tools")),
            debuggers: Debuggers::new(
                options.data.join("tools"),
                saved.breakpoints.clone(),
                saved.pause_on,
            ),
            options,
            board: Board::new(state),
            file,
            changed: Notify::new(),
            sessions: Mutex::default(),
            cli: AsyncMutex::default(),
            chrome_default: AtomicBool::new(chrome_by_default(&config)),
            learned: AsyncMutex::default(),
            left: Mutex::default(),
            finder: Finder::default(),
            terminals: Arc::default(),
            reviews: Mutex::new(reviews),
            turns: Turns::default(),
            quit: Notify::new(),
            saved: Mutex::new(saved.clone()),
        });
        for pane in saved.sessions {
            let id = pane.id.clone();
            lock(&host.sessions).insert(id, session::spawn(host.clone(), pane));
        }
        tokio::spawn(host.clone().keep_saved());
        tokio::spawn(host.clone().govern());
        tokio::spawn(host.clone().run_prompts());
        tokio::spawn(host.clone().show_terminals());
        tokio::spawn(host.clone().show_languages());
        tokio::spawn(host.clone().show_desktop());
        tokio::spawn(host.clone().show_debuggers());
        host
    }

    // ----- calls from the window -----

    pub async fn call(self: &Arc<Self>, call: Call) -> Result<Value, String> {
        match call {
            Call::AddProject { folder } => self.add_project(&folder).and_then(reply),
            Call::TrustProject { project } => {
                self.edit_project(&project, |project| project.trusted = true)
            }
            Call::RemoveProject { project } => {
                // Its copies only make sense together with it. Their folders stay too.
                let copies = self.board.read(|state| {
                    let copies =
                        state.projects.iter().filter(|p| p.parent.as_ref() == Some(&project));
                    copies.map(|copy| copy.id.clone()).collect::<Vec<_>>()
                });
                for id in copies {
                    self.forget_project(&id).await?;
                }
                self.forget_project(&project).await.map(|()| Value::Null)
            }
            Call::SetLanguages { project, on } => {
                let done = self.edit_project(&project, |project| project.no_languages = !on);
                if !on {
                    self.languages.forget(Some(&project));
                }
                done
            }
            Call::AddWorktree { project, name } => {
                self.add_worktree(&project, &name).await.and_then(reply)
            }
            Call::RemoveWorktree { project, force } => {
                self.remove_worktree(&project, force).await.map(|()| Value::Null)
            }
            Call::ListActions { filter } => self.list_actions(filter).await,
            Call::SavePrompt { prompt } => self.save_prompt(prompt).and_then(reply),
            Call::RemovePrompt { prompt } => {
                self.edit(|saved| saved.prompts.retain(|other| other.id != prompt));
                Ok(Value::Null)
            }
            Call::RunPrompt { prompt } => self.run_prompt(&prompt).await.and_then(reply),
            Call::SkipPrompt { prompt } => self.edit_prompt(&prompt, |prompt| {
                prompt.missed = None;
                prompt.problem = None;
            }),
            Call::Archive { conversation, on } => {
                let pane = self.pane(&conversation).ok();
                if pane.is_some() {
                    self.close_session(&conversation).await;
                }
                // A session without a message has nothing to keep.
                let Some(conversation) = pane.map_or(Some(conversation), |pane| pane.conversation)
                else {
                    return Ok(Value::Null);
                };
                self.edit(|saved| {
                    saved.archived.retain(|other| *other != conversation);
                    if on {
                        saved.archived.push(conversation);
                        let extra = saved.archived.len().saturating_sub(MAX_ARCHIVED);
                        saved.archived.drain(..extra);
                    }
                });
                Ok(Value::Null)
            }
            Call::SetProfile { project, profile } => {
                self.edit_project(&project, |project| project.profile = profile)?;
                for id in self.sessions_of(&project) {
                    let _ = self.tell(&id, Command::SetProfile(profile)).await;
                }
                Ok(Value::Null)
            }
            Call::OpenSession { project, saved } => {
                self.open_session(&project, saved).and_then(reply)
            }
            Call::CloseSession { session } => {
                self.close_session(&session).await;
                Ok(Value::Null)
            }
            Call::Send { session, text, images } => {
                self.tell(&session, Command::Send { text, images }).await
            }
            Call::Interrupt { session } => self.tell(&session, Command::Interrupt).await,
            Call::Decide { session, request, answer } => {
                self.tell(&session, Command::Decide { request, answer }).await
            }
            Call::SetModel { session, model } => {
                self.tell(&session, Command::SetModel(model)).await
            }
            Call::Wake { session } => self.tell(&session, Command::Wake).await,
            Call::Sleep { session } => self.tell(&session, Command::Sleep).await,
            Call::Pin { session, pinned } => self.tell(&session, Command::Pin(pinned)).await,
            Call::SaveDraft { session, text } => self.tell(&session, Command::Draft(text)).await,
            Call::Earlier { session, before } => self.earlier(&session, before).await,
            Call::Details { session } => {
                let project = self.project_of(&session).map(|project| project.id);
                reply(self.board.details(&project.unwrap_or_default()))
            }
            Call::ListSaved { project } => self.list_saved(&project).await,
            Call::SaveLayout { layout } => {
                self.edit(|saved| saved.layout = layout);
                Ok(Value::Null)
            }
            Call::Rename { session, title } => self.tell(&session, Command::Rename(title)).await,
            Call::Clear { session } => {
                self.tell(&session, Command::Cut(None)).await?;
                self.board.transcript(&session, Transcript::clear);
                Ok(Value::Null)
            }
            Call::SetEffort { session, effort } => {
                self.tell(&session, Command::SetEffort(effort)).await
            }
            Call::SetThinking { session, on } => {
                self.tell(&session, Command::SetThinking(on)).await
            }
            Call::SetFast { session, on } => {
                // Only a running process has this switch.
                self.borrow(&session).await?;
                self.tell(&session, Command::SetFast(on)).await
            }
            Call::SetChrome { session, on } => self.tell(&session, Command::SetChrome(on)).await,
            Call::OpenConductor => self.open_conductor().and_then(reply),
            Call::SetDesktop { session, on } => self.tell(&session, Command::SetDesktop(on)).await,
            Call::ContinueDesktop => {
                self.desktop.resume(None);
                Ok(Value::Null)
            }
            Call::TakeBack { session, message } => self.take_back(&session, message).await,
            Call::MoveToBackground { session, tool } => {
                self.move_to_background(&session, &tool).await
            }
            Call::MoveUp { session, message } => {
                self.tell(&session, Command::MoveUp(message)).await
            }
            Call::PreviewRewind { session, message } => {
                self.preview_rewind(&session, &message).await
            }
            Call::Rewind { session, message, files, conversation } => {
                self.rewind(&session, &message, files, conversation).await
            }
            Call::Branch { session, message } => self.branch(&session, &message).await,
            Call::Page { session, topic, search } => self.page(&session, topic, &search).await,
            Call::Act { session, act } => self.act(&session, act).await,
            Call::FindFiles { project, text } => self.find_files(&project, text).await,
            Call::ListFolder { project, folder } => self.list_folder(&project, folder).await,
            Call::ReadFile { project, path } => self.read_file(&project, path).await,
            Call::ReadPicture { path } => self.read_picture(path).await,
            Call::WriteFile { project, path, saving } => {
                self.write_file(&project, path, saving).await
            }
            Call::KeepUnsaved { project, path, unsaved } => {
                self.keep_unsaved(&project, path, unsaved).await
            }
            Call::CreatePath { project, path, folder } => {
                self.create_path(&project, path, folder).await
            }
            Call::RenamePath { project, from, to } => self.rename_path(&project, from, to).await,
            Call::DeletePath { project, path } => self.delete_path(&project, &path).await,
            Call::RevealPath { project, path } => self.reveal_path(&project, &path).await,
            Call::CheckPaths { project, paths } => self.check_paths(&project, paths).await,
            Call::ReviewBefore { project, path } => self.review_before(project, path).await,
            Call::AcceptPart { project, path, before } => {
                self.accept_part(project, path, before).await
            }
            Call::FinishReview { project, path } => self.finish_review(project, path).await,
            Call::Export { session, path } => self.export(&session, path).await,
            Call::Terminal { session, sign_in } => self.terminal(&session, sign_in).await,
            Call::GitStatus { project } => self.git_status(&project).await,
            Call::GitCompare { project, path, from, compare } => {
                self.git_compare(&project, &path, from, compare).await
            }
            Call::GitHistory { project, skip, path } => {
                self.git_history(&project, skip, path).await
            }
            Call::GitDetails { project, id } => self.git_details(&project, &id).await,
            Call::GitBranches { project } => self.git_branches(&project).await,
            Call::GitStashes { project } => self.git_stashes(&project).await,
            Call::PullRequests { project } => self.pull_requests(&project).await,
            Call::SuggestMessage { project } => self.suggest_message(&project).await,
            Call::Git { project, act } => self.git(&project, act).await,
            Call::SyncText { project, path, text } => self.sync_text(&project, &path, text),
            Call::CloseText { project, path } => {
                self.languages.close(&project, &path);
                Ok(Value::Null)
            }
            Call::Code { project, path, ask } => self.languages.ask(&project, &path, ask).await,
            Call::InstallServer { project, language } => {
                self.languages.install(&project, &language).map(|()| Value::Null)
            }
            Call::RestartServer { project, language } => {
                self.languages.restart(&project, &language).map(|()| Value::Null)
            }
            call @ (Call::DebugConfigs { .. }
            | Call::InstallDebugger { .. }
            | Call::StartDebug { .. }
            | Call::DebugAct { .. }
            | Call::DebugAsk { .. }
            | Call::SetBreakpoints { .. }
            | Call::SetPauseOn { .. }) => self.debug(call).await,
            Call::StopAll => {
                let ids: Vec<String> = lock(&self.sessions).keys().cloned().collect();
                for id in ids {
                    let _ = self.tell(&id, Command::Stop).await;
                }
                Ok(Value::Null)
            }
            Call::Quit => {
                self.quit.notify_one();
                Ok(Value::Null)
            }
            Call::Shells => self.shells().await,
            Call::OpenTerminal { project, shell, folder, columns, rows } => {
                self.open_terminal(&project, shell, folder, (columns, rows)).await
            }
            Call::WriteTerminal { terminal, text } => {
                let written = self.terminals.write(terminal, text);
                written.map(|()| Value::Null).map_err(|error| error.to_string())
            }
            Call::ResizeTerminal { terminal, columns, rows } => {
                let resized = self.terminals.resize(terminal, columns, rows);
                resized.map(|()| Value::Null).map_err(|error| error.to_string())
            }
            Call::CloseTerminal { terminal } => self.close_terminal(terminal).await,
            // Handled by the connection, because they belong to one window.
            Call::Watch { .. }
            | Call::ViewTerminals { .. }
            | Call::SeenTerminal { .. }
            | Call::WatchFiles { .. }
            | Call::Search { .. } => Ok(Value::Null),
        }
    }

    pub async fn tell(&self, session: &str, command: Command) -> Result<Value, String> {
        let sender = lock(&self.sessions).get(session).cloned();
        let sender = sender.ok_or("This session no longer exists.")?;
        let (reply, answer) = oneshot::channel();
        let gone = "The session is not responding.";
        sender.send(Message { command, reply }).await.map_err(|_| gone)?;
        answer.await.map_err(|_| gone)?
    }

    pub(crate) fn add_project(&self, folder: &str) -> Result<String, String> {
        let path = Path::new(folder);
        if !path.is_dir() || path.is_relative() {
            return Err(format!("'{folder}' is not a folder."));
        }
        let same = |other: &str| {
            let plain = |text: &str| text.replace('/', "\\").trim_end_matches('\\').to_lowercase();
            plain(other) == plain(folder)
        };
        let known =
            lock(&self.saved).projects.iter().find(|p| same(&p.folder)).map(|p| p.id.clone());
        if let Some(id) = known {
            return Ok(id);
        }
        let project = SavedProject {
            id: new_id(),
            folder: folder.to_owned(),
            trusted: false,
            ..SavedProject::default()
        };
        let id = project.id.clone();
        self.edit(|saved| saved.projects.push(project));
        Ok(id)
    }

    /// Ends everything of a project and takes it off the list.
    async fn forget_project(self: &Arc<Self>, project: &str) -> Result<(), String> {
        for id in self.sessions_of(project) {
            self.close_session(&id).await;
        }
        self.close_terminals(Some(project.to_owned())).await;
        self.languages.forget(Some(project));
        self.debuggers.forget(Some(project));
        self.finish_review(project.to_owned(), None).await?;
        self.edit(|saved| {
            saved.projects.retain(|p| p.id != project);
            saved.prompts.retain(|prompt| prompt.project.as_deref() != Some(project));
        });
        Ok(())
    }

    /// Makes a copy of a project's repository as a project of its own, with the same rights.
    async fn add_worktree(&self, project: &str, name: &str) -> Result<String, String> {
        let own = self.project(project)?;
        let parent = own.parent.clone().unwrap_or(own.id);
        let folder = self.make_worktree(&parent, name).await?;
        let copy = SavedProject {
            id: new_id(),
            folder: folder.to_string_lossy().into_owned(),
            trusted: true, // it holds the same files as the trusted one
            profile: self.project(&parent)?.profile,
            parent: Some(parent),
            branch: Some(name.trim().to_owned()),
            no_languages: own.no_languages,
        };
        let id = copy.id.clone();
        self.edit(|saved| saved.projects.push(copy));
        Ok(id)
    }

    async fn remove_worktree(self: &Arc<Self>, project: &str, force: bool) -> Result<(), String> {
        let copy = self.project(project)?;
        let parent = copy.parent.clone().ok_or("This project is not a copy.")?;
        let folder = PathBuf::from(&copy.folder);
        if folder.is_dir() && !force {
            match kk_git::has_changes(&folder).await {
                Ok(false) => {}
                Ok(true) => return Err("This copy has changes that are not committed.".into()),
                Err(error) => return Err(error.to_string()),
            }
        }
        self.forget_project(project).await?;
        if folder.is_dir() { self.delete_worktree(&parent, &folder).await } else { Ok(()) }
    }

    fn edit_project(
        &self,
        id: &str,
        edit: impl FnOnce(&mut SavedProject),
    ) -> Result<Value, String> {
        let mut found = false;
        self.edit(|saved| {
            if let Some(project) = saved.projects.iter_mut().find(|project| project.id == id) {
                found = true;
                edit(project);
            }
        });
        found.then_some(Value::Null).ok_or_else(|| "This project no longer exists.".into())
    }

    /// The sessions that a central session started.
    pub fn led_by(&self, conductor: &str) -> Vec<SavedPane> {
        let saved = lock(&self.saved);
        let led = |pane: &&SavedPane| pane.led_by.as_deref() == Some(conductor);
        saved.sessions.iter().filter(led).cloned().collect()
    }

    /// Tells the window that a session came to be, so that it gets a pane.
    pub fn arrive(&self, session: &str) {
        let seq = now_ms();
        self.board.update(|state| {
            let seq = state.arrivals.last().map_or(seq, |last| seq.max(last.seq + 1));
            state.arrivals.push(Arrival { seq, session: session.to_owned() });
            let extra = state.arrivals.len().saturating_sub(20);
            state.arrivals.drain(..extra);
        });
    }

    /// Trusts a folder that the user approved in a plan, with the profile of that plan.
    pub(crate) fn trust_with(&self, project: &str, profile: Profile) -> Result<(), String> {
        self.edit_project(project, |project| {
            project.trusted = true;
            project.profile = profile;
        })
        .map(drop)
    }

    /// The central session. Its project is a folder of its own in the data folder.
    pub(crate) fn open_conductor(self: &Arc<Self>) -> Result<String, String> {
        let existing = lock(&self.saved).sessions.iter().find(|pane| pane.conductor).cloned();
        if let Some(pane) = existing {
            return Ok(pane.id);
        }
        let folder = self.options.data.join("central");
        std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
        let project = self.add_project(&folder.to_string_lossy())?;
        self.trust_with(&project, Profile::Ask)?;
        let pane = SavedPane { project, conductor: true, ..SavedPane::default() };
        Ok(self.open_pane(pane))
    }

    pub fn project(&self, id: &str) -> Result<SavedProject, String> {
        let saved = lock(&self.saved);
        let project = saved.projects.iter().find(|project| project.id == id).cloned();
        project.ok_or_else(|| "This project no longer exists.".into())
    }

    fn sessions_of(&self, project: &str) -> Vec<String> {
        let saved = lock(&self.saved);
        saved.sessions.iter().filter(|s| s.project == project).map(|s| s.id.clone()).collect()
    }

    pub fn open_session(
        self: &Arc<Self>,
        project: &str,
        conversation: Option<String>,
    ) -> Result<String, String> {
        if !self.project(project)?.trusted {
            return Err("Trust this folder first.".into());
        }
        // Two processes must never write to the same conversation.
        let open = lock(&self.saved)
            .sessions
            .iter()
            // A pane with a cut will continue in a copy.
            .find(|pane| {
                conversation.is_some() && pane.conversation == conversation && pane.cut.is_none()
            })
            .map(|pane| pane.id.clone());
        if let Some(id) = open {
            return Ok(id);
        }
        let pane = SavedPane { project: project.to_owned(), conversation, ..SavedPane::default() };
        Ok(self.open_pane(pane))
    }

    /// Gives a pane an id and starts its session.
    pub fn open_pane(self: &Arc<Self>, pane: SavedPane) -> String {
        let pane = SavedPane { id: new_id(), ..pane };
        let id = pane.id.clone();
        self.save_pane(pane.clone());
        lock(&self.sessions).insert(id.clone(), session::spawn(self.clone(), pane));
        id
    }

    pub fn pane(&self, session: &str) -> Result<SavedPane, String> {
        let saved = lock(&self.saved);
        let pane = saved.sessions.iter().find(|pane| pane.id == session).cloned();
        pane.ok_or_else(|| "This session no longer exists.".into())
    }

    pub fn project_of(&self, session: &str) -> Result<SavedProject, String> {
        self.project(&self.pane(session)?.project)
    }

    pub async fn close_session(&self, id: &str) {
        let _ = self.tell(id, Command::Close).await;
        lock(&self.sessions).remove(id);
        self.edit(|saved| saved.sessions.retain(|pane| pane.id != id));
    }

    /// The file of a session's conversation, and where it ends if the user went back.
    pub fn conversation_file(&self, session: &str) -> Option<(PathBuf, Option<u64>)> {
        let pane = self.pane(session).ok()?;
        let (project, conversation) = (pane.project, pane.conversation?);
        let end = pane.cut.map(|SavedCut { offset, .. }| offset);
        // The id becomes part of a path, so it must not contain path characters.
        if !conversation.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return None;
        }
        let folder = PathBuf::from(self.project(&project).ok()?.folder);
        let folder = history::conversations_folder(&self.options.home, &folder);
        Some((folder.join(conversation).with_extension("jsonl"), end))
    }

    /// Loads saved conversations that are about to be shown, and forgets those that are neither
    /// shown nor running.
    pub async fn show(&self, watched: &[String]) {
        for id in watched {
            if !self.board.transcript(id, |transcript| transcript.is_empty()) {
                continue;
            }
            self.load(id).await;
        }
        let unseen: Vec<String> = self.board.read(|state| {
            let asleep = state.sessions.iter().filter(|s| s.phase == Phase::Asleep);
            asleep.map(|s| s.id.clone()).filter(|id| !watched.contains(id)).collect()
        });
        for id in unseen {
            if self.conversation_file(&id).is_some() {
                self.board.transcript(&id, Transcript::clear);
            }
        }
    }

    /// Fills an empty conversation from its file.
    pub async fn load(&self, session: &str) {
        let Some((file, end)) = self.conversation_file(session) else { return };
        let source = file.clone();
        let page = tokio::task::spawn_blocking(move || history::read_page(&file, end, PAGE));
        if let Ok(Ok(page)) = page.await {
            self.board.transcript(session, |transcript| {
                // A message may have been sent while the file was read.
                if transcript.is_empty() {
                    transcript.load(&page.records, page.earlier);
                    transcript.source = Some(source);
                }
            });
        }
    }

    async fn earlier(&self, session: &str, before: u64) -> Result<Value, String> {
        let file = self.board.transcript(session, |transcript| transcript.source.clone());
        let file = file.ok_or("There is no earlier history.")?;
        let read = move || history::read_page(&file, Some(before), PAGE);
        let page = tokio::task::spawn_blocking(read)
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| format!("The history could not be read: {error}"))?;
        let mut transcript = Transcript::default();
        transcript.load(&page.records, page.earlier);
        let items = transcript.changes_since(None).map(|changes| changes.items).unwrap_or_default();
        reply(HistoryPage { items, earlier: page.earlier })
    }

    async fn list_saved(&self, project: &str) -> Result<Value, String> {
        let folder = PathBuf::from(self.project(project)?.folder);
        let folder = history::conversations_folder(&self.options.home, &folder);
        let found = tokio::task::spawn_blocking(move || history::list(&folder, MAX_LISTED));
        let found = found.await.map_err(|error| error.to_string())?;
        let archived = lock(&self.saved).archived.clone();
        let saved = found.into_iter().map(|conversation| SavedSession {
            archived: archived.contains(&conversation.id),
            id: conversation.id,
            title: conversation.title,
            modified: conversation.modified_ms,
            size_mb: (conversation.bytes >> 20) as u32,
        });
        reply(saved.collect::<Vec<_>>())
    }

    // ----- saving -----

    pub fn edit(&self, edit: impl FnOnce(&mut Saved)) {
        let (projects, layout, prompts) = {
            let mut saved = lock(&self.saved);
            edit(&mut saved);
            let projects = saved.projects.iter().map(view).collect();
            (projects, saved.layout.clone(), saved.prompts.clone())
        };
        self.board.update(|state| {
            state.projects = projects;
            state.layout = layout;
            state.prompts = prompts;
        });
        self.changed.notify_one();
    }

    pub fn save_breakpoints(&self, breakpoints: &[Breakpoint], pause_on: PauseOn) {
        let breakpoints = lasting(breakpoints);
        {
            let mut saved = lock(&self.saved);
            if saved.breakpoints == breakpoints && saved.pause_on == pause_on {
                return;
            }
            (saved.breakpoints, saved.pause_on) = (breakpoints, pause_on);
        }
        self.changed.notify_one();
    }

    pub fn save_pane(&self, pane: SavedPane) {
        {
            let mut saved = lock(&self.saved);
            match saved.sessions.iter_mut().find(|other| other.id == pane.id) {
                Some(slot) => *slot = pane,
                None => saved.sessions.push(pane),
            }
        }
        self.changed.notify_one();
    }

    async fn write_state(self: &Arc<Self>) {
        let host = self.clone();
        let write = tokio::task::spawn_blocking(move || {
            let saved = lock(&host.saved).clone();
            host.file.save(&saved)
        });
        if let Ok(Err(error)) = write.await {
            tracing::error!(%error, "could not save the state");
        }
    }

    async fn keep_saved(self: Arc<Self>) {
        loop {
            self.changed.notified().await;
            // Typing changes the draft often; one write covers a burst.
            tokio::time::sleep(Duration::from_millis(500)).await;
            self.write_state().await;
        }
    }

    pub fn log_action(&self, project: &str, id: &str, tool: &str, input: &Value, outcome: &str) {
        let log = self.log.clone();
        let project = self.project(project).map(|p| p.folder).unwrap_or_default();
        let (id, tool) = (id.to_owned(), tool.to_owned());
        let (input, outcome, time) = (input.to_string(), outcome.to_owned(), now_ms());
        tokio::task::spawn_blocking(move || {
            let result = lock(&log).write(time, &project, &id, &tool, &input, &outcome);
            if let Err(error) = result {
                tracing::error!(%error, "could not write the action log");
            }
        });
    }

    async fn list_actions(&self, filter: ActionFilter) -> Result<Value, String> {
        let ActionFilter { project, tool, text, since, before } = filter;
        let project = project.map(|id| self.project(&id)).transpose()?.map(|p| p.folder);
        let wanted = Wanted { project, tool, text, since, before };
        let path = lock(&self.log).path().to_owned();
        let found = tokio::task::spawn_blocking(move || list_actions(&path, &wanted)).await;
        let found = found.map_err(|error| error.to_string())?;
        reply(found.map_err(|error| format!("The action log could not be read: {error}"))?)
    }

    // ----- starting sessions -----

    pub async fn prepare(&self, project: &str, session: &str) -> Result<Prepared, String> {
        let project = self.project(project)?;
        if !project.trusted {
            return Err("Trust this folder first.".into());
        }
        let folder = PathBuf::from(&project.folder);
        if !folder.is_dir() {
            return Err(format!("The folder '{}' is missing.", project.folder));
        }
        // The user may have changed it since. While the file is being replaced, the last answer holds.
        if let Ok(config) = tokio::fs::read(self.options.home.join(".claude.json")).await {
            self.chrome_default.store(chrome_by_default(&config), Ordering::Relaxed);
        }
        let program = self.cli().await?.path;
        let mut servers = self.servers(&program, &folder).await;
        let levels = lock(&self.saved).sharing.clone();
        servers.retain(|name, spec| match levels.get(name) {
            Some(Sharing::Native) => false,
            Some(Sharing::Session) => {
                spec.owner = session.to_owned();
                spec.folder.clone_from(&folder);
                true
            }
            Some(Sharing::Project) => {
                spec.owner.clone_from(&project.folder);
                spec.folder.clone_from(&folder);
                true
            }
            Some(Sharing::All) | None => true,
        });
        Ok(Prepared { program, folder, profile: project.profile, servers })
    }

    pub fn chrome_default(&self) -> bool {
        self.chrome_default.load(Ordering::Relaxed)
    }

    pub async fn cli(&self) -> Result<CliBinary, String> {
        let mut slot = self.cli.lock().await;
        if let Some(cli) = slot.as_ref().filter(|cli| cli.path.is_file()) {
            return Ok(cli.clone());
        }
        let found = match &self.options.cli {
            Some(path) => Ok(CliBinary { path: path.clone(), version: kk_claude::MINIMUM_VERSION }),
            None => locate(None).await.map_err(|error| error.to_string()),
        };
        let problem = found.as_ref().err().cloned();
        self.board.update(|state| state.problem = problem);
        *slot = Some(found.clone()?);
        found
    }

    /// Who shares each local MCP server of a project.
    pub async fn sharing(&self, folder: &Path) -> Result<HashMap<String, Sharing>, String> {
        let program = self.cli().await?.path;
        let servers = self.servers(&program, folder).await;
        let levels = lock(&self.saved).sharing.clone();
        let level = |name: &String, spec: &ServerSpec| {
            let usual =
                if spec.folder == self.options.home { Sharing::All } else { Sharing::Project };
            levels.get(name).copied().unwrap_or(usual)
        };
        Ok(servers.iter().map(|(name, spec)| (name.clone(), level(name, spec))).collect())
    }

    /// Running sessions change over as soon as they are idle.
    pub async fn share(&self, server: &str, sharing: Sharing) {
        self.edit(|saved| {
            saved.sharing.insert(server.to_owned(), sharing);
        });
        let ids: Vec<String> = lock(&self.sessions).keys().cloned().collect();
        for id in ids {
            let _ = self.tell(&id, Command::Renew).await;
        }
    }

    /// The local MCP servers the host should serve for a project. If they cannot be found out,
    /// the CLI starts its own, which works but uses more memory.
    async fn servers(&self, program: &Path, folder: &Path) -> Servers {
        let config = {
            let (home, folder) = (self.options.home.clone(), folder.to_owned());
            tokio::task::spawn_blocking(move || McpConfig::read(&home, &folder)).await
        };
        let Ok(config) = config else { return Servers::new() };
        // Holding the lock makes sessions that start together wait for one answer.
        let mut learned = self.learned.lock().await;
        if let Some((_, servers)) = learned.iter().find(|(known, _)| *known == config) {
            return servers.clone();
        }
        match self.learn(program, folder, &config).await {
            Ok(servers) => {
                learned.truncate(31);
                learned.insert(0, (config, servers.clone()));
                servers
            }
            Err(error) => {
                tracing::warn!(error, "could not list the MCP servers");
                Servers::new()
            }
        }
    }

    async fn learn(
        &self,
        program: &Path,
        folder: &Path,
        config: &McpConfig,
    ) -> Result<Servers, String> {
        let mut servers = Servers::new();
        // Claiming a server can reveal a plugin's duplicate, so repeat until nothing is new.
        for _ in 0..4 {
            let launch = Launch {
                program: program.to_owned(),
                folder: folder.to_owned(),
                mode: PermissionMode::Plan,
                allow_full: false,
                resume: None,
                resume_at: None,
                effort: None,
                chrome: false,
                claimed_mcp: servers.keys().cloned().collect(),
                suggestions: false,
                save_transcript: false,
            };
            let (handle, mut events) = start(&launch).map_err(|error| error.to_string())?;
            let refusing = handle.clone();
            tokio::spawn(async move {
                while let Some(event) = events.recv().await {
                    if let Event::Message(Incoming::ControlRequest { id, .. }) = event {
                        let _ = refusing.refuse(&id, "only listing servers").await;
                    }
                }
            });
            let status = async {
                handle.initialize().await?;
                handle.request("mcp_status", Value::Null, Duration::from_secs(20)).await
            };
            let status = status.await;
            let _ = handle.kill().await;
            let status = status.map_err(|error| error.to_string())?;
            let found = discover(&status, config, &self.options.home, folder);
            if !found.native.is_empty() {
                tracing::info!(servers = ?found.native, "left to the CLI");
                lock(&self.left).extend(found.native.iter().take(100).cloned());
            }
            if found.servers.is_empty() {
                break;
            }
            servers.extend(found.servers);
        }
        Ok(servers)
    }

    /// If the CLI started a local server that the host should serve, learn again next time.
    pub fn check_servers_later(self: &Arc<Self>, handle: SessionHandle) {
        let host = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(15)).await;
            let status = handle.request("mcp_status", Value::Null, Duration::from_secs(20)).await;
            let (Ok(status), Some(host)) = (status, host.upgrade()) else { return };
            let servers = status.get("mcpServers").and_then(Value::as_array);
            let expected = |name: &str| {
                let chosen = lock(&host.saved).sharing.get(name) == Some(&Sharing::Native);
                chosen || lock(&host.left).contains(name)
            };
            let missed = servers.into_iter().flatten().any(|server| {
                let name = server.get("name").and_then(Value::as_str);
                !name.is_some_and(expected)
                    && server.get("transport").and_then(Value::as_str) == Some("stdio")
                    && server.get("scope").and_then(Value::as_str) != Some("project")
            });
            if missed {
                tracing::info!("the CLI started a local MCP server itself; will list them again");
                host.learned.lock().await.clear();
            }
        });
    }

    /// Keeps what windows see about the use of this PC up to date.
    async fn show_desktop(self: Arc<Self>) {
        loop {
            self.desktop.changed.notified().await;
            let used = self.desktop.status();
            let used = used.map(|(session, paused)| DesktopUse { session, paused });
            self.board.update(|state| state.desktop = used);
        }
    }

    // ----- memory -----

    async fn govern(self: Arc<Self>) {
        let mut timer = tokio::time::interval(Duration::from_secs(5));
        loop {
            timer.tick().await;
            let free = system_memory().map_or(u64::MAX, |memory| memory.free);
            let limit = match free >> 20 {
                0..1536 => Duration::ZERO,
                1536..2560 => Duration::from_secs(60),
                _ => IDLE_LIMIT,
            };
            let ids: Vec<String> = lock(&self.sessions).keys().cloned().collect();
            for id in ids {
                let _ = self.tell(&id, Command::Tidy(limit)).await;
            }
            self.pool.stop_idle(SERVER_IDLE_LIMIT).await;
            self.desktop.tidy();
            self.languages.tidy(limit);
            self.finder.forget_old();
            let terminals = self.terminals.clone();
            let _ = tokio::task::spawn_blocking(move || terminals.measure()).await;
            let servers = self.pool.status().await;
            let shared: u64 = servers.iter().map(|server| server.private_bytes).sum();
            self.board.update(|state| {
                let sessions: u32 = state.sessions.iter().map(|s| s.memory_mb).sum();
                let terminals: u32 = state.terminals.iter().map(|t| t.memory_mb).sum();
                let languages: u32 = state.languages.iter().map(|l| l.memory_mb).sum();
                let debug: u32 = state.debug.iter().map(|d| d.memory_mb).sum();
                let shared = (shared >> 20) as u32;
                state.memory_mb = sessions + terminals + languages + debug + shared;
                // Rounded, so that small changes do not cause constant updates.
                state.free_mb = (free >> 20) as u32 / 100 * 100;
                state.shared_servers = servers.iter().filter(|s| s.running).count() as u32;
            });
        }
    }

    /// Whether closing the host now would interrupt something.
    pub fn is_busy(&self) -> bool {
        let quiet = [Phase::Asleep, Phase::Idle, Phase::Crashed];
        self.board.read(|state| {
            state.sessions.iter().any(|s| !quiet.contains(&s.phase))
                || state.terminals.iter().any(|terminal| terminal.running)
                || state.debug.iter().any(|program| program.phase != DebugPhase::Ended)
                || state.prompts.iter().any(|prompt| prompt.schedule.is_some())
        })
    }

    /// Ends all sessions cleanly and saves.
    pub async fn shut_down(self: &Arc<Self>) {
        self.close_terminals(None).await;
        self.languages.forget(None);
        self.debuggers.forget(None);
        let ids: Vec<String> = lock(&self.sessions).keys().cloned().collect();
        let closing = ids.into_iter().map(|id| {
            let host = self.clone();
            tokio::spawn(async move { host.tell(&id, Command::Close).await })
        });
        for task in closing.collect::<Vec<_>>() {
            let _ = task.await;
        }
        self.write_state().await;
    }
}
