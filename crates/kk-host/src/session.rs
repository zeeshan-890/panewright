//! One actor per session. It alone decides when the session's process starts and stops.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kk_claude::facts::{self, Fate};
use kk_claude::{Event, Launch, PermissionMode, SessionHandle, SessionState, StateTracker, start};
use kk_ipc::{Answer, Approval, Image, Phase, Profile, Queued, Session, Task, Usage};
use kk_mcp::{Connection, desktop};
use kk_proto::{Decision, HostRequest, Incoming, StreamKind};
use kk_store::{SavedCut, SavedPane};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::conductor;
use crate::host::{Host, Prepared, now_ms};

const MAX_QUEUED: usize = 20;
/// Longest suggested message that is kept.
const MAX_SUGGESTION: usize = 300;
const STOP_GRACE: Duration = Duration::from_secs(3);

/// Tools that leave something running or scheduled which the CLI may not report as a background
/// task. A session that used one is not put to sleep automatically.
const LASTING_TOOLS: [&str; 4] = ["CronCreate", "ScheduleWakeup", "Monitor", "RemoteTrigger"];

pub enum Command {
    Send {
        text: String,
        images: Vec<Image>,
    },
    Interrupt,
    Decide {
        request: String,
        answer: Answer,
    },
    SetModel(String),
    SetProfile(Profile),
    Wake,
    Sleep,
    Pin(bool),
    Draft(String),
    Rename(String),
    /// Continue from an earlier point, or from nothing.
    Cut(Option<SavedCut>),
    SetEffort(Option<String>),
    SetThinking(bool),
    SetFast(bool),
    SetChrome(bool),
    SetDesktop(bool),
    /// Start the process again once it is idle, because its tools changed.
    Renew,
    /// The text of a waiting message.
    Waiting(String),
    /// Removes a message from the waiting list.
    Taken(String),
    /// Makes a waiting message be read at the next step, without stopping the one under way.
    MoveUp(String),
    /// The address of the session while Remote Control is on.
    Remote(Option<String>),
    /// Gives access to the running process, and starts it first if needed.
    Borrow(oneshot::Sender<Result<SessionHandle, String>>),
    /// Regular visit by the governor. Sleeps the session if it was idle for this long.
    Tidy(Duration),
    /// Emergency stop.
    Stop,
    /// Ends the actor and its process.
    Close,
}

pub struct Message {
    pub command: Command,
    pub reply: oneshot::Sender<Result<Value, String>>,
}

/// Results of work done outside the actor, so that it never waits while the CLI is talking.
enum Internal {
    Prepared(Result<Prepared, String>),
    Initialized(Result<Value, String>),
    Effort(Option<String>),
    StopDeadline,
    Failed(String),
}

struct Live {
    handle: SessionHandle,
    events: mpsc::Receiver<Event>,
    tracker: StateTracker,
    connections: HashMap<String, Arc<Connection>>,
    /// Whether the process was started with the tools for using this PC.
    desktop: bool,
    conductor: bool,
    ready: bool,
    /// Claude Code only accepts the Full profile if it was allowed at the start.
    allows_full: bool,
}

struct Waiting {
    view: Approval,
    suggestions: Vec<Value>,
}

/// A message of the user on its way to Claude.
struct Outgoing {
    id: String,
    text: String,
    images: u32,
    content: Value,
    early: bool,
}

pub struct Actor {
    host: Arc<Host>,
    id: String,
    project: String,
    title: String,
    conversation: Option<String>,
    model: Option<String>,
    pinned: bool,
    draft: String,
    effort: Option<String>,
    no_thinking: bool,
    /// What the user chose here. `None` follows Claude Code's setting.
    use_chrome: Option<bool>,
    desktop: bool,
    conductor: bool,
    led_by: Option<String>,
    cut: Option<SavedCut>,

    live: Option<Live>,
    preparing: bool,
    /// We asked the process to end, so its exit is not a crash.
    closing: bool,
    crashed: bool,
    lasting: bool,
    /// Start the process again as soon as it is idle, so that a new profile takes effect.
    renew: bool,
    /// Messages that wait for the process to start.
    outbox: VecDeque<Outgoing>,
    /// Messages the CLI has but Claude has not read. They appear in the conversation once read.
    waiting: Vec<Outgoing>,
    borrowers: Vec<oneshot::Sender<Result<SessionHandle, String>>>,
    tasks: Vec<Task>,
    /// What the CLI uses when the user chose nothing here.
    default_effort: Option<String>,
    fast: bool,
    remote: Option<String>,
    context_tokens: Option<u64>,
    context_window: Option<u64>,
    cache_until: Option<u64>,
    approvals: Vec<Waiting>,
    activity: Option<String>,
    summary: Option<String>,
    suggestion: Option<String>,
    error: Option<String>,
    turns: u32,
    memory_mb: u32,
    phase: Phase,
    since: u64,
    idle_since: Instant,
    logged: HashSet<String>,

    internal: mpsc::Sender<Internal>,
}

pub fn spawn(host: Arc<Host>, pane: SavedPane) -> mpsc::Sender<Message> {
    let (sender, commands) = mpsc::channel(64);
    let (internal, results) = mpsc::channel(16);
    let actor = Actor {
        host,
        id: pane.id,
        project: pane.project,
        title: pane.title,
        conversation: pane.conversation,
        model: pane.model,
        pinned: pane.pinned,
        draft: pane.draft,
        effort: pane.effort,
        no_thinking: pane.no_thinking,
        use_chrome: pane.use_chrome,
        desktop: pane.desktop,
        conductor: pane.conductor,
        led_by: pane.led_by,
        cut: pane.cut,
        live: None,
        preparing: false,
        closing: false,
        crashed: false,
        lasting: false,
        renew: false,
        outbox: VecDeque::new(),
        waiting: Vec::new(),
        borrowers: Vec::new(),
        tasks: Vec::new(),
        default_effort: None,
        fast: false,
        remote: None,
        context_tokens: None,
        context_window: None,
        cache_until: None,
        approvals: Vec::new(),
        activity: None,
        summary: None,
        suggestion: None,
        error: None,
        turns: 0,
        memory_mb: 0,
        phase: Phase::Asleep,
        since: now_ms(),
        idle_since: Instant::now(),
        logged: HashSet::new(),
        internal,
    };
    actor.publish_now();
    tokio::spawn(actor.run(commands, results));
    sender
}

impl Actor {
    async fn run(
        mut self,
        mut commands: mpsc::Receiver<Message>,
        mut results: mpsc::Receiver<Internal>,
    ) {
        loop {
            let event = async {
                match &mut self.live {
                    Some(live) => live.events.recv().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                message = commands.recv() => {
                    let Some(Message { command, reply }) = message else { break };
                    if matches!(command, Command::Close) {
                        self.close().await;
                        let _ = reply.send(Ok(Value::Null));
                        break;
                    }
                    let _ = reply.send(self.command(command).await);
                }
                Some(result) = results.recv() => self.internal(result).await,
                event = event => match event {
                    Some(Event::Message(message)) => self.message(message).await,
                    Some(Event::Damaged(reason)) => {
                        self.notice(&format!("A message could not be read: {reason}"), true);
                    }
                    Some(Event::Exited { code, stderr }) => self.exited(code, &stderr),
                    None => self.exited(None, ""),
                },
            }
            self.publish();
        }
        self.host.board.remove_session(&self.id);
    }

    async fn command(&mut self, command: Command) -> Result<Value, String> {
        let done = match command {
            Command::Taken(id) => {
                let position = self.waiting.iter().position(|message| message.id == id);
                position.map(|position| self.waiting.remove(position));
                Ok(())
            }
            Command::Waiting(id) => {
                let waiting = self.waiting.iter().find(|message| message.id == id);
                return Ok(waiting.map_or(Value::Null, |message| message.text.clone().into()));
            }
            Command::Send { text, images } => self.send(text, images).await,
            Command::Wake => {
                self.wake();
                Ok(())
            }
            Command::Interrupt => {
                self.host.desktop.release(&self.id);
                self.background(|handle| async move { handle.interrupt().await });
                Ok(())
            }
            Command::MoveUp(id) => self.move_up(&id).await,
            Command::Rename(title) => {
                self.title = title.trim().chars().take(200).collect();
                let title = self.title.clone();
                // Before the first turn the CLI has nothing to name.
                if self.conversation.is_some() && !title.is_empty() {
                    self.background(|handle| async move {
                        let fields = json!({ "title": title });
                        let limit = Duration::from_secs(15);
                        handle.request("rename_session", fields, limit).await.map(drop)
                    });
                }
                self.save();
                Ok(())
            }
            Command::Cut(cut) => {
                self.refuse_while_working()?;
                self.end_process();
                if cut.is_none() {
                    self.conversation = None;
                    self.title.clear();
                }
                self.cut = cut;
                self.summary = None;
                self.error = None;
                self.crashed = false;
                self.context_tokens = None;
                self.cache_until = None;
                self.save();
                Ok(())
            }
            Command::SetEffort(effort) => {
                self.effort = effort.clone();
                self.default_effort = effort.clone();
                self.background(|handle| async move {
                    handle.apply_settings(json!({ "effortLevel": effort })).await
                });
                self.learn_effort();
                self.save();
                Ok(())
            }
            Command::SetThinking(on) => {
                self.no_thinking = !on;
                self.background(move |handle| async move { handle.set_thinking(on).await });
                self.save();
                Ok(())
            }
            Command::SetFast(on) => {
                self.fast = on;
                self.background(move |handle| async move {
                    handle.apply_settings(json!({ "fastMode": on })).await
                });
                Ok(())
            }
            Command::SetChrome(on) => {
                // The connection is made when the process starts.
                self.renew |= self.live.is_some() && self.chrome() != on;
                self.use_chrome = Some(on);
                self.renew_if_idle();
                self.save();
                Ok(())
            }
            Command::SetDesktop(on) => {
                self.renew |= self.live.is_some() && self.desktop != on;
                self.desktop = on;
                if !on {
                    self.host.desktop.release(&self.id);
                }
                self.renew_if_idle();
                self.save();
                Ok(())
            }
            Command::Renew => {
                self.renew |= self.live.is_some();
                self.renew_if_idle();
                Ok(())
            }
            Command::Remote(address) => {
                self.remote = address;
                Ok(())
            }
            Command::Borrow(borrower) => {
                match &self.live {
                    Some(live) if live.ready && !self.closing => {
                        let _ = borrower.send(Ok(live.handle.clone()));
                    }
                    _ => {
                        self.borrowers.retain(|waiting| !waiting.is_closed());
                        self.borrowers.push(borrower);
                        self.wake();
                    }
                }
                Ok(())
            }
            Command::Decide { request, answer } => self.decide(&request, answer).await,
            Command::SetModel(model) => {
                self.model = Some(model.clone());
                self.background(|handle| async move {
                    let fields = json!({ "model": model });
                    handle.request("set_model", fields, Duration::from_secs(15)).await.map(drop)
                });
                self.learn_effort();
                self.save();
                Ok(())
            }
            Command::SetProfile(profile) => {
                let fits = self.live.as_ref().is_none_or(|live| live.allows_full);
                if profile == Profile::Full && !fits {
                    self.renew = true;
                    self.notice("Full access begins when the current work is finished.", false);
                    self.renew_if_idle();
                } else {
                    self.background(
                        move |handle| async move { handle.set_mode(mode(profile)).await },
                    );
                }
                Ok(())
            }
            Command::Sleep => {
                self.refuse_while_working()?;
                self.end_process();
                Ok(())
            }
            Command::Pin(pinned) => {
                self.pinned = pinned;
                self.save();
                Ok(())
            }
            Command::Draft(draft) => {
                self.draft = draft;
                self.save();
                Ok(())
            }
            Command::Tidy(limit) => {
                self.tidy(limit);
                Ok(())
            }
            Command::Stop => {
                self.outbox.clear();
                self.waiting.clear();
                self.host.desktop.release(&self.id);
                self.stop();
                Ok(())
            }
            Command::Close => Ok(()),
        };
        done.map(|()| Value::Null)
    }

    fn working(&self) -> bool {
        let state = self.live.as_ref().map(|live| live.tracker.state());
        matches!(state, Some(SessionState::Running | SessionState::NeedsYou))
    }

    fn refuse_while_working(&self) -> Result<(), String> {
        if self.working() {
            return Err("The session is working. Stop it first.".into());
        }
        Ok(())
    }

    async fn send(&mut self, text: String, images: Vec<Image>) -> Result<(), String> {
        if text.trim().is_empty() && images.is_empty() {
            return Err("The message is empty.".into());
        }
        if self.outbox.len() + self.waiting.len() >= MAX_QUEUED {
            return Err("Too many messages are waiting.".into());
        }
        let mut content: Vec<Value> = images
            .iter()
            .map(|image| {
                json!({"type": "image", "source":
                    {"type": "base64", "media_type": image.media_type, "data": image.data}})
            })
            .collect();
        if !text.trim().is_empty() {
            content.push(json!({"type": "text", "text": text}));
        }
        if self.title.is_empty() {
            self.title = text.trim().lines().next().unwrap_or_default().chars().take(60).collect();
        }
        self.draft.clear();
        self.suggestion = None;
        let count = images.len() as u32;
        let content = Value::Array(content);
        let id = uuid::Uuid::new_v4().to_string();
        let message = Outgoing { id, text, images: count, content, early: false };
        self.save();
        let ready = self.live.as_ref().is_some_and(|live| live.ready) && !self.closing;
        if ready && self.working() {
            // The CLI queues it for the end of the turn. It can be taken back until Claude
            // reads it, or moved up.
            let live = self.live.as_mut().ok_or("The session has ended.")?;
            let sent = live.handle.send_later(&message.id, message.content.clone()).await;
            sent.map_err(|error| error.to_string())?;
            self.waiting.push(message);
            return Ok(());
        }
        self.show(&message);
        self.outbox.push_back(message);
        if ready {
            self.flush().await;
        } else {
            self.wake();
        }
        Ok(())
    }

    fn show(&self, message: &Outgoing) {
        self.host.board.transcript(&self.id, |transcript| {
            transcript.user(&message.id, &message.text, message.images);
        });
    }

    /// The CLI has no way to move a message up without stopping the turn, so it is taken back
    /// and sent again without a priority, which Claude reads at its next step.
    async fn move_up(&mut self, id: &str) -> Result<(), String> {
        let Some(position) = self.waiting.iter().position(|message| message.id == id) else {
            return Ok(());
        };
        let live = self.live.as_ref().ok_or("The session has ended.")?;
        // False if Claude read it meanwhile, and then nothing is left to do.
        if !live.handle.take_back(id).await.map_err(|error| error.to_string())? {
            return Ok(());
        }
        // Events are read between commands, so the entry is still where it was.
        let Some(mut message) = (position < self.waiting.len()).then(|| self.waiting.remove(position))
        else {
            return Ok(());
        };
        // A new id: the old one was reported as cancelled and must not be reused.
        message.id = uuid::Uuid::new_v4().to_string();
        message.early = true;
        let sent = live.handle.send(&message.id, message.content.clone()).await;
        self.waiting.insert(position.min(self.waiting.len()), message);
        sent.map_err(|error| error.to_string())
    }

    /// A waiting message was read or dropped.
    fn settle(&mut self, id: &str, fate: Fate) {
        let Some(position) = self.waiting.iter().position(|message| message.id == id) else {
            return;
        };
        let message = self.waiting.remove(position);
        if fate == Fate::Read {
            self.show(&message);
        }
    }

    /// Sends the messages that waited for the process.
    async fn flush(&mut self) {
        let Some(live) = &mut self.live else { return };
        while let Some(message) = self.outbox.pop_front() {
            if live.handle.send(&message.id, message.content.clone()).await.is_err() {
                self.outbox.push_front(message);
                return;
            }
            live.tracker.message_sent();
        }
    }

    /// Starts the process unless it is running or already starting.
    fn wake(&mut self) {
        if self.live.is_some() || self.preparing {
            return;
        }
        self.preparing = true;
        self.crashed = false;
        self.error = None;
        let (host, project, id, internal) =
            (self.host.clone(), self.project.clone(), self.id.clone(), self.internal.clone());
        tokio::spawn(async move {
            let prepared = host.prepare(&project, &id).await;
            let _ = internal.send(Internal::Prepared(prepared)).await;
        });
    }

    fn launch(&mut self, prepared: Prepared) -> Result<(), String> {
        let mut claimed: Vec<String> = prepared.servers.keys().cloned().collect();
        // A server of the user with the same name goes first.
        let desktop = self.desktop && !prepared.servers.contains_key(desktop::NAME);
        if desktop {
            claimed.push(desktop::NAME.into());
        }
        if self.conductor {
            claimed.push(conductor::NAME.into());
        }
        let launch = Launch {
            program: prepared.program,
            folder: prepared.folder,
            mode: mode(prepared.profile),
            allow_full: prepared.profile == Profile::Full,
            resume: self.conversation.clone(),
            resume_at: self.cut.as_ref().map(|cut| cut.after.clone()),
            effort: self.effort.clone(),
            chrome: self.chrome(),
            claimed_mcp: claimed,
            suggestions: true,
            save_transcript: true,
        };
        let (handle, events) = start(&launch).map_err(|error| error.to_string())?;
        let connections = prepared
            .servers
            .iter()
            .map(|(name, spec)| {
                let (outbox, notices) = mpsc::channel(64);
                tokio::spawn(forward_notices(handle.clone(), name.clone(), notices));
                (name.clone(), Arc::new(self.host.pool.connect(spec, outbox)))
            })
            .collect();
        let (starting, internal) = (handle.clone(), self.internal.clone());
        tokio::spawn(async move {
            let answer = starting.initialize().await.map_err(|error| error.to_string());
            let _ = internal.send(Internal::Initialized(answer)).await;
        });
        self.closing = false;
        self.lasting = false;
        self.renew = false;
        self.live = Some(Live {
            handle,
            events,
            tracker: StateTracker::default(),
            connections,
            desktop,
            conductor: self.conductor,
            ready: false,
            allows_full: launch.allow_full,
        });
        Ok(())
    }

    async fn internal(&mut self, result: Internal) {
        match result {
            Internal::Prepared(prepared) => {
                self.preparing = false;
                if let Err(reason) = prepared.and_then(|prepared| self.launch(prepared)) {
                    self.fail(reason);
                }
            }
            Internal::Initialized(Ok(answer)) => {
                let Some(live) = &mut self.live else { return };
                live.ready = true;
                live.tracker.initialized(&answer);
                self.idle_since = Instant::now();
                self.host.board.set_details(&self.project, facts::details(&answer));
                let handle = live.handle.clone();
                for borrower in self.borrowers.drain(..) {
                    let _ = borrower.send(Ok(handle.clone()));
                }
                if let Some(model) = self.model.clone() {
                    self.background(|handle| async move {
                        let fields = json!({ "model": model });
                        handle.request("set_model", fields, Duration::from_secs(15)).await.map(drop)
                    });
                }
                if self.no_thinking {
                    self.background(|handle| async move { handle.set_thinking(false).await });
                }
                self.learn_effort();
                self.host.check_servers_later(handle);
                self.flush().await;
            }
            Internal::Initialized(Err(reason)) => {
                // If the process has already ended, its exit says more than this does.
                if self.live.is_some() && !self.closing {
                    self.end_process();
                    self.fail(reason);
                }
            }
            Internal::Effort(effort) => self.default_effort = effort,
            Internal::StopDeadline => {
                let state = self.live.as_ref().map(|live| live.tracker.state());
                if matches!(state, Some(SessionState::Running | SessionState::NeedsYou)) {
                    self.kill();
                }
            }
            Internal::Failed(reason) => self.notice(&reason, true),
        }
    }

    async fn message(&mut self, message: Incoming) {
        if let Some(live) = &mut self.live {
            live.tracker.observe(&message);
        }
        match message {
            Incoming::ControlRequest { id, request } => {
                self.host_request(id, request).await;
                return;
            }
            Incoming::ControlCancel { id } => {
                self.approvals.retain(|waiting| waiting.view.request != id);
                return;
            }
            _ => {}
        }
        if let Incoming::Stream(_, raw) | Incoming::Unknown(raw) = &message {
            if let Some((id, fate)) = facts::message_fate(raw) {
                self.settle(id, fate);
            }
            if let Some(state) = raw.get("fast_mode_state").and_then(Value::as_str) {
                self.fast = state == "on";
            }
        }
        if let Incoming::Stream(kind, raw) = &message {
            self.note_conversation(raw);
            match kind {
                StreamKind::Assistant => {
                    self.note_tools(raw);
                    if let Some(tokens) = facts::context_tokens(raw) {
                        self.context_tokens = Some(tokens);
                    }
                    if let Some(time) = facts::cache_time(raw) {
                        self.cache_until = Some(now_ms() + time.as_millis() as u64);
                    }
                }
                StreamKind::User => {
                    if let Some((path, before)) = facts::changed_file(raw) {
                        let before = before.map(str::to_owned);
                        self.host.file_changed(&self.project, path, before).await;
                    }
                }
                StreamKind::System(subtype) if subtype == "background_tasks_changed" => {
                    self.tasks = facts::tasks(raw);
                }
                // The new size is known after the next answer.
                StreamKind::System(subtype) if subtype == "compact_boundary" => {
                    self.context_tokens = None;
                }
                StreamKind::System(subtype) if subtype == "init" => {
                    let model = raw.get("model").and_then(Value::as_str);
                    self.model = model.map(str::to_owned).or(self.model.take());
                }
                StreamKind::System(subtype) if subtype == "session_title_changed" => {
                    if let Some(title) = raw.get("title").and_then(Value::as_str) {
                        self.title = title.to_owned();
                        self.save();
                    }
                }
                StreamKind::Result => {
                    self.host.desktop.release(&self.id);
                    let text = raw.get("result").and_then(Value::as_str).unwrap_or_default();
                    let last = text.trim().rsplit("\n\n").next().unwrap_or_default();
                    self.summary = Some(last.chars().take(240).collect());
                    self.turns += 1;
                    self.context_window = facts::context_window(raw).or(self.context_window);
                    self.activity = None;
                    self.idle_since = Instant::now();
                    self.logged.clear();
                }
                _ => {}
            }
        }
        // Model output is untrusted. It is only ever shown as plain text, and kept short.
        if let Incoming::Unknown(raw) = &message
            && raw.get("type").and_then(Value::as_str) == Some("prompt_suggestion")
        {
            let text = raw.get("suggestion").and_then(Value::as_str).unwrap_or_default();
            let text: String = text.trim().chars().take(MAX_SUGGESTION).collect();
            self.suggestion = (!text.is_empty()).then_some(text);
        }
        if let Incoming::Unknown(raw) = &message
            && let Some(windows) = raw.pointer("/rate_limit_info/unifiedWindows")
        {
            let percent = |name: &str| {
                windows.get(name)?.get("utilization")?.as_f64().map(|part| part * 100.0)
            };
            let usage = Usage { five_hour: percent("five_hour"), week: percent("seven_day") };
            self.host.board.update(|state| state.usage = Some(usage));
        }
        self.host.board.transcript(&self.id, |transcript| transcript.observe(&message));
        self.renew_if_idle();
    }

    /// Remembers the CLI's own id, which resuming needs.
    fn note_conversation(&mut self, raw: &Value) {
        let Some(id) = raw.get("session_id").and_then(Value::as_str) else { return };
        // Before the first turn nothing is saved, so there would be nothing to resume.
        let began = !matches!(raw.get("type").and_then(Value::as_str), Some("system"));
        if began && !self.closing && self.conversation.as_deref() != Some(id) {
            self.conversation = Some(id.to_owned());
            // The copy that a cut starts from now has its own file.
            self.cut = None;
            self.save();
        }
    }

    fn note_tools(&mut self, raw: &Value) {
        for block in raw.pointer("/message/content").and_then(Value::as_array).into_iter().flatten()
        {
            let text = |key: &str| block.get(key).and_then(Value::as_str);
            if text("type") != Some("tool_use") {
                continue;
            }
            let (Some(id), Some(name)) = (text("id"), text("name")) else { continue };
            let input = block.get("input").cloned().unwrap_or_default();
            self.activity = Some(describe(name, &input));
            self.lasting |= LASTING_TOOLS.contains(&name);
            if self.logged.insert(id.to_owned()) {
                self.host.log_action(&self.project, &self.id, name, &input, "called");
            }
        }
    }

    async fn host_request(&mut self, id: String, request: HostRequest) {
        let Some(live) = &mut self.live else { return };
        match request {
            HostRequest::CanUseTool(tool) => {
                // Looking at the sessions it started changes nothing, so it needs no question.
                if live.conductor && conductor::is_read_only(&tool.tool_name) {
                    let decision =
                        Decision::Allow { updated_input: tool.input, updated_permissions: Vec::new() };
                    let _ = live.handle.decide(&id, &decision).await;
                    return;
                }
                // Starting projects is allowed one plan at a time, never for good.
                let once = live.conductor && conductor::is_start(&tool.tool_name);
                let view = Approval {
                    request: id,
                    tool: tool.tool_name,
                    input: tool.input,
                    reason: tool.decision_reason,
                    can_always: !once && !tool.permission_suggestions.is_empty(),
                    since: now_ms(),
                };
                self.approvals.push(Waiting { view, suggestions: tool.permission_suggestions });
            }
            HostRequest::Mcp { server, message } => {
                let handle = live.handle.clone();
                let empty = || json!({"jsonrpc": "2.0", "id": 0, "result": {}});
                if live.desktop && server == desktop::NAME {
                    let (desktop, session) = (self.host.desktop.clone(), self.id.clone());
                    tokio::spawn(async move {
                        let answer = desktop.handle(&session, message).await;
                        let _ = handle.answer_mcp(&id, answer.unwrap_or_else(empty)).await;
                    });
                    return;
                }
                if live.conductor && server == conductor::NAME {
                    let (host, session) = (self.host.clone(), self.id.clone());
                    tokio::spawn(async move {
                        let answer = conductor::handle(&host, &session, message).await;
                        let _ = handle.answer_mcp(&id, answer.unwrap_or_else(empty)).await;
                    });
                    return;
                }
                match live.connections.get(&server).cloned() {
                    Some(connection) => drop(tokio::spawn(async move {
                        // The CLI expects an answer to notifications too.
                        let answer = connection.handle(message).await.unwrap_or_else(empty);
                        let _ = handle.answer_mcp(&id, answer).await;
                    })),
                    None => drop(handle.refuse(&id, "unknown MCP server").await),
                }
            }
            HostRequest::Other { subtype, .. } => {
                tracing::info!(subtype, "refused an unsupported request from the CLI");
                let _ = live.handle.refuse(&id, "not supported by this app").await;
            }
        }
    }

    async fn decide(&mut self, request: &str, answer: Answer) -> Result<(), String> {
        let position = self.approvals.iter().position(|waiting| waiting.view.request == request);
        let Some(position) = position else {
            return Err("This request was already answered or withdrawn.".into());
        };
        let live = self.live.as_mut().ok_or("The session has ended.")?;
        let Waiting { view, suggestions } = self.approvals.remove(position);
        let (decision, outcome) = match answer {
            Answer::Allow { always, input } => (
                Decision::Allow {
                    updated_input: input.unwrap_or_else(|| view.input.clone()),
                    updated_permissions: if always { suggestions } else { Vec::new() },
                },
                if always { "always allowed" } else { "allowed" },
            ),
            Answer::Deny { message } => {
                let message = if message.trim().is_empty() {
                    "The user does not want this. Ask what to do instead.".into()
                } else {
                    message
                };
                (Decision::Deny { message }, "denied")
            }
        };
        self.host.log_action(&self.project, &self.id, &view.tool, &view.input, outcome);
        let uses_pc = view.tool.strip_prefix("mcp__").and_then(|name| name.split_once("__"));
        if outcome != "denied" && uses_pc.is_some_and(|(server, _)| server == desktop::NAME) {
            // The user moved the mouse to allow it, and so lets it go on.
            self.host.desktop.resume(Some(&self.id));
        }
        live.handle.decide(request, &decision).await.map_err(|error| error.to_string())?;
        live.tracker.answered(request);
        Ok(())
    }

    /// Finds out which effort is in use. It depends on the model and the user's settings.
    fn learn_effort(&self) {
        let Some(live) = self.live.as_ref().filter(|live| live.ready) else { return };
        let (handle, internal) = (live.handle.clone(), self.internal.clone());
        tokio::spawn(async move {
            // After the request that changes it, which was sent just before.
            let limit = Duration::from_secs(30);
            if let Ok(settings) = handle.request("get_settings", Value::Null, limit).await {
                let _ = internal.send(Internal::Effort(facts::effort(&settings))).await;
            }
        });
    }

    /// Runs a request without blocking the actor. Failures appear in the conversation.
    fn background<F, R>(&self, work: F)
    where
        F: FnOnce(SessionHandle) -> R,
        R: Future<Output = Result<(), kk_claude::SessionError>> + Send + 'static,
    {
        let Some(live) = &self.live else { return };
        let (work, internal) = (work(live.handle.clone()), self.internal.clone());
        tokio::spawn(async move {
            if let Err(error) = work.await {
                let _ = internal.send(Internal::Failed(error.to_string())).await;
            }
        });
    }

    fn tidy(&mut self, limit: Duration) {
        let Some(live) = &self.live else { return };
        if live.tracker.state() == SessionState::Idle && !self.waiting.is_empty() {
            // The CLI did not say what became of these, but it has nothing left to do.
            for message in std::mem::take(&mut self.waiting) {
                self.show(&message);
            }
        }
        let Some(live) = &self.live else { return };
        self.memory_mb = live.handle.stats().map_or(0, |stats| (stats.private_bytes >> 20) as u32);
        let may_sleep = live.tracker.state() == SessionState::Idle
            && self.outbox.is_empty()
            && !self.pinned
            && !self.lasting
            && self.remote.is_none()
            && !self.closing;
        if may_sleep && self.idle_since.elapsed() >= limit {
            self.end_process();
        }
    }

    fn chrome(&self) -> bool {
        self.use_chrome.unwrap_or_else(|| self.host.chrome_default())
    }

    fn renew_if_idle(&mut self) {
        let state = self.live.as_ref().map(|live| live.tracker.state());
        if self.renew && state == Some(SessionState::Idle) {
            self.end_process();
        }
    }

    /// Asks the process to end. The actor keeps reading until it has.
    fn end_process(&mut self) {
        if let (Some(live), false) = (&self.live, self.closing) {
            self.closing = true;
            let handle = live.handle.clone();
            tokio::spawn(async move { handle.close().await });
        }
    }

    fn kill(&mut self) {
        if let Some(live) = &self.live {
            self.closing = true;
            let handle = live.handle.clone();
            tokio::spawn(async move { handle.kill().await });
        }
    }

    fn stop(&mut self) {
        let Some(live) = &self.live else { return };
        if !live.ready {
            return self.kill();
        }
        let (handle, internal) = (live.handle.clone(), self.internal.clone());
        tokio::spawn(async move {
            let deadline = tokio::time::Instant::now() + STOP_GRACE;
            let _ = tokio::time::timeout_at(deadline, handle.interrupt()).await;
            tokio::time::sleep_until(deadline).await;
            let _ = internal.send(Internal::StopDeadline).await;
        });
    }

    fn exited(&mut self, code: Option<i32>, stderr: &str) {
        let Some(live) = self.live.take() else { return };
        let was = live.tracker.state();
        self.host.desktop.release(&self.id);
        self.approvals.clear();
        self.memory_mb = 0;
        self.activity = None;
        self.tasks.clear();
        self.remote = None;
        self.fast = false;
        // Claude never read these, so they are sent again with the next start.
        for message in std::mem::take(&mut self.waiting) {
            self.show(&message);
            self.outbox.push_back(message);
        }
        let expected = std::mem::take(&mut self.closing);
        self.host.board.transcript(&self.id, |transcript| transcript.interrupted());
        // A process that ends while idle has lost nothing, so the session simply sleeps.
        if !expected && was != SessionState::Idle {
            let lines: Vec<&str> = stderr.trim().lines().rev().take(3).collect();
            let detail = lines.into_iter().rev().collect::<Vec<_>>().join("\n");
            let code = code.map_or("unknown".into(), |code| code.to_string());
            self.fail(format!("Claude Code stopped unexpectedly (code {code}). {detail}"));
        } else if !self.crashed && !(self.outbox.is_empty() && self.borrowers.is_empty()) {
            self.wake();
        }
    }

    fn fail(&mut self, reason: String) {
        self.crashed = true;
        for borrower in self.borrowers.drain(..) {
            let _ = borrower.send(Err(reason.clone()));
        }
        self.notice(&reason, true);
        self.error = Some(reason);
    }

    async fn close(&mut self) {
        self.host.desktop.release(&self.id);
        if let Some(live) = self.live.take() {
            let _ = live.handle.close().await;
        }
    }

    fn notice(&self, text: &str, error: bool) {
        self.host.board.transcript(&self.id, |transcript| transcript.notice(text, error));
    }

    fn save(&self) {
        let pane = SavedPane {
            id: self.id.clone(),
            project: self.project.clone(),
            title: self.title.clone(),
            conversation: self.conversation.clone(),
            model: self.model.clone(),
            pinned: self.pinned,
            draft: self.draft.clone(),
            effort: self.effort.clone(),
            no_thinking: self.no_thinking,
            use_chrome: self.use_chrome,
            desktop: self.desktop,
            conductor: self.conductor,
            led_by: self.led_by.clone(),
            cut: self.cut.clone(),
        };
        self.host.save_pane(pane);
    }

    fn context_percent(&self) -> Option<u32> {
        let (used, size) = (self.context_tokens?, self.context_window.filter(|size| *size > 0)?);
        Some((used * 100 / size).min(100) as u32)
    }

    fn current_phase(&self) -> Phase {
        match &self.live {
            _ if self.preparing => Phase::Starting,
            None if self.crashed => Phase::Crashed,
            None => Phase::Asleep,
            Some(_) if self.closing => Phase::Asleep,
            Some(live) => match live.tracker.state() {
                SessionState::Starting => Phase::Starting,
                SessionState::Idle => Phase::Idle,
                SessionState::Running => Phase::Running,
                SessionState::NeedsYou => Phase::NeedsYou,
                SessionState::Background => Phase::Background,
                SessionState::Ended => Phase::Asleep,
            },
        }
    }

    fn publish(&mut self) {
        let phase = self.current_phase();
        if phase != self.phase {
            self.phase = phase;
            self.since = now_ms();
        }
        self.publish_now();
    }

    fn publish_now(&self) {
        self.host.board.put_session(Session {
            id: self.id.clone(),
            project: self.project.clone(),
            title: self.title.clone(),
            phase: self.phase,
            activity: self.activity.clone(),
            since: self.since,
            model: self.model.clone(),
            approvals: self.approvals.iter().map(|waiting| waiting.view.clone()).collect(),
            effort: self.default_effort.clone().or(self.effort.clone()),
            thinking: !self.no_thinking,
            fast: self.fast,
            chrome: self.chrome(),
            desktop: self.desktop,
            remote: self.remote.clone(),
            waiting: self
                .waiting
                .iter()
                .map(|message| Queued {
                    id: message.id.clone(),
                    text: message.text.chars().take(500).collect(),
                    images: message.images,
                    early: message.early,
                })
                .collect(),
            tasks: self.tasks.clone(),
            context: self.context_percent(),
            cache_until: self.cache_until,
            memory_mb: self.memory_mb,
            pinned: self.pinned,
            draft: self.draft.clone(),
            summary: self.summary.clone(),
            suggestion: self.suggestion.clone(),
            error: self.error.clone(),
            turns: self.turns,
        });
    }
}

async fn forward_notices(
    handle: SessionHandle,
    server: String,
    mut notices: mpsc::Receiver<Value>,
) {
    while let Some(message) = notices.recv().await {
        let fields = json!({"server_name": server, "message": message});
        if let Err(error) = handle.request("mcp_message", fields, Duration::from_secs(10)).await {
            tracing::debug!(%error, server, "a notice from an MCP server was not delivered");
        }
    }
}

fn mode(profile: Profile) -> PermissionMode {
    match profile {
        Profile::Ask => PermissionMode::Ask,
        Profile::Edits => PermissionMode::Edits,
        Profile::Plan => PermissionMode::Plan,
        Profile::Auto => PermissionMode::Auto,
        Profile::Full => PermissionMode::Full,
    }
}

/// A short line such as `Bash: npm test`.
pub fn describe(tool: &str, input: &Value) -> String {
    let keys = ["description", "file_path", "command", "pattern", "query", "url", "prompt"];
    let target = keys.iter().find_map(|key| input.get(*key)?.as_str()).unwrap_or_default();
    let target = target.lines().next().unwrap_or_default();
    // For paths, the end is the interesting part.
    let target = if input.get("file_path").is_some() {
        target.rsplit(['/', '\\']).next().unwrap_or(target)
    } else {
        target
    };
    let name = tool.rsplit("__").next().unwrap_or(tool);
    if target.is_empty() {
        return name.to_owned();
    }
    format!("{name}: {}", target.chars().take(80).collect::<String>())
}
