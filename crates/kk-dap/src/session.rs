//! One debugged program: a task that owns the debug adapter and talks to it. Some adapters open
//! further connections for parts of the program; each is a `Link`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use kk_ipc::{
    Breakpoint, DebugAct, DebugAsk, DebugFrame, DebugOutput, DebugPhase, DebugSession, DebugThread,
    DebugValue, OutputKind, PauseOn,
};
use kk_lsp::on_path;
use kk_lsp::wire::{read_message, write_message};
use kk_platform::{ContainedChild, spawn_contained};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;
use tokio::time::{Instant, interval, sleep, timeout};

use crate::adapters::Adapter;
use crate::configs::Build;

const MAX_LINKS: usize = 32;
const MAX_PENDING: usize = 256;
const MAX_FRAMES: usize = 100;
const MAX_THREADS: usize = 200;
const MAX_VALUES: usize = 500;
const MAX_OUTPUTS: usize = 3000;
const MAX_OUTPUT_BYTES: usize = 1 << 20;
const MAX_VALUE: usize = 10_000;
const ANSWER_LIMIT: Duration = Duration::from_secs(15);
/// A large program can take long to load.
const LAUNCH_LIMIT: Duration = Duration::from_secs(120);
const BUILD_LIMIT: Duration = Duration::from_secs(60 * 60);
const END_LIMIT: Duration = Duration::from_secs(3);

pub type Reply = oneshot::Sender<Result<Value, String>>;

pub enum Order {
    Act(DebugAct),
    Ask(DebugAsk, Reply),
    /// All breakpoints of a file are these now.
    Breakpoints(String, Vec<Breakpoint>),
    PauseOn(PauseOn),
}

pub struct Launch {
    pub folder: PathBuf,
    pub adapter: Adapter,
    pub request: String,
    pub body: Map<String, Value>,
    pub build: Option<Build>,
    pub breakpoints: Vec<Breakpoint>,
    pub pause_on: PauseOn,
}

/// What others see of a session. Locked only for moments.
pub struct Seen {
    pub view: DebugSession,
    /// Where the program can really pause.
    pub verified: HashSet<(String, u32)>,
    outputs: VecDeque<DebugOutput>,
    /// How many outputs were forgotten.
    gone: u64,
    bytes: usize,
}

impl Seen {
    pub fn new(view: DebugSession) -> Self {
        Self { view, verified: HashSet::new(), outputs: VecDeque::new(), gone: 0, bytes: 0 }
    }

    pub fn write(&mut self, kind: OutputKind, text: &str) {
        let text = plain(text);
        if text.is_empty() {
            return;
        }
        self.bytes += text.len();
        self.outputs.push_back(DebugOutput { kind, text });
        while self.outputs.len() > MAX_OUTPUTS || self.bytes > MAX_OUTPUT_BYTES {
            let Some(old) = self.outputs.pop_front() else { break };
            self.bytes -= old.text.len();
            self.gone += 1;
        }
    }

    /// Outputs after `seen`, what to pass next time, and whether some were missed.
    pub fn outputs_since(&self, seen: u64) -> (u64, Vec<DebugOutput>, bool) {
        let skip = seen.saturating_sub(self.gone) as usize;
        let list = self.outputs.iter().skip(skip).cloned().collect();
        (self.gone + self.outputs.len() as u64, list, seen < self.gone)
    }
}

/// Removes control sequences, such as colours. Limits the length.
fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().take(MAX_OUTPUT_BYTES / 16).peekable();
    while let Some(char) = chars.next() {
        if char == '\u{1b}' {
            if chars.next_if_eq(&'[').is_some() {
                while chars.next_if(|next| !('\u{40}'..='\u{7e}').contains(next)).is_some() {}
            }
            chars.next();
        } else if char == '\n' || char == '\t' || !char.is_control() {
            out.push(char);
        }
    }
    out
}

pub type SharedSession = Arc<Mutex<Seen>>;

pub fn lock(shared: &Mutex<Seen>) -> MutexGuard<'_, Seen> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a request was about, for its answer.
enum Waiting {
    Start(String, Map<String, Value>),
    Launch,
    Threads,
    Stack(i64),
    Breakpoints(String, Vec<u32>),
    Scopes(Reply),
    Inside(Reply),
    Evaluate { reply: Reply, name: String, show: bool },
    Set(Reply, String),
    Last,
    Panics,
    Nothing,
}

struct Link {
    writer: mpsc::Sender<Value>,
    pending: HashMap<u64, (Instant, Waiting)>,
    next: u64,
    capabilities: Value,
    /// It accepts breakpoints.
    ready: bool,
    open: bool,
    /// The adapter's ids of the places where a Rust program panics.
    panics: Vec<i64>,
}

impl Link {
    /// What to say if the adapter went away while it still owed an answer.
    fn unanswered(&self) -> Option<String> {
        let mut asked = self.pending.values().filter_map(|(_, what)| match what {
            Waiting::Evaluate { name, .. } => Some(name),
            _ => None,
        });
        // LLDB cannot survive some expressions, such as those of another language.
        if let Some(name) = asked.next() {
            return Some(format!("The debugger crashed while it worked out: {name}"));
        }
        (!self.pending.is_empty()).then(|| "The debugger crashed.".into())
    }

    fn send(&self, message: Value) {
        // A full queue means that the adapter hangs, which the answer's deadline reveals.
        let _ = self.writer.try_send(message);
    }

    fn request(&mut self, command: &str, arguments: Value, what: Waiting) {
        if self.pending.len() >= MAX_PENDING {
            return;
        }
        self.next += 1;
        let limit = if matches!(what, Waiting::Launch) { LAUNCH_LIMIT } else { ANSWER_LIMIT };
        self.pending.insert(self.next, (Instant::now() + limit, what));
        self.send(json!({"seq": self.next, "type": "request", "command": command,
            "arguments": arguments}));
    }

    fn can(&self, what: &str) -> bool {
        self.capabilities.get(what) == Some(&Value::Bool(true))
    }
}

/// Where every panic goes through, in the standard library of newer and older Rust versions.
const PANIC_FUNCTIONS: [&str; 2] = ["panic_with_hook", "rust_panic_with_hook"];

type Heard = (usize, Option<Value>);

/// A further connection for a part of the program, with what to start over it.
struct Part {
    stream: Option<TcpStream>,
    request: String,
    body: Map<String, Value>,
}

pub struct Session {
    pub launch: Launch,
    pub orders: mpsc::Receiver<Order>,
    pub shared: SharedSession,
    pub tell: Arc<dyn Fn() + Send + Sync>,
    /// Makes full paths into what the window knows. Remembers files outside of the project.
    pub name: Box<dyn Fn(&Path) -> String + Send + Sync>,
}

/// What happens in the task besides what others see.
struct Work {
    links: Vec<Link>,
    heard: mpsc::Sender<Heard>,
    parts: mpsc::Sender<Part>,
    port: Option<u16>,
    /// The adapters' ids of breakpoints, for later news about them.
    placed: HashMap<(usize, i64), (String, u32)>,
    paused: HashSet<(usize, i64)>,
    shown: Option<(usize, i64)>,
    ending: bool,
}

fn text<'a>(value: &'a Value, path: &str) -> &'a str {
    value.pointer(path).and_then(Value::as_str).unwrap_or_default()
}

fn number(value: &Value, path: &str) -> Option<i64> {
    value.pointer(path).and_then(Value::as_i64)
}

/// The link and number in an id that the window got.
fn parts(id: &str) -> Result<(usize, i64), String> {
    let parts = id.split_once(':').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)));
    parts.ok_or_else(|| "This value no longer exists.".into())
}

fn value_of(link: usize, value: &Value, result: &str) -> DebugValue {
    let inside = number(value, "/variablesReference").filter(|reference| *reference > 0);
    DebugValue {
        name: text(value, "/name").chars().take(500).collect(),
        value: text(value, result).chars().take(MAX_VALUE).collect(),
        kind: text(value, "/type").chars().take(500).collect(),
        inside: inside.map(|reference| format!("{link}:{reference}")),
        slow: value.get("expensive") == Some(&json!(true))
            || value.pointer("/presentationHint/lazy") == Some(&json!(true)),
    }
}

/// Some adapters give the kind of an error and its message apart, others say it all in one.
fn error_note(short: &str, long: &str) -> Option<String> {
    let note = match (short, long) {
        ("", text) | (text, "") => text.to_owned(),
        (short, long) if short.contains(long) || long.starts_with("Paused") => short.to_owned(),
        (short, long) if long.contains(short) => long.to_owned(),
        (short, long) => format!("{short}: {long}"),
    };
    Some(note.chars().take(MAX_VALUE).collect()).filter(|note: &String| !note.is_empty())
}

impl Session {
    pub async fn run(mut self) {
        let result = self.work().await;
        {
            let mut seen = lock(&self.shared);
            if let Err(error) = result {
                seen.write(OutputKind::Error, &format!("{error}\n"));
                seen.view.note = Some(error);
            }
            seen.view.phase = DebugPhase::Ended;
            seen.view.threads.clear();
            seen.view.frames.clear();
            (seen.view.thread, seen.view.reason) = (None, None);
            seen.view.memory_mb = 0;
            seen.verified.clear();
        }
        (self.tell)();
    }

    fn edit(&self, edit: impl FnOnce(&mut Seen)) {
        edit(&mut lock(&self.shared));
        (self.tell)();
    }

    async fn work(&mut self) -> Result<(), String> {
        if let Some(build) = self.launch.build.take() {
            let Some(program) = self.build(&build).await? else { return Ok(()) };
            self.launch.body.insert("program".into(), json!(program));
        }
        self.edit(|seen| seen.view.phase = DebugPhase::Starting);
        let (heard, mut hears) = mpsc::channel(256);
        let (parts, mut new_parts) = mpsc::channel(MAX_LINKS);
        let mut work = Work {
            links: Vec::new(),
            heard,
            parts,
            port: None,
            placed: HashMap::new(),
            paused: HashSet::new(),
            shown: None,
            ending: false,
        };
        let mut readers = JoinSet::new();
        let started = self.start(&mut work, &mut readers).await?;
        let result = self.talk(&mut work, &mut hears, &mut new_parts, &started).await;
        // What the program wrote last can still be on its way. It ends when the program does.
        drop(started);
        let rest = async { while readers.join_next().await.is_some() {} };
        let _ = timeout(Duration::from_secs(1), rest).await;
        result
    }

    /// Shows what comes out of a pipe as the program's output.
    fn show_output(
        &self,
        readers: &mut JoinSet<()>,
        kind: OutputKind,
        pipe: Option<impl AsyncRead + Unpin + Send + 'static>,
    ) {
        let Some(pipe) = pipe else { return };
        let (shared, tell) = (self.shared.clone(), self.tell.clone());
        readers.spawn(async move {
            let mut lines = BufReader::new(pipe);
            let mut piece = Vec::new();
            // A line can be endless, so it is taken in pieces.
            while let Ok(1..) = (&mut lines).take(8192).read_until(b'\n', &mut piece).await {
                lock(&shared).write(kind, &String::from_utf8_lossy(&piece));
                tell();
                piece.clear();
            }
        });
    }

    async fn talk(
        &mut self,
        work: &mut Work,
        hears: &mut mpsc::Receiver<Heard>,
        new_parts: &mut mpsc::Receiver<Part>,
        started: &ContainedChild,
    ) -> Result<(), String> {
        let mut tick = interval(Duration::from_secs(1));
        let mut end_at: Option<Instant> = None;
        loop {
            tokio::select! {
                order = self.orders.recv() => match order {
                    None => work.ending = true,
                    Some(order) => self.obey(work, order),
                },
                Some((link, message)) = hears.recv() => match message {
                    Some(message) => self.hear(work, link, message)?,
                    None => {
                        if let Some(link) = work.links.get_mut(link) {
                            link.open = false;
                        }
                        if link == 0 && !work.ending {
                            let running = lock(&self.shared).view.phase != DebugPhase::Starting;
                            return match work.links.first().and_then(Link::unanswered) {
                                Some(error) => Err(error),
                                None if running => Ok(()),
                                None => Err("The debugger ended.".into()),
                            };
                        }
                        if work.links.iter().all(|link| !link.open) {
                            return Ok(());
                        }
                    }
                },
                Some(part) = new_parts.recv() => self.add(work, part),
                _ = tick.tick() => {
                    self.expire(work)?;
                    let memory = started.job.stats().map_or(0, |stats| stats.private_bytes >> 20);
                    let before = lock(&self.shared).view.memory_mb;
                    if (memory as u32).abs_diff(before) >= 8 {
                        self.edit(|seen| seen.view.memory_mb = memory as u32);
                    }
                }
            }
            if work.ending && end_at.is_none() {
                end_at = Some(Instant::now() + END_LIMIT);
                let terminate = self.launch.request != "attach";
                for link in &mut work.links {
                    let how = json!({"restart": false, "terminateDebuggee": terminate});
                    link.request("disconnect", how, Waiting::Last);
                }
            }
            let closed = work.ending && work.links.iter().all(|link| !link.open);
            // After this, dropping `started` ends the adapter and the program.
            if closed || end_at.is_some_and(|end| end < Instant::now()) {
                return Ok(());
            }
        }
    }

    /// Builds a program with Cargo. Returns where it is, or `None` if the user stopped it.
    async fn build(&mut self, build: &Build) -> Result<Option<String>, String> {
        self.edit(|seen| seen.view.phase = DebugPhase::Building);
        let cargo = on_path("cargo").ok_or("Cargo is not installed.")?;
        let mut command = Command::new(cargo);
        command.args(&build.args).arg("--message-format=json-render-diagnostics");
        command.current_dir(&self.launch.folder).stdin(Stdio::null());
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut started = spawn_contained(&mut command).map_err(|error| error.to_string())?;
        let pipes = (started.child.stdout.take(), started.child.stderr.take());
        let (Some(stdout), Some(stderr)) = pipes else { return Err("no output".into()) };
        let shared = self.shared.clone();
        let read_program = async {
            let mut program = None;
            let mut lines = BufReader::new(stdout.take(64 << 20)).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
                if let Some(path) = message.get("executable").and_then(Value::as_str) {
                    program = Some(path.to_owned());
                }
            }
            program
        };
        let show = async {
            let mut lines = BufReader::new(stderr.take(16 << 20)).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                lock(&shared).write(OutputKind::Note, &format!("{line}\n"));
                (self.tell)();
            }
        };
        let all = async {
            let (program, ()) = tokio::join!(read_program, show);
            (program, started.child.wait().await)
        };
        let stopped = async {
            loop {
                match self.orders.recv().await {
                    None | Some(Order::Act(DebugAct::Stop)) => return,
                    Some(Order::Breakpoints(path, list)) => {
                        self.launch.breakpoints.retain(|point| point.path != path);
                        self.launch.breakpoints.extend(list);
                    }
                    Some(Order::PauseOn(pause_on)) => self.launch.pause_on = pause_on,
                    Some(_) => {}
                }
            }
        };
        tokio::select! {
            built = timeout(BUILD_LIMIT, all) => {
                let (program, status) = built.map_err(|_| "The build took too long.")?;
                if !status.is_ok_and(|status| status.success()) {
                    return Err("The build failed.".into());
                }
                program.map(Some).ok_or_else(|| "The build made no program.".into())
            }
            () = stopped => Ok(None),
        }
    }

    // ----- connections -----

    async fn start(
        &self,
        work: &mut Work,
        readers: &mut JoinSet<()>,
    ) -> Result<ContainedChild, String> {
        let adapter = &self.launch.adapter;
        let mut command = Command::new(&adapter.program);
        command.args(&adapter.args).current_dir(&self.launch.folder);
        command.envs(adapter.variables.iter().map(|(name, value)| (name, value)));
        // A program that LLDB starts writes into the output of LLDB itself.
        let native = adapter.program.ends_with("codelldb.exe");
        if adapter.port {
            // Free at this moment. If another program takes it, starting again helps.
            let free = async { TcpListener::bind(("127.0.0.1", 0)).await?.local_addr() };
            let port = free.await.map_err(|error| error.to_string())?.port();
            work.port = Some(port);
            if native {
                command.args(["--port", &port.to_string(), "--multi-session"]);
            } else {
                command.args([port.to_string(), "127.0.0.1".to_owned()]);
            }
            command.stdin(Stdio::null());
            command.stdout(if native { Stdio::piped() } else { Stdio::null() });
        } else {
            command.stdin(Stdio::piped()).stdout(Stdio::piped());
        }
        command.stderr(if native { Stdio::piped() } else { Stdio::null() });
        let failed = |error: std::io::Error| format!("The debugger could not start: {error}");
        let mut started = spawn_contained(&mut command).map_err(failed)?;
        let body = self.launch.body.clone();
        let request = self.launch.request.clone();
        if native {
            self.show_output(readers, OutputKind::Output, started.child.stdout.take());
            self.show_output(readers, OutputKind::Error, started.child.stderr.take());
        }
        if adapter.port {
            self.connect(work, request, body).await?;
        } else {
            let pipes = (started.child.stdout.take(), started.child.stdin.take());
            let (Some(from), Some(to)) = pipes else { return Err("no output".into()) };
            self.join(work, from, to, request, body);
        }
        Ok(started)
    }

    async fn connect(
        &self,
        work: &mut Work,
        request: String,
        body: Map<String, Value>,
    ) -> Result<(), String> {
        let port = work.port.ok_or("The debugger has no port.")?;
        if work.links.len() >= MAX_LINKS {
            return Err("The program has too many parts to debug.".into());
        }
        let wait = async {
            loop {
                match TcpStream::connect(("127.0.0.1", port)).await {
                    Ok(stream) => return stream,
                    Err(_) => sleep(Duration::from_millis(50)).await,
                }
            }
        };
        let stream = timeout(Duration::from_secs(20), wait).await;
        let stream = stream.map_err(|_| "The debugger does not answer.")?;
        let _ = stream.set_nodelay(true);
        let (from, to) = stream.into_split();
        self.join(work, from, to, request, body);
        Ok(())
    }

    /// Starts talking over a connection.
    fn join(
        &self,
        work: &mut Work,
        from: impl AsyncRead + Unpin + Send + 'static,
        mut to: impl AsyncWrite + Unpin + Send + 'static,
        request: String,
        body: Map<String, Value>,
    ) {
        let index = work.links.len();
        let (writer, mut lines) = mpsc::channel::<Value>(256);
        tokio::spawn(async move {
            while let Some(message) = lines.recv().await {
                if write_message(&mut to, &message).await.is_err() {
                    return;
                }
            }
        });
        let heard = work.heard.clone();
        tokio::spawn(async move {
            let mut from = BufReader::new(from);
            while let Ok(Some(message)) = read_message(&mut from).await {
                if heard.send((index, Some(message))).await.is_err() {
                    return;
                }
            }
            let _ = heard.send((index, None)).await;
        });
        let mut link = Link {
            writer,
            pending: HashMap::new(),
            next: 0,
            capabilities: Value::Null,
            ready: false,
            open: true,
            panics: Vec::new(),
        };
        let about = json!({"clientID": "karkhana", "clientName": "Karkhana",
            "adapterID": body.get("type").cloned().unwrap_or_default(), "pathFormat": "path",
            "linesStartAt1": true, "columnsStartAt1": true, "supportsVariableType": true,
            "supportsStartDebuggingRequest": true});
        link.request("initialize", about, Waiting::Start(request, body));
        work.links.push(link);
    }

    // ----- messages of the adapter -----

    fn hear(&self, work: &mut Work, at: usize, mut message: Value) -> Result<(), String> {
        let body = message.get_mut("body").map(Value::take).unwrap_or_default();
        match text(&message, "/type") {
            "response" => {
                let id = message.get("request_seq").and_then(Value::as_u64).unwrap_or_default();
                let Some(link) = work.links.get_mut(at) else { return Ok(()) };
                let Some((_, what)) = link.pending.remove(&id) else { return Ok(()) };
                let fine = message.get("success") == Some(&json!(true));
                let error = || {
                    let long = text(&body, "/error/format");
                    let short = text(&message, "/message");
                    let shown = if long.is_empty() || long.contains('{') { short } else { long };
                    let shown = if shown.is_empty() { "It did not work." } else { shown };
                    shown.chars().take(2000).collect::<String>()
                };
                let result = if fine { Ok(body.clone()) } else { Err(error()) };
                self.answered(work, at, what, result)
            }
            "event" => {
                self.happened(work, at, text(&message, "/event"), &body);
                Ok(())
            }
            "request" => {
                self.asked(work, at, &mut message);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// The adapter wants something.
    fn asked(&self, work: &mut Work, at: usize, message: &mut Value) {
        let command = text(message, "/command").to_owned();
        let wanted = command == "startDebugging" && work.port.is_some();
        let reply = json!({"seq": 0, "type": "response", "request_seq": message.get("seq"),
            "command": command, "success": wanted});
        if let Some(link) = work.links.get(at) {
            link.send(reply);
        }
        let arguments = message.get_mut("arguments").map(Value::take).unwrap_or_default();
        let request = text(&arguments, "/request").to_owned();
        let body = arguments.get("configuration").and_then(Value::as_object).cloned();
        let (true, Some(body), Some(port)) = (wanted, body, work.port) else { return };
        let parts = work.parts.clone();
        tokio::spawn(async move {
            let connect = TcpStream::connect(("127.0.0.1", port));
            let stream = timeout(Duration::from_secs(5), connect).await.ok().and_then(Result::ok);
            let _ = parts.send(Part { stream, request, body }).await;
        });
    }

    fn add(&self, work: &mut Work, part: Part) {
        match part.stream {
            Some(stream) if work.links.len() < MAX_LINKS && !work.ending => {
                let _ = stream.set_nodelay(true);
                let (from, to) = stream.into_split();
                self.join(work, from, to, part.request, part.body);
            }
            _ => self.edit(|seen| {
                seen.write(OutputKind::Error, "A part of the program is not debugged.\n");
            }),
        }
    }

    fn answered(
        &self,
        work: &mut Work,
        at: usize,
        what: Waiting,
        result: Result<Value, String>,
    ) -> Result<(), String> {
        let list = |value: &Value, key: &str| {
            value.get(key).and_then(Value::as_array).cloned().unwrap_or_default()
        };
        match what {
            Waiting::Start(request, body) => {
                let capabilities = result?;
                if let Some(link) = work.links.get_mut(at) {
                    link.capabilities = capabilities;
                    link.request(&request, Value::Object(body), Waiting::Launch);
                }
            }
            Waiting::Launch => {
                result?;
                self.edit(|seen| {
                    if seen.view.phase == DebugPhase::Starting {
                        seen.view.phase = DebugPhase::Running;
                    }
                });
            }
            Waiting::Threads => {
                let Ok(body) = result else { return Ok(()) };
                let threads: Vec<DebugThread> = list(&body, "threads")
                    .iter()
                    .take(MAX_THREADS)
                    .filter_map(|thread| {
                        let id = number(thread, "/id")?;
                        let name = text(thread, "/name").chars().take(200).collect();
                        let paused = work.paused.contains(&(at, id));
                        Some(DebugThread { id: format!("{at}:{id}"), name, paused })
                    })
                    .collect();
                let own = format!("{at}:");
                self.edit(|seen| {
                    seen.view.threads.retain(|thread| !thread.id.starts_with(&own));
                    seen.view.threads.extend(threads);
                });
            }
            Waiting::Stack(thread) => {
                // It went on meanwhile, or the user looks at another thread.
                if work.shown != Some((at, thread)) || !work.paused.contains(&(at, thread)) {
                    return Ok(());
                }
                let body = result.unwrap_or_default();
                let frames = list(&body, "stackFrames");
                let frames: Vec<DebugFrame> = frames
                    .iter()
                    .take(MAX_FRAMES)
                    .filter_map(|frame| self.frame(at, frame))
                    .collect();
                self.edit(|seen| {
                    seen.view.frames = frames;
                    seen.view.phase = DebugPhase::Paused;
                    seen.view.thread = Some(format!("{at}:{thread}"));
                    seen.view.pauses = seen.view.pauses.wrapping_add(1);
                });
            }
            Waiting::Breakpoints(path, lines) => {
                let Ok(body) = result else { return Ok(()) };
                let points = list(&body, "breakpoints");
                self.edit(|seen| {
                    for (line, point) in lines.into_iter().zip(points) {
                        let place = (path.clone(), line);
                        if point.get("verified") == Some(&json!(true)) {
                            seen.verified.insert(place.clone());
                        }
                        if let Some(id) = number(&point, "/id") {
                            work.placed.insert((at, id), place);
                        }
                    }
                });
            }
            Waiting::Scopes(reply) => {
                let values = result.map(|body| {
                    let scopes = list(&body, "scopes");
                    let values = scopes.iter().map(|scope| value_of(at, scope, "/none"));
                    json!(values.collect::<Vec<_>>())
                });
                let _ = reply.send(values);
            }
            Waiting::Inside(reply) => {
                let values = result.map(|body| {
                    let values = list(&body, "variables");
                    let values = values.iter().take(MAX_VALUES).map(|v| value_of(at, v, "/value"));
                    json!(values.collect::<Vec<_>>())
                });
                let _ = reply.send(values);
            }
            Waiting::Evaluate { reply, name, show } => {
                let value =
                    result.map(|body| DebugValue { name, ..value_of(at, &body, "/result") });
                if show {
                    self.edit(|seen| match &value {
                        Ok(value) => seen.write(OutputKind::Answer, &format!("{}\n", value.value)),
                        Err(error) => seen.write(OutputKind::Error, &format!("{error}\n")),
                    });
                }
                let _ = reply.send(value.map(|value| json!(value)));
            }
            Waiting::Set(reply, name) => {
                let value = result.map(|body| DebugValue { name, ..value_of(at, &body, "/value") });
                let _ = reply.send(value.map(|value| json!(value)));
            }
            Waiting::Last => {
                if let Some(link) = work.links.get_mut(at) {
                    link.open = false;
                }
            }
            Waiting::Panics => {
                let Ok(body) = result else { return Ok(()) };
                let points = list(&body, "breakpoints");
                let ids = points.iter().filter_map(|point| number(point, "/id")).collect();
                if let Some(link) = work.links.get_mut(at) {
                    link.panics = ids;
                }
            }
            Waiting::Nothing => {}
        }
        Ok(())
    }

    fn frame(&self, at: usize, frame: &Value) -> Option<DebugFrame> {
        let path = Path::new(text(frame, "/source/path"));
        // Names such as `<node_internals>/x` are not files.
        let path = path.is_absolute().then(|| (self.name)(path));
        let hint = [text(frame, "/presentationHint"), text(frame, "/source/presentationHint")];
        Some(DebugFrame {
            id: format!("{at}:{}", number(frame, "/id")?),
            name: text(frame, "/name").chars().take(500).collect(),
            line: number(frame, "/line").and_then(|line| line.try_into().ok()).unwrap_or(0),
            quiet: hint.iter().any(|hint| ["subtle", "label", "deemphasize"].contains(hint))
                || path.as_deref().is_none_or(|path| Path::new(path).is_absolute()),
            path,
        })
    }

    fn happened(&self, work: &mut Work, at: usize, event: &str, body: &Value) {
        let thread = number(body, "/threadId");
        match event {
            "initialized" => {
                if let Some(link) = work.links.get_mut(at) {
                    link.ready = true;
                }
                self.prepare(work, at);
            }
            "stopped" => {
                let all = body.get("allThreadsStopped") == Some(&json!(true));
                let own = format!("{at}:");
                if all {
                    let threads = lock(&self.shared).view.threads.clone();
                    let threads = threads.iter().filter_map(|thread| parts(&thread.id).ok());
                    work.paused.extend(threads.filter(|(link, _)| *link == at));
                }
                let first = || work.paused.iter().find(|(link, _)| *link == at).map(|(_, id)| *id);
                let Some(thread) = thread.or_else(first) else { return };
                work.paused.insert((at, thread));
                work.shown = Some((at, thread));
                let hit = body.get("hitBreakpointIds").and_then(Value::as_array);
                let hit = hit.into_iter().flatten().filter_map(Value::as_i64);
                let panics = work.links.get(at).map(|link| link.panics.as_slice());
                let panicked =
                    hit.into_iter().any(|id| panics.is_some_and(|all| all.contains(&id)));
                let reason = if panicked { "exception" } else { text(body, "/reason") };
                let note = if panicked {
                    Some("The program panicked.".to_owned())
                } else {
                    error_note(text(body, "/text"), text(body, "/description"))
                };
                self.edit(|seen| {
                    let is_error = reason == "exception";
                    seen.view.reason = Some(reason.to_owned());
                    seen.view.note = note.filter(|_| is_error);
                    for item in &mut seen.view.threads {
                        let here = all && item.id.starts_with(&own);
                        item.paused |= here || item.id == format!("{at}:{thread}");
                    }
                });
                if let Some(link) = work.links.get_mut(at) {
                    link.request("threads", json!({}), Waiting::Threads);
                    self.look(link, thread);
                }
            }
            // Some are only known once the program is.
            "capabilities" => {
                let new = body.get("capabilities").and_then(Value::as_object);
                let Some(link) = work.links.get_mut(at) else { return };
                if let (Some(new), Some(known)) = (new, link.capabilities.as_object_mut()) {
                    known.extend(new.clone());
                }
                self.pause_on(work, at);
            }
            "continued" => {
                let all = body.get("allThreadsContinued") != Some(&json!(false));
                self.went_on(work, at, thread.filter(|_| !all));
            }
            "thread" => {
                if text(body, "/reason") == "exited" {
                    let id = (at, thread.unwrap_or_default());
                    work.paused.remove(&id);
                }
                if let Some(link) = work.links.get_mut(at).filter(|link| link.ready) {
                    link.request("threads", json!({}), Waiting::Threads);
                }
            }
            "output" => {
                let kind = match text(body, "/category") {
                    "telemetry" => return,
                    "stdout" => OutputKind::Output,
                    "stderr" => OutputKind::Error,
                    _ => OutputKind::Note,
                };
                self.edit(|seen| seen.write(kind, text(body, "/output")));
            }
            "breakpoint" => {
                let id = number(body, "/breakpoint/id").unwrap_or(-1);
                let Some(place) = work.placed.get(&(at, id)).cloned() else { return };
                let fine = body.pointer("/breakpoint/verified") == Some(&json!(true));
                self.edit(|seen| {
                    if fine {
                        seen.verified.insert(place)
                    } else {
                        seen.verified.remove(&place)
                    };
                });
            }
            "exited" => {
                let code = number(body, "/exitCode").unwrap_or(0);
                self.edit(|seen| {
                    if code != 0 {
                        seen.view.note = Some(format!("code {code}"));
                    }
                });
            }
            "terminated" => {
                self.went_on(work, at, None);
                // Parts of a program can end while the rest goes on.
                if at == 0 {
                    work.ending = true;
                } else if let Some(link) = work.links.get_mut(at) {
                    link.request("disconnect", json!({}), Waiting::Last);
                    let own = format!("{at}:");
                    self.edit(|seen| {
                        seen.view.threads.retain(|thread| !thread.id.starts_with(&own))
                    });
                }
            }
            _ => {}
        }
    }

    /// A thread, or all of a link, runs again.
    fn went_on(&self, work: &mut Work, at: usize, thread: Option<i64>) {
        work.paused.retain(|(link, id)| *link != at || thread.is_some_and(|thread| thread != *id));
        if work.shown.is_some_and(|shown| !work.paused.contains(&shown)) {
            work.shown = None;
        }
        let paused = work.paused.clone();
        let shown = work.shown.is_some();
        self.edit(|seen| {
            for item in &mut seen.view.threads {
                item.paused = parts(&item.id).is_ok_and(|id| paused.contains(&id));
            }
            if !shown && seen.view.phase == DebugPhase::Paused {
                // The frames stay until the next pause, so that stepping does not flicker.
                seen.view.phase = DebugPhase::Running;
                (seen.view.reason, seen.view.note) = (None, None);
            }
        });
    }

    fn look(&self, link: &mut Link, thread: i64) {
        let what = json!({"threadId": thread, "startFrame": 0, "levels": MAX_FRAMES});
        link.request("stackTrace", what, Waiting::Stack(thread));
    }

    // ----- breakpoints -----

    /// Tells an adapter everything it needs before the program runs.
    fn prepare(&self, work: &mut Work, at: usize) {
        let mut paths: Vec<&str> =
            self.launch.breakpoints.iter().map(|point| point.path.as_str()).collect();
        paths.sort_unstable();
        paths.dedup();
        for path in paths {
            self.place(work, at, path);
        }
        self.pause_on(work, at);
        if let Some(link) = work.links.get_mut(at) {
            if link.can("supportsConfigurationDoneRequest") {
                link.request("configurationDone", json!({}), Waiting::Nothing);
            }
            link.request("threads", json!({}), Waiting::Threads);
        }
    }

    fn place(&self, work: &mut Work, at: usize, path: &str) {
        let Some(link) = work.links.get_mut(at).filter(|link| link.ready) else { return };
        let points = self.launch.breakpoints.iter();
        let points: Vec<&Breakpoint> =
            points.filter(|point| point.enabled && point.path == path).collect();
        let full = self.launch.folder.join(path.replace('/', "\\"));
        let name = path.rsplit('/').next().unwrap_or(path);
        let list: Vec<Value> = points
            .iter()
            .map(|point| {
                let mut one = json!({"line": point.line});
                if let Some(map) = one.as_object_mut() {
                    map.extend(
                        point.condition.clone().map(|text| ("condition".into(), json!(text))),
                    );
                    map.extend(point.log.clone().map(|text| ("logMessage".into(), json!(text))));
                }
                one
            })
            .collect();
        let lines: Vec<u32> = points.iter().map(|point| point.line).collect();
        let what = json!({"source": {"path": full, "name": name}, "breakpoints": list,
            "lines": lines, "sourceModified": false});
        link.request("setBreakpoints", what, Waiting::Breakpoints(path.to_owned(), lines));
    }

    fn pause_on(&self, work: &mut Work, at: usize) {
        let Some(link) = work.links.get_mut(at).filter(|link| link.ready) else { return };
        let filters = link.capabilities.get("exceptionBreakpointFilters").and_then(Value::as_array);
        let wanted = |filter: &&Value| match self.launch.pause_on {
            PauseOn::Nothing => false,
            PauseOn::All => true,
            PauseOn::Uncaught => {
                let name = text(filter, "/filter");
                filter.get("default") == Some(&json!(true))
                    || (name.contains("uncaught") || name.contains("panic"))
            }
        };
        // LLDB's own filter for panics stops nothing in programs of newer Rust versions.
        let is_native = self.launch.body.get("type") == Some(&json!("lldb"));
        let own = |filter: &&Value| !(is_native && text(filter, "/filter") == "rust_panic");
        let filters = filters.into_iter().flatten().filter(own).filter(wanted);
        let filters: Vec<&str> = filters.map(|filter| text(filter, "/filter")).collect();
        let what = json!({"filters": filters});
        link.request("setExceptionBreakpoints", what, Waiting::Nothing);
        if is_native {
            let on = self.launch.pause_on != PauseOn::Nothing;
            let names = PANIC_FUNCTIONS.iter().filter(|_| on);
            let list: Vec<Value> = names.map(|name| json!({"name": name})).collect();
            link.request("setFunctionBreakpoints", json!({"breakpoints": list}), Waiting::Panics);
        }
    }

    // ----- orders of the user -----

    fn obey(&mut self, work: &mut Work, order: Order) {
        match order {
            Order::Act(act) => self.act(work, act),
            Order::Ask(ask, reply) => {
                if let Err((reply, error)) = self.ask(work, ask, reply) {
                    let _ = reply.send(Err(error));
                }
            }
            Order::Breakpoints(path, list) => {
                self.launch.breakpoints.retain(|point| point.path != path);
                self.launch.breakpoints.extend(list);
                lock(&self.shared).verified.retain(|(other, _)| *other != path);
                work.placed.retain(|_, (other, _)| *other != path);
                for at in 0..work.links.len() {
                    self.place(work, at, &path);
                }
            }
            Order::PauseOn(pause_on) => {
                self.launch.pause_on = pause_on;
                for at in 0..work.links.len() {
                    self.pause_on(work, at);
                }
            }
        }
    }

    fn act(&self, work: &mut Work, act: DebugAct) {
        let command = match act {
            DebugAct::Stop => {
                work.ending = true;
                return;
            }
            DebugAct::Thread { thread } => {
                let Ok((at, thread)) = parts(&thread) else { return };
                if work.paused.contains(&(at, thread))
                    && let Some(link) = work.links.get_mut(at)
                {
                    work.shown = Some((at, thread));
                    self.look(link, thread);
                }
                return;
            }
            DebugAct::Pause => {
                let threads = lock(&self.shared).view.threads.clone();
                let threads = threads.iter().filter(|thread| !thread.paused);
                let threads: Vec<_> = threads.filter_map(|thread| parts(&thread.id).ok()).collect();
                // One thread of each part is enough; adapters pause the others with it.
                let mut done = HashSet::new();
                for (at, thread) in threads {
                    if done.insert(at)
                        && let Some(link) = work.links.get_mut(at)
                    {
                        link.request("pause", json!({"threadId": thread}), Waiting::Nothing);
                    }
                }
                return;
            }
            // These two are for the whole session, so its owner does them.
            DebugAct::Restart | DebugAct::Close => return,
            DebugAct::Continue => "continue",
            DebugAct::StepOver => "next",
            DebugAct::StepIn => "stepIn",
            DebugAct::StepOut => "stepOut",
        };
        let Some((at, thread)) = work.shown else { return };
        if let Some(link) = work.links.get_mut(at) {
            link.request(command, json!({"threadId": thread}), Waiting::Nothing);
        }
        // Adapters need not say that the program runs after they were told to run it.
        self.went_on(work, at, None);
        // If another part is still paused, it is shown now.
        if let Some((at, thread)) = work.paused.iter().next().copied()
            && let Some(link) = work.links.get_mut(at)
        {
            work.shown = Some((at, thread));
            self.look(link, thread);
        }
    }

    fn ask(&self, work: &mut Work, ask: DebugAsk, reply: Reply) -> Result<(), (Reply, String)> {
        let id = match &ask {
            DebugAsk::Scopes { frame: id }
            | DebugAsk::Inside { value: id }
            | DebugAsk::Evaluate { frame: Some(id), .. }
            | DebugAsk::Set { parent: id, .. } => parts(id).map(|(at, id)| (at, Some(id))),
            DebugAsk::Evaluate { frame: None, .. } => {
                // The last part is where the program's own code runs.
                let open = work.links.iter().rposition(|link| link.open && link.ready);
                Ok((open.unwrap_or(0), None))
            }
        };
        let (at, id) = match id {
            Ok(id) => id,
            Err(error) => return Err((reply, error)),
        };
        let Some(link) = work.links.get_mut(at).filter(|link| link.open) else {
            return Err((reply, "This part of the program has ended.".into()));
        };
        match ask {
            DebugAsk::Scopes { .. } => {
                link.request("scopes", json!({"frameId": id}), Waiting::Scopes(reply));
            }
            DebugAsk::Inside { .. } => {
                let what = json!({"variablesReference": id});
                link.request("variables", what, Waiting::Inside(reply));
            }
            DebugAsk::Evaluate { text, show, .. } => {
                // In its console, CodeLLDB expects commands of LLDB instead of expressions.
                let is_native = self.launch.body.get("type") == Some(&json!("lldb"));
                let context = match show {
                    _ if is_native => "watch",
                    true => "repl",
                    false => "hover",
                };
                let mut what = json!({"expression": text, "context": context});
                if let (Some(id), Some(map)) = (id, what.as_object_mut()) {
                    map.insert("frameId".into(), json!(id));
                }
                link.request(
                    "evaluate",
                    what,
                    Waiting::Evaluate { reply, name: text.clone(), show },
                );
                if show {
                    self.edit(|seen| seen.write(OutputKind::Asked, &format!("{text}\n")));
                }
            }
            DebugAsk::Set { name, text, .. } => {
                if !link.can("supportsSetVariable") {
                    return Err((reply, "This debugger cannot change values.".into()));
                }
                let what = json!({"variablesReference": id, "name": name, "value": text});
                link.request("setVariable", what, Waiting::Set(reply, name));
            }
        }
        Ok(())
    }

    /// Gives up on answers that take too long.
    fn expire(&self, work: &mut Work) -> Result<(), String> {
        let now = Instant::now();
        let late = "The debugger did not answer in time.";
        for link in &mut work.links {
            let old: Vec<u64> =
                link.pending.iter().filter(|(_, (end, _))| *end < now).map(|(id, _)| *id).collect();
            for id in old {
                match link.pending.remove(&id).map(|(_, what)| what) {
                    Some(Waiting::Start(..) | Waiting::Launch) => return Err(late.into()),
                    Some(
                        Waiting::Scopes(reply)
                        | Waiting::Inside(reply)
                        | Waiting::Evaluate { reply, .. }
                        | Waiting::Set(reply, _),
                    ) => drop(reply.send(Err(late.into()))),
                    _ => {}
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use kk_ipc::DebugSession;

    fn seen() -> Seen {
        Seen::new(DebugSession {
            id: 1,
            project: String::new(),
            name: String::new(),
            phase: DebugPhase::Running,
            threads: Vec::new(),
            thread: None,
            reason: None,
            note: None,
            frames: Vec::new(),
            pauses: 0,
            memory_mb: 0,
        })
    }

    #[test]
    fn output_is_plain_and_limited() {
        let mut seen = seen();
        seen.write(OutputKind::Output, "\u{1b}[31mred\u{1b}[0m\r\n\u{7}");
        let (next, list, missed) = seen.outputs_since(0);
        assert_eq!((list[0].text.as_str(), missed), ("red\n", false));
        for number in 0..MAX_OUTPUTS + 5 {
            seen.write(OutputKind::Output, &number.to_string());
        }
        let (end, list, missed) = seen.outputs_since(next);
        assert!(missed && list.len() == MAX_OUTPUTS);
        assert_eq!(seen.outputs_since(end), (end, vec![], false));
    }

    #[test]
    fn errors_are_told_once() {
        assert_eq!(error_note("ValueError", "no good").as_deref(), Some("ValueError: no good"));
        assert_eq!(error_note("Error: x", "Paused on exception").as_deref(), Some("Error: x"));
        assert_eq!(error_note("", ""), None);
    }

    #[test]
    fn ids_belong_to_a_link() {
        assert_eq!(parts("2:1000"), Ok((2, 1000)));
        assert!(parts("x").is_err() && parts("1:").is_err());
    }
}
