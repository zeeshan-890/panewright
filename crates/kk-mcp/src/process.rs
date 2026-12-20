use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use kk_platform::{Job, spawn_contained};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout, Command};
use tokio::sync::{mpsc, oneshot};

use crate::ServerSpec;

/// Longest accepted message. Tool results can contain images.
const MAX_MESSAGE: u64 = 64 * 1024 * 1024;

pub(crate) struct Call {
    pub client: u64,
    pub original: Value,
    pub progress: Option<Value>,
    reply: oneshot::Sender<Value>,
}

/// What the server sent that is not an answer to a call.
pub(crate) enum Notice {
    /// For one client only.
    Client(u64, Value),
    /// For every attached client.
    Everyone(Value),
}

/// One running server process.
pub(crate) struct Process {
    writer: mpsc::Sender<Value>,
    /// `None` once the process has ended.
    calls: Arc<Mutex<Option<HashMap<u64, Call>>>>,
    next: AtomicU64,
    job: Job,
}

fn lock(calls: &Mutex<Option<HashMap<u64, Call>>>) -> MutexGuard<'_, Option<HashMap<u64, Call>>> {
    calls.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Process {
    pub fn start(spec: &ServerSpec, notices: mpsc::Sender<Notice>) -> io::Result<Self> {
        let mut command = Command::new(resolve(&spec.command));
        command
            .args(&spec.args)
            .envs(&spec.env)
            .current_dir(&spec.folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut started = spawn_contained(&mut command)?;
        let missing = || io::Error::other("a standard stream is missing");
        let stdin = started.child.stdin.take().ok_or_else(missing)?;
        let stdout = started.child.stdout.take().ok_or_else(missing)?;
        let (writer, lines) = mpsc::channel(64);
        let calls = Arc::new(Mutex::new(Some(HashMap::new())));
        tokio::spawn(write(stdin, lines));
        let reader = read(stdout, calls.clone(), writer.clone(), notices);
        let ended = calls.clone();
        tokio::spawn(async move {
            // `child` is owned here, so it is not killed before its output has been read.
            let mut child = started.child;
            tokio::select! {
                () = reader => {}
                _ = child.wait() => {}
            }
            // Dropping the calls wakes everyone who waits for an answer.
            lock(&ended).take();
        });
        Ok(Self { writer, calls, next: AtomicU64::new(1), job: started.job })
    }

    pub fn is_running(&self) -> bool {
        lock(&self.calls).is_some()
    }

    pub fn active_calls(&self) -> usize {
        lock(&self.calls).as_ref().map_or(0, HashMap::len)
    }

    pub fn private_bytes(&self) -> u64 {
        self.job.stats().map_or(0, |stats| stats.private_bytes)
    }

    pub async fn notify(&self, message: Value) {
        // A failure means the process has ended, which the next call reports.
        let _ = self.writer.send(message).await;
    }

    /// Forwards a request under a new id and waits. `None` if the process ended.
    /// If the caller stops waiting, the server is told to cancel.
    pub async fn call(&self, client: u64, mut message: Value) -> Option<Value> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let original = message.get("id").cloned().unwrap_or_default();
        let token = message.pointer_mut("/params/_meta/progressToken");
        // The call id doubles as a progress token that is unique across sessions.
        let progress = token.map(|token| std::mem::replace(token, id.into()));
        if let Some(slot) = message.get_mut("id") {
            *slot = id.into();
        }
        let (reply, answer) = oneshot::channel();
        lock(&self.calls)
            .as_mut()?
            .insert(id, Call { client, original: original.clone(), progress, reply });
        let mut guard = CancelOnDrop { process: self, id, armed: true };
        self.writer.send(message).await.ok()?;
        let mut answer = answer.await.ok()?;
        guard.armed = false;
        if let Some(slot) = answer.get_mut("id") {
            *slot = original;
        }
        Some(answer)
    }

    /// Passes on a client's cancellation, translated to the id the server knows.
    pub async fn cancel(&self, client: u64, original: &Value, reason: Option<Value>) {
        let id = lock(&self.calls).as_ref().and_then(|calls| {
            calls
                .iter()
                .find(|(_, call)| call.client == client && call.original == *original)
                .map(|(id, _)| *id)
        });
        if let Some(id) = id {
            self.notify(cancelled(id, reason)).await;
        }
    }
}

fn cancelled(id: u64, reason: Option<Value>) -> Value {
    let mut params = json!({ "requestId": id });
    if let (Some(reason), Some(params)) = (reason, params.as_object_mut()) {
        params.insert("reason".into(), reason);
    }
    json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": params})
}

struct CancelOnDrop<'a> {
    process: &'a Process,
    id: u64,
    armed: bool,
}

impl Drop for CancelOnDrop<'_> {
    fn drop(&mut self) {
        if let Some(calls) = lock(&self.process.calls).as_mut() {
            calls.remove(&self.id);
        }
        if self.armed {
            // Best effort: drop cannot wait, and a full queue means the server is stuck anyway.
            let _ = self.process.writer.try_send(cancelled(self.id, None));
        }
    }
}

async fn write(mut stdin: ChildStdin, mut lines: mpsc::Receiver<Value>) {
    while let Some(line) = lines.recv().await {
        let mut bytes = line.to_string().into_bytes();
        bytes.push(b'\n');
        if stdin.write_all(&bytes).await.is_err() {
            return;
        }
    }
}

async fn read(
    stdout: ChildStdout,
    calls: Arc<Mutex<Option<HashMap<u64, Call>>>>,
    writer: mpsc::Sender<Value>,
    notices: mpsc::Sender<Notice>,
) {
    let mut reader = BufReader::new(stdout);
    let mut line = Vec::new();
    loop {
        line.clear();
        let mut limited = (&mut reader).take(MAX_MESSAGE);
        match limited.read_until(b'\n', &mut line).await {
            Ok(1..) if line.last() == Some(&b'\n') => {}
            _ => return, // ended, failed, or a message too large to trust the stream further
        }
        // Some servers print plain text to stdout. Skip it.
        let Ok(message) = serde_json::from_slice::<Value>(&line) else { continue };
        let id = message.get("id").cloned();
        match (message.get("method").and_then(Value::as_str), id) {
            (None, Some(id)) => {
                let call = id
                    .as_u64()
                    .and_then(|id| lock(&calls).as_mut().and_then(|calls| calls.remove(&id)));
                if let Some(call) = call {
                    let _ = call.reply.send(message);
                }
            }
            (Some("ping"), Some(id)) => {
                let _ = writer.try_send(json!({"jsonrpc": "2.0", "id": id, "result": {}}));
            }
            // We declare no client features, so a server should not ask. Refuse, never guess.
            (Some(_), Some(id)) => {
                let error = json!({"code": -32601, "message": "not available for shared servers"});
                let _ = writer.try_send(json!({"jsonrpc": "2.0", "id": id, "error": error}));
            }
            (Some("notifications/progress"), None) => {
                if let Some((client, message)) = route_progress(&calls, message) {
                    // Progress is only informative, so it is dropped when a client is slow.
                    let _ = notices.try_send(Notice::Client(client, message));
                }
            }
            (Some(method), None) if method.ends_with("/list_changed") => {
                let _ = notices.send(Notice::Everyone(message)).await;
            }
            _ => {}
        }
    }
}

fn route_progress(
    calls: &Mutex<Option<HashMap<u64, Call>>>,
    mut message: Value,
) -> Option<(u64, Value)> {
    let token = message.pointer_mut("/params/progressToken")?;
    let calls = lock(calls);
    let call = calls.as_ref()?.get(&token.as_u64()?)?;
    *token = call.progress.clone()?;
    Some((call.client, message))
}

/// Finds a program the way a shell does. Windows only adds `.exe` by itself, but tools such as
/// `npx` are `.cmd` files.
fn resolve(command: &str) -> PathBuf {
    let given = PathBuf::from(command);
    if given.extension().is_some() || given.components().count() > 1 {
        return given;
    }
    let folders = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&folders)
        .flat_map(|folder| {
            ["exe", "cmd", "bat", "com"].map(|end| folder.join(command).with_extension(end))
        })
        .find(|path| path.is_file())
        .unwrap_or(given)
}
