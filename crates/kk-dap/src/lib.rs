//! The debugger: talks to debug adapters, the programs that control the debugged one.

mod adapters;
mod configs;
mod session;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use kk_ipc::{
    Breakpoint, DebugAct, DebugAsk, DebugConfig, DebugKind, DebugOutput, DebugPhase, DebugSession,
    OutputKind, PauseOn,
};
use kk_lsp::{on_path, run};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::timeout;

use configs::Plan;
use session::{Launch, Order, Seen, Session, SharedSession};

const MAX_RUNNING: usize = 8;
const MAX_ENDED: usize = 4;
const MAX_OUTSIDE: usize = 2000;
pub const MAX_BREAKPOINTS: usize = 1000;

struct Entry {
    project: String,
    folder: PathBuf,
    config: String,
    file: Option<String>,
    orders: mpsc::Sender<Order>,
    shared: SharedSession,
}

#[derive(Default)]
struct Inner {
    sessions: HashMap<u32, Entry>,
    last: u32,
    breakpoints: Vec<Breakpoint>,
    pause_on: PauseOn,
    outside: HashSet<String>,
}

pub struct Debuggers {
    tools: PathBuf,
    inner: Mutex<Inner>,
    news: watch::Sender<()>,
}

fn slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

impl Debuggers {
    pub fn new(tools: PathBuf, breakpoints: Vec<Breakpoint>, pause_on: PauseOn) -> Arc<Self> {
        let inner = Inner { breakpoints, pause_on, ..Inner::default() };
        Arc::new(Self { tools, inner: Mutex::new(inner), news: watch::Sender::new(()) })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sessions, breakpoints or output changed.
    pub fn news(&self) -> watch::Receiver<()> {
        self.news.subscribe()
    }

    // ----- what can be started -----

    async fn plans(&self, folder: &Path, file: Option<&str>) -> Vec<Plan> {
        let (root, open) = (folder.to_owned(), file.map(str::to_owned));
        let read =
            move || (configs::plans(&root, open.as_deref()), root.join("Cargo.toml").is_file());
        let (mut plans, cargo) = tokio::task::spawn_blocking(read).await.unwrap_or_default();
        if cargo && let Some(cargo) = on_path("cargo") {
            let args = ["metadata", "--no-deps", "--offline", "--format-version", "1"];
            let limit = Duration::from_secs(20);
            let listed = run(&cargo, &args.map(str::to_owned), folder, limit).await;
            let metadata = listed.ok().and_then(|text| serde_json::from_str::<Value>(&text).ok());
            plans.extend(metadata.as_ref().map(configs::of_cargo).unwrap_or_default());
        }
        plans
    }

    pub async fn configs(&self, folder: &Path, file: Option<&str>) -> Vec<DebugConfig> {
        let mut shown: Vec<DebugConfig> =
            self.plans(folder, file).await.into_iter().map(|plan| plan.shown).collect();
        for kind in [DebugKind::Python, DebugKind::Node, DebugKind::Native] {
            if shown.iter().any(|config| config.kind == kind) {
                let missing = adapters::find(kind, folder, &self.tools).await.err();
                let same = shown.iter_mut().filter(|config| config.kind == kind);
                same.for_each(|config| config.missing = missing.clone());
            }
        }
        shown
    }

    /// Installs a debugger. Only when the user asked for it.
    pub async fn install(&self, kind: DebugKind, folder: &Path) -> Result<(), String> {
        adapters::install(kind, folder, &self.tools).await
    }

    /// Starts a configuration by its id. Returns the session's id.
    pub async fn start(
        self: &Arc<Self>,
        project: &str,
        folder: &Path,
        config: &str,
        file: Option<String>,
    ) -> Result<u32, String> {
        let plans = self.plans(folder, file.as_deref()).await;
        let plan = plans.into_iter().find(|plan| plan.shown.id == config);
        let mut plan = plan.ok_or("This configuration no longer exists.")?;
        configs::complete(&mut plan, folder, file.as_deref())?;
        let adapter = adapters::find(plan.shown.kind, folder, &self.tools).await;
        let adapter =
            adapter.map_err(|missing| format!("The debugger is not installed: {missing}."))?;
        let (orders, receiver) = mpsc::channel(64);
        let mut inner = self.lock();
        let running = |entry: &&Entry| session::lock(&entry.shared).view.phase != DebugPhase::Ended;
        if inner.sessions.values().filter(running).count() >= MAX_RUNNING {
            return Err(format!("At most {MAX_RUNNING} programs can be debugged at once."));
        }
        inner.last += 1;
        let id = inner.last;
        let mut seen = Seen::new(DebugSession {
            id,
            project: project.to_owned(),
            name: plan.shown.name,
            phase: DebugPhase::Starting,
            threads: Vec::new(),
            thread: None,
            reason: None,
            note: None,
            frames: Vec::new(),
            pauses: 0,
            memory_mb: 0,
        });
        for name in plan.ignored {
            let text = format!("'{name}' in launch.json is not supported and was left out.\n");
            seen.write(OutputKind::Note, &text);
        }
        let shared: SharedSession = Arc::new(Mutex::new(seen));
        let points = inner.breakpoints.iter().filter(|point| point.project == project);
        let launch = Launch {
            folder: folder.to_owned(),
            adapter,
            request: plan.request,
            body: plan.body,
            build: plan.build,
            breakpoints: points.cloned().collect(),
            pause_on: inner.pause_on,
        };
        let (news, names, root) = (self.news.clone(), Arc::downgrade(self), folder.to_owned());
        let session = Session {
            launch,
            orders: receiver,
            shared: shared.clone(),
            tell: Arc::new(move || {
                news.send_replace(());
            }),
            name: Box::new(move |path| name_of(&names, &root, path)),
        };
        tokio::spawn(session.run());
        // Old results of this project make room for the new one.
        inner.sessions.retain(|_, entry| entry.project != project || running(&&*entry));
        let entry = Entry {
            project: project.to_owned(),
            folder: folder.to_owned(),
            config: config.to_owned(),
            file,
            orders,
            shared,
        };
        inner.sessions.insert(id, entry);
        let mut ended: Vec<u32> =
            inner.sessions.iter().filter(|(_, entry)| !running(entry)).map(|(id, _)| *id).collect();
        ended.sort_unstable();
        for old in ended.iter().rev().skip(MAX_ENDED) {
            inner.sessions.remove(old);
        }
        drop(inner);
        self.news.send_replace(());
        Ok(id)
    }

    // ----- sessions -----

    pub async fn act(self: &Arc<Self>, id: u32, act: DebugAct) -> Result<(), String> {
        match act {
            DebugAct::Close => {
                self.lock().sessions.remove(&id);
                self.news.send_replace(());
                Ok(())
            }
            DebugAct::Restart => {
                let (project, folder, config, file) = {
                    let inner = self.lock();
                    let entry = inner.sessions.get(&id).ok_or("This program has ended.")?;
                    let Entry { project, folder, config, file, .. } = entry;
                    (project.clone(), folder.clone(), config.clone(), file.clone())
                };
                let _ = self.order(id, Order::Act(DebugAct::Stop));
                let mut news = self.news();
                let ended = async {
                    while self.phase(id).is_some_and(|phase| phase != DebugPhase::Ended) {
                        if news.changed().await.is_err() {
                            return;
                        }
                    }
                };
                // Two copies of a server would fight for the same port.
                let _ = timeout(Duration::from_secs(6), ended).await;
                self.start(&project, &folder, &config, file).await.map(drop)
            }
            act => self.order(id, Order::Act(act)),
        }
    }

    fn phase(&self, id: u32) -> Option<DebugPhase> {
        self.lock().sessions.get(&id).map(|entry| session::lock(&entry.shared).view.phase)
    }

    fn order(&self, id: u32, order: Order) -> Result<(), String> {
        let sent = self.lock().sessions.get(&id).map(|entry| entry.orders.try_send(order).is_ok());
        if sent == Some(true) { Ok(()) } else { Err("This program has ended.".into()) }
    }

    pub async fn ask(&self, id: u32, ask: DebugAsk) -> Result<Value, String> {
        let (reply, answer) = oneshot::channel();
        self.order(id, Order::Ask(ask, reply))?;
        let answer = timeout(Duration::from_secs(30), answer).await;
        let answer = answer.map_err(|_| "The debugger did not answer in time.")?;
        answer.map_err(|_| "This program has ended.")?
    }

    pub fn sessions(&self) -> Vec<DebugSession> {
        let inner = self.lock();
        let mut list: Vec<DebugSession> = inner
            .sessions
            .values()
            .map(|entry| session::lock(&entry.shared).view.clone())
            .collect();
        list.sort_by_key(|session| session.id);
        list
    }

    /// Ends the programs of a project, or all.
    pub fn forget(&self, project: Option<&str>) {
        let mut inner = self.lock();
        // Without orders, a session ends itself.
        inner.sessions.retain(|_, entry| project.is_some_and(|project| project != entry.project));
        if let Some(project) = project {
            inner.breakpoints.retain(|point| point.project != project);
        }
        drop(inner);
        self.news.send_replace(());
    }

    /// New output of all sessions. `seen` remembers what a window has.
    pub fn outputs(&self, seen: &mut HashMap<u32, u64>) -> Vec<(u32, Vec<DebugOutput>, bool)> {
        let inner = self.lock();
        seen.retain(|id, _| inner.sessions.contains_key(id));
        let mut all = Vec::new();
        for (id, entry) in &inner.sessions {
            let known = seen.get(id).copied();
            let (next, list, missed) =
                session::lock(&entry.shared).outputs_since(known.unwrap_or_default());
            seen.insert(*id, next);
            if !list.is_empty() {
                all.push((*id, list, missed || known.is_none()));
            }
        }
        all
    }

    // ----- breakpoints -----

    /// Replaces the breakpoints of a file.
    pub fn set_breakpoints(&self, project: &str, path: &str, mut list: Vec<Breakpoint>) {
        for point in &mut list {
            (point.project, point.path) = (project.to_owned(), path.to_owned());
            point.refused = false;
        }
        let mut inner = self.lock();
        inner.breakpoints.retain(|point| point.project != project || point.path != path);
        let room = MAX_BREAKPOINTS.saturating_sub(inner.breakpoints.len());
        list.truncate(room);
        inner.breakpoints.extend(list.iter().cloned());
        for entry in inner.sessions.values().filter(|entry| entry.project == project) {
            let order = Order::Breakpoints(path.to_owned(), list.clone());
            let _ = entry.orders.try_send(order);
        }
        drop(inner);
        self.news.send_replace(());
    }

    /// Breakpoints follow a file or folder to its new name.
    pub fn renamed(&self, project: &str, from: &str, to: &str) {
        let mut inner = self.lock();
        for point in inner.breakpoints.iter_mut().filter(|point| point.project == project) {
            let rest = point.path.strip_prefix(from).filter(|r| r.is_empty() || r.starts_with('/'));
            if let Some(rest) = rest {
                point.path = format!("{to}{rest}");
            }
        }
        drop(inner);
        self.news.send_replace(());
    }

    pub fn set_pause_on(&self, pause_on: PauseOn) {
        let mut inner = self.lock();
        inner.pause_on = pause_on;
        for entry in inner.sessions.values() {
            let _ = entry.orders.try_send(Order::PauseOn(pause_on));
        }
        drop(inner);
        self.news.send_replace(());
    }

    pub fn pause_on(&self) -> PauseOn {
        self.lock().pause_on
    }

    /// All breakpoints, and whether running programs can pause there.
    pub fn breakpoints(&self) -> Vec<Breakpoint> {
        let inner = self.lock();
        let mut verified: HashMap<&str, HashSet<(String, u32)>> = HashMap::new();
        for entry in inner.sessions.values() {
            let seen = session::lock(&entry.shared);
            if matches!(seen.view.phase, DebugPhase::Running | DebugPhase::Paused) {
                verified.entry(&entry.project).or_default().extend(seen.verified.iter().cloned());
            }
        }
        let mut list = inner.breakpoints.clone();
        for point in &mut list {
            let known = verified.get(point.project.as_str());
            let place = (point.path.clone(), point.line);
            point.refused = point.enabled && known.is_some_and(|known| !known.contains(&place));
        }
        list
    }

    /// Whether a program paused in this file outside of its project.
    pub fn is_named(&self, path: &str) -> bool {
        self.lock().outside.contains(&path.replace('\\', "/").to_lowercase())
    }
}

/// The path as the window knows it. Files outside of the project are remembered, so that the user
/// may look at them.
fn name_of(debuggers: &Weak<Debuggers>, folder: &Path, path: &Path) -> String {
    if let Some(inner) = kk_files::relative(folder, path) {
        return inner;
    }
    let name = slashes(path);
    if let Some(debuggers) = debuggers.upgrade() {
        let mut inner = debuggers.lock();
        if inner.outside.len() >= MAX_OUTSIDE {
            inner.outside.clear();
        }
        inner.outside.insert(name.to_lowercase());
    }
    name
}
