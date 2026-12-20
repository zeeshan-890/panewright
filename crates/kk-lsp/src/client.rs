//! One language server: a task that owns the process, starts it when there is work, keeps it
//! informed about open files, and stops it when nothing happens.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use kk_ipc::ServerPhase;
use kk_platform::{ContainedChild, spawn_contained};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, BufReader};
use tokio::process::{ChildStderr, Command as Program};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, interval, sleep, sleep_until, timeout};

use crate::known::{Found, Language, find, offer, run, works};
use crate::wire::{read_message, to_uri, write_message};

const IDLE: Duration = Duration::from_secs(10 * 60);
const IDLE_WITHOUT_FILES: Duration = Duration::from_secs(60);
const INSTALL_LIMIT: Duration = Duration::from_secs(10 * 60);
const START_LIMIT: Duration = Duration::from_secs(60);
const PULL_DELAY: Duration = Duration::from_millis(200);
const MAX_PENDING: usize = 64;
/// After so many crashes in `CRASH_TIME`, the user decides whether to try again.
const MAX_CRASHES: usize = 3;
const CRASH_TIME: Duration = Duration::from_secs(180);

pub enum Command {
    /// The text of this file in `Shared::docs` is new.
    Synced(String),
    Saved(String),
    Closed(String),
    Ask(Ask),
    /// Files on disk changed: their address and the protocol's number for what happened.
    Changed(Vec<(String, u8)>),
    Sleep,
    /// Look for the server again, or start it again.
    Retry,
    /// Install the missing server, then start it.
    Install,
}

pub struct Ask {
    pub method: &'static str,
    pub params: Value,
    pub limit: Duration,
    pub reply: oneshot::Sender<Result<Answer, String>>,
}

#[derive(Debug)]
pub struct Answer {
    pub result: Value,
    /// Edits the server asked for while it worked on a command.
    pub applied: Vec<Value>,
}

pub struct Doc {
    pub language: &'static str,
    pub text: Arc<str>,
    version: i32,
    /// The version the running server has.
    sent: Option<i32>,
}

impl Doc {
    pub fn new(language: &'static str, text: Arc<str>) -> Self {
        Self { language, text, version: 1, sent: None }
    }

    /// Returns whether the text is another one.
    pub fn replace(&mut self, text: Arc<str>) -> bool {
        let new = self.text != text;
        if new {
            self.text = text;
            self.version += 1;
        }
        new
    }
}

#[derive(Debug, Clone)]
pub struct Status {
    pub phase: ServerPhase,
    pub note: Option<String>,
    pub memory: u64,
    pub capabilities: Arc<Value>,
    pub used: Instant,
}

/// What the task and its callers both see. Locked only for moments.
pub struct Shared {
    pub status: Mutex<Status>,
    pub docs: Mutex<HashMap<String, Doc>>,
}

impl Shared {
    pub fn new() -> Self {
        let status = Status {
            phase: ServerPhase::Asleep,
            note: None,
            memory: 0,
            capabilities: Arc::default(),
            used: Instant::now(),
        };
        Self { status: Mutex::new(status), docs: Mutex::default() }
    }

    pub fn status(&self) -> MutexGuard<'_, Status> {
        self.status.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn docs(&self) -> MutexGuard<'_, HashMap<String, Doc>> {
        self.docs.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What a server says on its own.
pub enum News {
    Status,
    Installed,
    /// All problems of a file. `pulled` if they were asked for; both kinds exist side by side.
    Problems {
        uri: String,
        list: Vec<Value>,
        pulled: bool,
    },
}

pub struct Client {
    pub language: Language,
    pub folder: PathBuf,
    pub tools: PathBuf,
    pub shared: Arc<Shared>,
    pub commands: mpsc::Receiver<Command>,
    pub tell: Box<dyn Fn(News) + Send + Sync>,
    /// The request that woke the server.
    pub waiting: Vec<Ask>,
}

enum End {
    Slept,
    Restart,
    /// Nobody needs this server any more.
    Dropped,
    Crashed(String),
}

enum Pending {
    Start,
    Ask(oneshot::Sender<Result<Answer, String>>),
    Pull(String),
}

/// A running process.
struct Server {
    writer: mpsc::Sender<Value>,
    pending: HashMap<u64, (Instant, Pending)>,
    next: u64,
    ready: bool,
    pulls: bool,
    pull_at: Option<Instant>,
    /// Requests that came before the server was ready.
    early: Vec<Ask>,
    work: HashMap<String, String>,
    applied: Vec<Value>,
}

impl Server {
    /// Fails if the server stopped reading.
    fn send(&self, message: Value) -> Result<(), String> {
        self.writer.try_send(message).map_err(|_| "It does not react any more.".to_owned())
    }

    fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    fn request(
        &mut self,
        method: &str,
        params: Value,
        limit: Duration,
        what: Pending,
    ) -> Result<(), String> {
        self.next += 1;
        self.pending.insert(self.next, (Instant::now() + limit, what));
        self.send(json!({"jsonrpc": "2.0", "id": self.next, "method": method, "params": params}))
    }

    fn ask(&mut self, ask: Ask) -> Result<(), String> {
        if !self.ready && self.early.len() < MAX_PENDING {
            self.early.push(ask);
        } else if self.pending.len() >= MAX_PENDING {
            let _ = ask.reply.send(Err("The language server is too busy.".into()));
        } else {
            return self.request(ask.method, ask.params, ask.limit, Pending::Ask(ask.reply));
        }
        Ok(())
    }
}

impl Client {
    pub async fn run(mut self) {
        let mut crashes: Vec<Instant> = Vec::new();
        loop {
            if !self.wait_for_work().await {
                return;
            }
            loop {
                self.phase(ServerPhase::Starting, None);
                let Some(found) = self.look().await else {
                    self.waiting.clear();
                    break;
                };
                match self.serve(&found).await {
                    End::Dropped => return,
                    End::Restart => crashes.clear(),
                    End::Slept => {
                        self.phase(ServerPhase::Asleep, None);
                        break;
                    }
                    End::Crashed(error) => {
                        tracing::warn!(language = self.language.name(), error, "a server ended");
                        crashes.retain(|time| time.elapsed() < CRASH_TIME);
                        crashes.push(Instant::now());
                        if crashes.len() >= MAX_CRASHES {
                            crashes.clear();
                            self.phase(ServerPhase::Failed, Some(error));
                            break;
                        }
                        sleep(Duration::from_secs(crashes.len() as u64)).await;
                    }
                }
            }
        }
    }

    fn phase(&self, phase: ServerPhase, note: Option<String>) {
        {
            let mut status = self.shared.status();
            (status.phase, status.note) = (phase, note);
            if phase != ServerPhase::Ready {
                status.memory = 0;
            }
        }
        (self.tell)(News::Status);
    }

    /// Finds the server, or says what is missing.
    async fn look(&self) -> Option<Found> {
        let (language, folder, tools) = (self.language, self.folder.clone(), self.tools.clone());
        let search = move || (find(language, &folder, &tools), offer(language, &folder, &tools));
        let (found, offer) = tokio::task::spawn_blocking(search).await.ok()?;
        if let Some(found) = found
            && works(self.language, &found, &self.folder).await
        {
            return Some(found);
        }
        self.phase(ServerPhase::Missing, offer.map(|offer| offer.text));
        None
    }

    async fn install(&self) -> bool {
        let (language, folder, tools) = (self.language, self.folder.clone(), self.tools.clone());
        let prepare = move || {
            let offer = offer(language, &folder, &tools)?;
            std::fs::create_dir_all(&tools).ok()?;
            Some(offer)
        };
        let Ok(Some(offer)) = tokio::task::spawn_blocking(prepare).await else { return false };
        self.phase(ServerPhase::Installing, Some(offer.text));
        // A project can choose its own Rust, but must not influence npm.
        let place = if language == Language::Rust { &self.folder } else { &self.tools };
        match run(&offer.program, &offer.args, place, INSTALL_LIMIT).await {
            Ok(_) => {
                (self.tell)(News::Installed);
                true
            }
            Err(error) => {
                self.phase(ServerPhase::Failed, Some(error));
                false
            }
        }
    }

    /// Waits without a process. Returns false if nobody can ask any more.
    async fn wait_for_work(&mut self) -> bool {
        loop {
            let Some(command) = self.commands.recv().await else { return false };
            let phase = self.shared.status().phase;
            let asleep = phase == ServerPhase::Asleep;
            match command {
                Command::Retry => return true,
                Command::Synced(_) if asleep => return true,
                Command::Ask(ask) if asleep => {
                    self.waiting.push(ask);
                    return true;
                }
                Command::Install => {
                    let installed = self.install().await;
                    if installed {
                        return true;
                    }
                }
                // Dropping a question tells that there is no answer.
                _ => {}
            }
        }
    }

    async fn serve(&mut self, found: &Found) -> End {
        match self.start(found) {
            Err(error) => End::Crashed(error.to_string()),
            Ok((started, incoming, writer, errors)) => {
                let end = self.work(&started, incoming, writer).await;
                for doc in self.shared.docs().values_mut() {
                    doc.sent = None;
                }
                let End::Crashed(reason) = end else { return end };
                // Dropping `started` ends the process and everything it started.
                let said = timeout(Duration::from_millis(300), errors).await;
                let said = said.ok().and_then(Result::ok).filter(|said| !said.is_empty());
                End::Crashed(said.unwrap_or(reason))
            }
        }
    }

    #[allow(clippy::type_complexity)]
    fn start(
        &self,
        found: &Found,
    ) -> std::io::Result<(
        ContainedChild,
        mpsc::Receiver<std::io::Result<Value>>,
        mpsc::Sender<Value>,
        tokio::task::JoinHandle<String>,
    )> {
        let mut command = Program::new(&found.program);
        command.args(&found.args).current_dir(&self.folder);
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut started = spawn_contained(&mut command)?;
        let missing = || std::io::Error::other("a standard stream is missing");
        let mut stdin = started.child.stdin.take().ok_or_else(missing)?;
        let stdout = started.child.stdout.take().ok_or_else(missing)?;
        let stderr = started.child.stderr.take().ok_or_else(missing)?;
        let (writer, mut lines) = mpsc::channel::<Value>(256);
        tokio::spawn(async move {
            while let Some(message) = lines.recv().await {
                if write_message(&mut stdin, &message).await.is_err() {
                    return;
                }
            }
        });
        let (sender, incoming) = mpsc::channel(64);
        tokio::spawn(async move {
            let mut from = BufReader::new(stdout);
            while let Some(message) = read_message(&mut from).await.transpose() {
                let failed = message.is_err();
                if sender.send(message).await.is_err() || failed {
                    return;
                }
            }
        });
        Ok((started, incoming, writer, tokio::spawn(last_words(stderr))))
    }

    async fn work(
        &mut self,
        started: &ContainedChild,
        mut incoming: mpsc::Receiver<std::io::Result<Value>>,
        writer: mpsc::Sender<Value>,
    ) -> End {
        let mut server = Server {
            writer,
            pending: HashMap::new(),
            next: 0,
            ready: false,
            pulls: false,
            pull_at: None,
            early: std::mem::take(&mut self.waiting),
            work: HashMap::new(),
            applied: Vec::new(),
        };
        let started_it = server.request("initialize", self.greeting(), START_LIMIT, Pending::Start);
        if let Err(error) = started_it {
            return End::Crashed(error);
        }
        let mut tick = interval(Duration::from_secs(2));
        loop {
            let pull_at = server.pull_at;
            let pull = async {
                match pull_at {
                    Some(at) => sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            let done = tokio::select! {
                command = self.commands.recv() => match command {
                    None => return End::Dropped,
                    Some(Command::Sleep) => {
                        leave(&mut server, &mut incoming).await;
                        return End::Slept;
                    }
                    Some(Command::Retry) => {
                        leave(&mut server, &mut incoming).await;
                        return End::Restart;
                    }
                    Some(command) => self.obey(&mut server, command),
                },
                message = incoming.recv() => match message {
                    None => Err("It ended unexpectedly.".into()),
                    Some(Err(error)) => Err(format!("It sent something unreadable: {error}")),
                    Some(Ok(message)) => self.hear(&mut server, message),
                },
                () = pull => {
                    server.pull_at = None;
                    self.pull(&mut server)
                }
                _ = tick.tick() => {
                    if self.is_idle() {
                        leave(&mut server, &mut incoming).await;
                        return End::Slept;
                    }
                    self.measure(started);
                    expire(&mut server).and_then(|()| self.sync_all(&mut server))
                }
            };
            if let Err(error) = done {
                return End::Crashed(error);
            }
        }
    }

    fn is_idle(&self) -> bool {
        let quiet = self.shared.status().used.elapsed();
        quiet > IDLE || (quiet > IDLE_WITHOUT_FILES && self.shared.docs().is_empty())
    }

    fn measure(&self, started: &ContainedChild) {
        let Ok(stats) = started.job.stats() else { return };
        let before = std::mem::replace(&mut self.shared.status().memory, stats.private_bytes);
        // The window shows whole megabytes, and small changes do not matter.
        if before.abs_diff(stats.private_bytes) > 8 << 20 {
            (self.tell)(News::Status);
        }
    }

    fn greeting(&self) -> Value {
        let uri = to_uri(&self.folder);
        let name = self.folder.file_name().unwrap_or_default().to_string_lossy();
        // Others watch the folder themselves if the editor does not offer it, which saves work.
        let watch = self.language == Language::Python;
        let markdown = json!(["markdown", "plaintext"]);
        let mut texts = json!({
            "synchronization": {"didSave": true},
            "publishDiagnostics": {"tagSupport": {"valueSet": [1, 2]}},
            "completion": {"contextSupport": true, "completionItem": {
                "snippetSupport": true, "labelDetailsSupport": true, "deprecatedSupport": true,
                "tagSupport": {"valueSet": [1]}, "documentationFormat": markdown,
                "resolveSupport": {"properties": ["documentation", "detail", "additionalTextEdits"]}}},
            "hover": {"contentFormat": markdown},
            "signatureHelp": {"signatureInformation": {"documentationFormat": markdown,
                "activeParameterSupport": true, "parameterInformation": {"labelOffsetSupport": true}}},
            "definition": {}, "typeDefinition": {}, "implementation": {}, "references": {},
            "rename": {}, "formatting": {},
            "codeAction": {"dataSupport": true, "isPreferredSupport": true,
                "resolveSupport": {"properties": ["edit", "command"]},
                "codeActionLiteralSupport": {"codeActionKind": {"valueSet":
                    ["", "quickfix", "refactor", "source", "source.organizeImports"]}}},
        });
        if self.language == Language::TypeScript
            && let Some(texts) = texts.as_object_mut()
        {
            texts.insert("diagnostic".into(), json!({}));
        }
        json!({
            "processId": std::process::id(),
            "clientInfo": {"name": "Karkhana"},
            "rootUri": uri,
            "workspaceFolders": [{"uri": uri, "name": name}],
            "initializationOptions": self.language.options(),
            "capabilities": {
                "general": {"positionEncodings": ["utf-16"]},
                "window": {"workDoneProgress": true},
                "workspace": {"configuration": true, "workspaceFolders": true, "applyEdit": true,
                    "workspaceEdit": {"documentChanges": true},
                    "diagnostics": {"refreshSupport": true},
                    "didChangeWatchedFiles": {"dynamicRegistration": watch}},
                "textDocument": texts,
            },
        })
    }

    fn obey(&self, server: &mut Server, command: Command) -> Result<(), String> {
        match command {
            Command::Synced(uri) if server.ready => self.sync(server, &uri),
            Command::Saved(uri) if server.ready => {
                server.notify("textDocument/didSave", json!({"textDocument": {"uri": uri}}))
            }
            Command::Closed(uri) if server.ready => {
                let about = json!({"textDocument": {"uri": uri}});
                server.notify("textDocument/didClose", about)?;
                // It may have been opened again already.
                if let Some(doc) = self.shared.docs().get_mut(&uri) {
                    doc.sent = None;
                }
                self.sync(server, &uri)
            }
            Command::Changed(files) if server.ready => {
                server.pull_at = Some(Instant::now() + 2 * PULL_DELAY);
                let changes = files.iter().map(|(uri, kind)| json!({"uri": uri, "type": kind}));
                let changes = json!({"changes": changes.collect::<Vec<_>>()});
                server.notify("workspace/didChangeWatchedFiles", changes)
            }
            Command::Ask(ask) => {
                self.sync_all(server)?;
                server.ask(ask)
            }
            _ => Ok(()),
        }
    }

    /// Sends what the server has not seen yet.
    fn sync_all(&self, server: &mut Server) -> Result<(), String> {
        if !server.ready {
            return Ok(());
        }
        let uris: Vec<String> = {
            let docs = self.shared.docs();
            let new = docs.iter().filter(|(_, doc)| doc.sent != Some(doc.version));
            new.map(|(uri, _)| uri.clone()).collect()
        };
        uris.iter().try_for_each(|uri| self.sync(server, uri))
    }

    /// Tells the server about the newest text of a file.
    fn sync(&self, server: &mut Server, uri: &str) -> Result<(), String> {
        let mut docs = self.shared.docs();
        let Some(doc) = docs.get_mut(uri) else { return Ok(()) };
        let sent = doc.sent.replace(doc.version);
        if sent == Some(doc.version) {
            return Ok(());
        }
        server.pull_at = Some(Instant::now() + PULL_DELAY);
        let (version, text) = (doc.version, &*doc.text);
        if sent.is_some() {
            let about = json!({"uri": uri, "version": version});
            // Every server accepts the whole text, and it cannot get out of step.
            let change = json!({"textDocument": about, "contentChanges": [{"text": text}]});
            return server.notify("textDocument/didChange", change);
        }
        let language = doc.language;
        let about = json!({"uri": uri, "languageId": language, "version": version, "text": text});
        server.notify("textDocument/didOpen", json!({"textDocument": about}))
    }

    fn pull(&self, server: &mut Server) -> Result<(), String> {
        if !server.pulls {
            return Ok(());
        }
        let uris: Vec<String> = self.shared.docs().keys().cloned().collect();
        for uri in uris.into_iter().take(MAX_PENDING) {
            let params = json!({"textDocument": {"uri": uri}});
            let limit = Duration::from_secs(30);
            server.request("textDocument/diagnostic", params, limit, Pending::Pull(uri))?;
        }
        Ok(())
    }

    fn hear(&self, server: &mut Server, mut message: Value) -> Result<(), String> {
        let id = message.get("id").cloned();
        let params = message.get_mut("params").map(Value::take).unwrap_or_default();
        match (message.get("method").and_then(Value::as_str), id) {
            (Some(method), Some(id)) => {
                let answer = self.answer(server, method, params);
                let mut reply = json!({"jsonrpc": "2.0", "id": id});
                let (key, value) = match answer {
                    Some(result) => ("result", result),
                    None => ("error", json!({"code": -32601, "message": "not supported"})),
                };
                if let Some(reply) = reply.as_object_mut() {
                    reply.insert(key.into(), value);
                }
                server.send(reply)
            }
            (Some("textDocument/publishDiagnostics"), None) => {
                let uri = params.get("uri").and_then(Value::as_str).unwrap_or_default();
                let list = params.get("diagnostics").and_then(Value::as_array).cloned();
                let (uri, list) = (uri.to_owned(), list.unwrap_or_default());
                (self.tell)(News::Problems { uri, list, pulled: false });
                Ok(())
            }
            (Some("$/progress"), None) => {
                self.progress(server, &params);
                Ok(())
            }
            (None, Some(id)) => self.answered(server, id.as_u64().unwrap_or_default(), message),
            _ => Ok(()),
        }
    }

    /// Answers a question of the server, or returns `None` if it is not known.
    fn answer(&self, server: &mut Server, method: &str, params: Value) -> Option<Value> {
        Some(match method {
            "workspace/configuration" => {
                let items = params.get("items").and_then(Value::as_array).into_iter().flatten();
                let section =
                    |item: &Value| item.get("section").and_then(Value::as_str).map(str::to_owned);
                items
                    .map(|item| self.language.settings(&section(item).unwrap_or_default()))
                    .collect()
            }
            "workspace/applyEdit" => {
                if server.applied.len() < 16 {
                    server.applied.extend(params.get("edit").cloned());
                }
                json!({"applied": true})
            }
            "workspace/diagnostic/refresh" => {
                server.pull_at = Some(Instant::now() + PULL_DELAY);
                Value::Null
            }
            "workspace/workspaceFolders"
            | "client/registerCapability"
            | "client/unregisterCapability"
            | "window/workDoneProgress/create"
            | "window/showMessageRequest"
            | "workspace/codeLens/refresh"
            | "workspace/semanticTokens/refresh"
            | "workspace/inlayHint/refresh" => Value::Null,
            _ => return None,
        })
    }

    fn progress(&self, server: &mut Server, params: &Value) {
        let token = params.get("token").map(Value::to_string).unwrap_or_default();
        let text = |key: &str| params.pointer(&format!("/value/{key}")).and_then(Value::as_str);
        match text("kind") {
            Some("begin") if server.work.len() < 32 => {
                server.work.insert(token, text("title").unwrap_or_default().to_owned());
            }
            Some("end") => drop(server.work.remove(&token)),
            // Percentages would cause many updates and say little.
            _ => return,
        }
        let note = server.work.values().find(|title| !title.is_empty()).cloned();
        if server.ready && self.shared.status().note != note {
            self.phase(ServerPhase::Ready, note);
        }
    }

    fn answered(&self, server: &mut Server, id: u64, mut message: Value) -> Result<(), String> {
        let Some((_, what)) = server.pending.remove(&id) else { return Ok(()) };
        let error = message.pointer("/error/message").and_then(Value::as_str);
        let error = error.map(|text| text.chars().take(500).collect::<String>());
        let mut result = message.get_mut("result").map(Value::take).unwrap_or_default();
        match what {
            Pending::Start => {
                if let Some(error) = error {
                    return Err(error);
                }
                let capabilities = result.get_mut("capabilities").map(Value::take);
                let capabilities = capabilities.unwrap_or_default();
                server.pulls = self.language == Language::TypeScript
                    && capabilities.get("diagnosticProvider").is_some();
                self.shared.status().capabilities = Arc::new(capabilities);
                server.ready = true;
                server.notify("initialized", json!({}))?;
                self.phase(ServerPhase::Ready, None);
                self.sync_all(server)?;
                for ask in std::mem::take(&mut server.early) {
                    server.ask(ask)?;
                }
                Ok(())
            }
            Pending::Ask(reply) => {
                let applied = std::mem::take(&mut server.applied);
                let answer = error.map_or(Ok(Answer { result, applied }), Err);
                let _ = reply.send(answer);
                Ok(())
            }
            Pending::Pull(uri) => {
                if error.is_some() {
                    // Cancelled because something changed meanwhile.
                    server.pull_at.get_or_insert(Instant::now() + 5 * PULL_DELAY);
                } else if let Some(Value::Array(list)) = result.get_mut("items").map(Value::take) {
                    (self.tell)(News::Problems { uri, list, pulled: true });
                }
                Ok(())
            }
        }
    }
}

/// Gives up on answers that take too long. A server that never starts counts as crashed.
fn expire(server: &mut Server) -> Result<(), String> {
    let now = Instant::now();
    let late: Vec<u64> =
        server.pending.iter().filter(|(_, (end, _))| *end < now).map(|(id, _)| *id).collect();
    for id in late {
        match server.pending.remove(&id) {
            Some((_, Pending::Start)) => return Err("It did not start in time.".into()),
            Some((_, Pending::Ask(reply))) => {
                let _ = reply.send(Err("The language server did not answer in time.".into()));
                server.notify("$/cancelRequest", json!({"id": id}))?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Asks the server to end, and gives it a moment to save its caches.
async fn leave(server: &mut Server, incoming: &mut mpsc::Receiver<std::io::Result<Value>>) {
    server.next += 1;
    let id = server.next;
    let _ = server.send(json!({"jsonrpc": "2.0", "id": id, "method": "shutdown"}));
    let answered = async {
        while let Some(Ok(message)) = incoming.recv().await {
            if message.get("method").is_none()
                && message.get("id").and_then(Value::as_u64) == Some(id)
            {
                return;
            }
        }
    };
    let _ = timeout(Duration::from_secs(2), answered).await;
    let _ = server.notify("exit", Value::Null);
    let _ = timeout(Duration::from_millis(500), async { while incoming.recv().await.is_some() {} })
        .await;
}

/// Reads what a process says about errors, and keeps the end of it.
async fn last_words(mut from: ChildStderr) -> String {
    let mut last = Vec::new();
    let mut piece = [0; 4096];
    while let Ok(count @ 1..) = from.read(&mut piece).await {
        last.extend(piece.iter().take(count));
        let extra = last.len().saturating_sub(1000);
        last.drain(..extra);
    }
    String::from_utf8_lossy(&last).trim().to_owned()
}
