use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use kk_platform::{Job, JobStats, spawn_contained};
use kk_proto::{Decision, Incoming, MAX_LINE_BYTES, outgoing, parse_line};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::timeout;

use crate::lines::{Line, read_line};

const WRITE_QUEUE: usize = 64;
const EVENT_QUEUE: usize = 256;
const MAX_PENDING: usize = 256;
const STDERR_TAIL: usize = 64 * 1024;
const CLOSE_GRACE: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionMode {
    Ask,
    Edits,
    Plan,
    Auto,
    Full,
}

impl PermissionMode {
    pub fn cli_name(self) -> &'static str {
        match self {
            Self::Ask => "manual",
            Self::Edits => "acceptEdits",
            Self::Plan => "plan",
            Self::Auto => "auto",
            Self::Full => "bypassPermissions",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Launch {
    pub program: PathBuf,
    pub folder: PathBuf,
    pub mode: PermissionMode,
    /// The user enabled Full for this project, so the session may switch to it later.
    pub allow_full: bool,
    pub resume: Option<String>,
    /// Continue from this message in a copy of the conversation, instead of from its end.
    pub resume_at: Option<String>,
    pub effort: Option<String>,
    /// Connect to the user's Chrome.
    pub chrome: bool,
    /// Exact names of MCP servers the host serves itself. See PROTOCOL.md section 6.
    pub claimed_mcp: Vec<String>,
    /// Asks the CLI to suggest the user's next message after each answer. It costs a small request each time.
    pub suggestions: bool,
    /// False only in tests, which must not leave transcripts behind.
    pub save_transcript: bool,
}

impl Launch {
    fn arguments(&self) -> Vec<OsString> {
        let mut args: Vec<OsString> = [
            "--output-format=stream-json",
            "--input-format=stream-json",
            "--verbose",
            "--permission-prompt-tool=stdio",
            "--include-partial-messages",
            "--replay-user-messages",
            "--setting-sources=user,project,local",
        ]
        .map(OsString::from)
        .to_vec();
        args.push(format!("--permission-mode={}", self.mode.cli_name()).into());
        if self.allow_full {
            args.push("--allow-dangerously-skip-permissions".into());
        }
        if let Some(id) = &self.resume {
            args.push(format!("--resume={id}").into());
            if let Some(message) = &self.resume_at {
                args.push("--fork-session".into());
                args.push(format!("--resume-session-at={message}").into());
            }
        }
        if let Some(effort) = &self.effort {
            args.push(format!("--effort={effort}").into());
        }
        if self.chrome {
            args.push("--chrome".into());
        }
        if !self.claimed_mcp.is_empty() {
            let servers: serde_json::Map<String, Value> = self
                .claimed_mcp
                .iter()
                .map(|name| (name.clone(), json!({"type": "sdk", "name": name})))
                .collect();
            args.push("--mcp-config".into());
            args.push(json!({ "mcpServers": servers }).to_string().into());
        }
        if !self.save_transcript {
            args.push("--no-session-persistence".into());
        }
        args
    }
}

#[derive(Debug)]
pub enum Event {
    Message(Incoming),
    /// A line that could not be read. The session continues.
    Damaged(String),
    /// Always the last event.
    Exited {
        code: Option<i32>,
        stderr: String,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("could not start Claude Code: {0}")]
    Start(#[from] io::Error),
    #[error("the session has ended")]
    Ended,
    #[error("Claude Code did not answer '{0}' in time")]
    TimedOut(String),
    #[error("Claude Code refused '{subtype}': {message}")]
    Refused { subtype: String, message: String },
    #[error("too many unanswered requests")]
    Busy,
}

type Reply = oneshot::Sender<Result<Value, String>>;

/// Requests waiting for an answer. `None` once the process has ended.
#[derive(Debug)]
struct Pending(Mutex<Option<HashMap<String, Reply>>>);

impl Pending {
    fn lock(&self) -> MutexGuard<'_, Option<HashMap<String, Reply>>> {
        // The map stays consistent even if a holder panicked.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Removes a request from the list however the wait for it ends, including cancellation.
struct PendingGuard<'a> {
    pending: &'a Pending,
    id: &'a str,
}

impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        if let Some(map) = self.pending.lock().as_mut() {
            map.remove(self.id);
        }
    }
}

enum Write {
    Line(Value),
    Close,
}

/// Controls one running CLI process. Cheap to clone.
#[derive(Debug, Clone)]
pub struct SessionHandle {
    writer: mpsc::Sender<Write>,
    pending: Arc<Pending>,
    next_id: Arc<AtomicU64>,
    job: Arc<Job>,
    ended: watch::Receiver<bool>,
    claimed_mcp: Arc<[String]>,
    suggestions: bool,
}

/// Starts the CLI. The receiver must be read continuously, because a full queue pauses the CLI.
pub fn start(launch: &Launch) -> Result<(SessionHandle, mpsc::Receiver<Event>), SessionError> {
    let mut command = Command::new(&launch.program);
    command
        .args(launch.arguments())
        .current_dir(&launch.folder)
        // Without this the CLI keeps no copies of files, and they could not be restored.
        .env("CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING", "true")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut started = spawn_contained(&mut command)?;
    let missing = || io::Error::other("a standard stream is missing");
    let stdin = started.child.stdin.take().ok_or_else(missing)?;
    let stdout = started.child.stdout.take().ok_or_else(missing)?;
    let stderr = started.child.stderr.take().ok_or_else(missing)?;

    let (writer, lines) = mpsc::channel(WRITE_QUEUE);
    let (events, receiver) = mpsc::channel(EVENT_QUEUE);
    let (ended_sender, ended) = watch::channel(false);
    let pending = Arc::new(Pending(Mutex::new(Some(HashMap::new()))));

    tokio::spawn(write_lines(stdin, lines));
    let reader = tokio::spawn(read_messages(stdout, pending.clone(), events.clone()));
    let errors = tokio::spawn(read_tail(stderr));
    tokio::spawn(watch_exit(started.child, reader, errors, pending.clone(), events, ended_sender));

    let handle = SessionHandle {
        writer,
        pending,
        next_id: Arc::new(AtomicU64::new(1)),
        job: Arc::new(started.job),
        ended,
        claimed_mcp: launch.claimed_mcp.clone().into(),
        suggestions: launch.suggestions,
    };
    Ok((handle, receiver))
}

impl SessionHandle {
    /// The first request of every session. Returns commands, models, account and capabilities.
    pub async fn initialize(&self) -> Result<Value, SessionError> {
        let fields = json!({"hooks": {}, "sdkMcpServers": &*self.claimed_mcp, "promptSuggestions": self.suggestions});
        self.request("initialize", fields, Duration::from_secs(60)).await
    }

    /// Sends a control request and waits for its answer.
    pub async fn request(
        &self,
        subtype: &str,
        fields: Value,
        limit: Duration,
    ) -> Result<Value, SessionError> {
        let id = format!("kk-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        let (reply, answer) = oneshot::channel();
        {
            let mut pending = self.pending.lock();
            let map = pending.as_mut().ok_or(SessionError::Ended)?;
            if map.len() >= MAX_PENDING {
                return Err(SessionError::Busy);
            }
            map.insert(id.clone(), reply);
        }
        let _guard = PendingGuard { pending: &self.pending, id: &id };
        let exchange = async {
            self.write(outgoing::control_request(&id, subtype, fields)).await?;
            answer.await.map_err(|_| SessionError::Ended)
        };
        timeout(limit, exchange)
            .await
            .map_err(|_| SessionError::TimedOut(subtype.to_owned()))??
            .map_err(|message| SessionError::Refused { subtype: subtype.to_owned(), message })
    }

    /// Sends a user message. Its id, a UUID, is needed to take it back or to rewind.
    pub async fn send(&self, id: &str, content: Value) -> Result<(), SessionError> {
        self.write(outgoing::user_message(id, content)).await
    }

    /// Lets a tool call that Claude waits for go on in the background instead. False if there
    /// was nothing to move: it had finished, or already ran in the background.
    pub async fn move_to_background(&self, tool_use_id: &str) -> Result<bool, SessionError> {
        let fields = json!({ "tool_use_id": tool_use_id });
        let answer = self.request("background_tasks", fields, Duration::from_secs(10)).await?;
        Ok(answer.get("backgrounded").and_then(Value::as_bool).unwrap_or(true))
    }

    /// Stops the step under way, so that Claude reads the waiting messages at once: this one and
    /// all others. False if this one was no longer waiting.
    pub async fn send_now(&self, id: &str) -> Result<bool, SessionError> {
        let fields = json!({"send_now": true, "message_uuid": id});
        let answer = self.request("interrupt", fields, Duration::from_secs(10)).await?;
        Ok(answer.get("send_now").and_then(Value::as_str) != Some("nothing_waiting"))
    }

    /// Removes a message that Claude has not read yet. False if it was too late.
    pub async fn take_back(&self, id: &str) -> Result<bool, SessionError> {
        let fields = json!({ "message_uuid": id });
        let answer = self.request("cancel_async_message", fields, Duration::from_secs(10)).await?;
        Ok(answer.get("cancelled").and_then(Value::as_bool) == Some(true))
    }

    /// Restores files to how they were before a message, or only says what would change.
    pub async fn rewind_files(&self, id: &str, only_look: bool) -> Result<Value, SessionError> {
        let fields = json!({"user_message_id": id, "dry_run": only_look});
        self.request("rewind_files", fields, Duration::from_secs(60)).await
    }

    /// Changes settings for this process only.
    pub async fn apply_settings(&self, settings: Value) -> Result<(), SessionError> {
        let fields = json!({ "settings": settings });
        self.request("apply_flag_settings", fields, Duration::from_secs(15)).await.map(drop)
    }

    pub async fn set_thinking(&self, on: bool) -> Result<(), SessionError> {
        let fields = json!({"max_thinking_tokens": if on { Value::Null } else { 0.into() }});
        self.request("set_max_thinking_tokens", fields, Duration::from_secs(15)).await.map(drop)
    }

    pub async fn interrupt(&self) -> Result<(), SessionError> {
        self.request("interrupt", Value::Null, Duration::from_secs(10)).await.map(drop)
    }

    pub async fn set_mode(&self, mode: PermissionMode) -> Result<(), SessionError> {
        let fields = json!({"mode": mode.cli_name()});
        self.request("set_permission_mode", fields, Duration::from_secs(10)).await.map(drop)
    }

    /// Answers a tool approval.
    pub async fn decide(&self, request_id: &str, decision: &Decision) -> Result<(), SessionError> {
        let response = match decision {
            Decision::Allow { updated_input, updated_permissions } => json!({
                "behavior": "allow",
                "updatedInput": updated_input,
                "updatedPermissions": updated_permissions,
            }),
            Decision::Deny { message } => json!({"behavior": "deny", "message": message}),
        };
        self.write(outgoing::success(request_id, response)).await
    }

    pub async fn answer_mcp(&self, request_id: &str, message: Value) -> Result<(), SessionError> {
        self.write(outgoing::success(request_id, json!({ "mcp_response": message }))).await
    }

    /// Answers a request from the CLI that the host cannot serve.
    pub async fn refuse(&self, request_id: &str, reason: &str) -> Result<(), SessionError> {
        self.write(outgoing::error(request_id, reason)).await
    }

    async fn write(&self, line: Value) -> Result<(), SessionError> {
        self.writer.send(Write::Line(line)).await.map_err(|_| SessionError::Ended)
    }

    /// Memory and process count of the CLI and everything it started.
    pub fn stats(&self) -> io::Result<JobStats> {
        self.job.stats()
    }

    /// Ends the session cleanly, or by force after a grace period. Returns once it has ended.
    pub async fn close(&self) -> Result<(), SessionError> {
        let mut ended = self.ended.clone();
        let clean = async {
            // An error means the writer is gone, so the process is already ending.
            let _ = self.writer.send(Write::Close).await;
            let _ = ended.wait_for(|done| *done).await;
        };
        if timeout(CLOSE_GRACE, clean).await.is_err() {
            return self.kill().await;
        }
        // Processes the CLI left behind, such as MCP servers, end with it.
        self.job.terminate()?;
        Ok(())
    }

    /// Ends the whole process tree now.
    pub async fn kill(&self) -> Result<(), SessionError> {
        self.job.terminate()?;
        let mut ended = self.ended.clone();
        timeout(CLOSE_GRACE, ended.wait_for(|done| *done))
            .await
            .map_err(|_| SessionError::TimedOut("end".into()))?
            .map(drop)
            .or(Ok(()))
    }
}

async fn write_lines(mut stdin: ChildStdin, mut lines: mpsc::Receiver<Write>) {
    while let Some(Write::Line(line)) = lines.recv().await {
        let mut bytes = line.to_string().into_bytes();
        bytes.push(b'\n');
        if let Err(error) = stdin.write_all(&bytes).await {
            tracing::debug!(%error, "CLI stopped reading");
            return;
        }
    }
    // Leaving drops stdin, which asks the CLI to finish.
}

async fn read_messages(stdout: ChildStdout, pending: Arc<Pending>, events: mpsc::Sender<Event>) {
    let mut reader = BufReader::with_capacity(64 * 1024, stdout);
    loop {
        let event = match read_line(&mut reader, MAX_LINE_BYTES).await {
            Ok(None) => return,
            Ok(Some(Line::Text(line))) if line.is_empty() => continue,
            Ok(Some(Line::TooLong)) => Event::Damaged("a message was too large to read".into()),
            Ok(Some(Line::Text(line))) => match parse_line(&line) {
                Ok(Incoming::ControlResponse { id, result }) => {
                    let reply = pending.lock().as_mut().and_then(|map| map.remove(&id));
                    match reply {
                        Some(reply) => drop(reply.send(result)),
                        None => tracing::debug!(id, "late or unknown answer"),
                    }
                    continue;
                }
                Ok(message) => Event::Message(message),
                Err(error) => Event::Damaged(error.to_string()),
            },
            Err(error) => {
                tracing::debug!(%error, "reading from the CLI failed");
                return;
            }
        };
        // With no receiver left, keep draining so that the CLI is never blocked by us.
        let _ = events.send(event).await;
    }
}

/// Reads to the end and keeps the last part, for crash reports.
async fn read_tail(mut stderr: ChildStderr) -> Vec<u8> {
    let mut tail = Vec::new();
    let mut chunk = [0; 4096];
    while let Ok(count @ 1..) = stderr.read(&mut chunk).await {
        tail.extend_from_slice(chunk.get(..count).unwrap_or_default());
        // Trim rarely, so that long output does not move the buffer on every read.
        if tail.len() > 2 * STDERR_TAIL {
            tail.drain(..tail.len() - STDERR_TAIL);
        }
    }
    tail.drain(..tail.len().saturating_sub(STDERR_TAIL));
    tail
}

async fn watch_exit(
    mut child: Child,
    mut reader: tokio::task::JoinHandle<()>,
    mut errors: tokio::task::JoinHandle<Vec<u8>>,
    pending: Arc<Pending>,
    events: mpsc::Sender<Event>,
    ended: watch::Sender<bool>,
) {
    let code = child.wait().await.ok().and_then(|status| status.code());
    // Let buffered output arrive. A grandchild may hold the pipes open, so do not wait forever.
    if timeout(Duration::from_secs(2), &mut reader).await.is_err() {
        reader.abort();
    }
    let stderr = match timeout(Duration::from_secs(1), &mut errors).await {
        Ok(tail) => String::from_utf8_lossy(&tail.unwrap_or_default()).into_owned(),
        Err(_) => {
            errors.abort();
            String::new()
        }
    };
    // Dropping the reply channels wakes every waiting request with `Ended`.
    pending.lock().take();
    ended.send_replace(true);
    let _ = events.send(Event::Exited { code, stderr }).await;
}
