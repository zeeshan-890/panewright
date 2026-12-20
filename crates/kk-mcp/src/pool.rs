use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, Semaphore, mpsc};
use tokio::time::timeout;

use crate::ServerSpec;
use crate::process::{Notice, Process};

const START_LIMIT: Duration = Duration::from_secs(90); // the first `npx` run downloads packages
const CALL_LIMIT: Duration = Duration::from_secs(60 * 60);
const CALLS_PER_CLIENT: usize = 4;
const MAX_STARTS: usize = 3;
const START_WINDOW: Duration = Duration::from_secs(60);
const PROTOCOL: &str = "2025-06-18";
const LISTS: [&str; 4] =
    ["tools/list", "prompts/list", "resources/list", "resources/templates/list"];

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// All shared servers. One per host process.
pub struct Pool {
    cache_folder: PathBuf,
    servers: Mutex<BTreeMap<ServerSpec, Arc<Server>>>,
    next_client: AtomicU64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerStatus {
    pub command: String,
    pub running: bool,
    pub clients: usize,
    pub private_bytes: u64,
}

impl Pool {
    pub fn new(cache_folder: PathBuf) -> Self {
        Self { cache_folder, servers: Mutex::default(), next_client: AtomicU64::new(1) }
    }

    /// Connects a session to a server without starting it. Messages the server sends on its own
    /// arrive on `outbox`.
    pub fn connect(&self, spec: &ServerSpec, outbox: mpsc::Sender<Value>) -> Connection {
        let client = self.next_client.fetch_add(1, Ordering::Relaxed);
        let server = lock(&self.servers)
            .entry(spec.clone())
            .or_insert_with(|| Server::new(spec.clone(), &self.cache_folder))
            .clone();
        lock(&server.clients).insert(client, outbox);
        Connection { server, client, calls: Semaphore::new(CALLS_PER_CLIENT) }
    }

    /// Stops servers that no session has used for `idle`. Called regularly by the host.
    pub async fn stop_idle(&self, idle: Duration) {
        let servers: Vec<_> = lock(&self.servers).values().cloned().collect();
        for server in servers {
            server.stop_if_idle(idle).await;
        }
        lock(&self.servers).retain(|_, server| {
            server.process.try_lock().map_or(true, |process| process.is_some())
                || !lock(&server.clients).is_empty()
        });
    }

    pub async fn status(&self) -> Vec<ServerStatus> {
        let servers: Vec<_> = lock(&self.servers).values().cloned().collect();
        let mut result = Vec::new();
        for server in servers {
            let process = server.process.lock().await.clone().filter(|p| p.is_running());
            result.push(ServerStatus {
                command: server.spec.command.clone(),
                running: process.is_some(),
                clients: lock(&server.clients).len(),
                private_bytes: process.map_or(0, |process| process.private_bytes()),
            });
        }
        result
    }
}

/// One session's private view of a shared server. Dropping it cancels its running calls,
/// because their futures borrow it.
pub struct Connection {
    server: Arc<Server>,
    client: u64,
    calls: Semaphore,
}

impl Drop for Connection {
    fn drop(&mut self) {
        lock(&self.server.clients).remove(&self.client);
    }
}

impl Connection {
    /// Handles one message from the session. Returns the answer, or `None` for a notification.
    /// Failures become MCP errors, which Claude sees as a failed tool call.
    pub async fn handle(&self, message: Value) -> Option<Value> {
        let method = message.get("method")?.as_str()?.to_owned();
        let Some(id) = message.get("id").cloned() else {
            if method == "notifications/cancelled" {
                self.cancel(&message).await;
            }
            return None;
        };
        let result = match method.as_str() {
            "ping" => Ok(json!({})),
            "initialize" => self.server.introduction().await,
            _ => return Some(self.forward(&method, id, message).await),
        };
        Some(match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(reason) => failure(id, &reason),
        })
    }

    async fn forward(&self, method: &str, id: Value, message: Value) -> Value {
        let first_page = message.pointer("/params/cursor").is_none_or(Value::is_null);
        let is_list = first_page && LISTS.contains(&method);
        if is_list && let Some(result) = lock(&self.server.cache).lists.get(method) {
            return json!({"jsonrpc": "2.0", "id": id, "result": result});
        }
        let Ok(_permit) = self.calls.acquire().await else {
            return failure(id, "the connection is closed");
        };
        let process = match self.server.running().await {
            Ok(process) => process,
            Err(reason) => return failure(id, &reason),
        };
        let answer = timeout(CALL_LIMIT, process.call(self.client, message)).await;
        self.server.touch();
        match answer {
            Ok(Some(answer)) => {
                if is_list {
                    self.server.remember(method, &answer);
                }
                answer
            }
            Ok(None) => failure(id, "the MCP server stopped unexpectedly"),
            Err(_) => failure(id, "the MCP server did not answer in time"),
        }
    }

    async fn cancel(&self, message: &Value) {
        let process = self.server.process.lock().await.clone();
        if let (Some(process), Some(id)) = (process, message.pointer("/params/requestId")) {
            let reason = message.pointer("/params/reason").cloned();
            process.cancel(self.client, id, reason).await;
        }
    }
}

fn failure(id: Value, reason: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": reason}})
}

/// What a server said about itself last time, so sessions can start without starting it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Cache {
    introduction: Option<Value>,
    #[serde(default)]
    lists: BTreeMap<String, Value>,
}

struct Server {
    spec: ServerSpec,
    cache_file: PathBuf,
    cache: Mutex<Cache>,
    clients: Mutex<HashMap<u64, mpsc::Sender<Value>>>,
    process: AsyncMutex<Option<Arc<Process>>>,
    starts: Mutex<VecDeque<Instant>>,
    last_used: Mutex<Instant>,
    this: Weak<Server>,
}

impl Server {
    fn new(spec: ServerSpec, cache_folder: &Path) -> Arc<Self> {
        // The file name must not reveal variable values, so only their names are included.
        let mut hasher = DefaultHasher::new();
        (&spec.command, &spec.args, &spec.folder).hash(&mut hasher);
        spec.env.keys().for_each(|key| key.hash(&mut hasher));
        let cache_file = cache_folder.join(format!("{:016x}.json", hasher.finish()));
        let cache = std::fs::read(&cache_file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Arc::new_cyclic(|this| Self {
            spec,
            cache_file,
            cache: Mutex::new(cache),
            clients: Mutex::default(),
            process: AsyncMutex::default(),
            starts: Mutex::default(),
            last_used: Mutex::new(Instant::now()),
            this: this.clone(),
        })
    }

    fn touch(&self) {
        *lock(&self.last_used) = Instant::now();
    }

    async fn introduction(&self) -> Result<Value, String> {
        if let Some(known) = lock(&self.cache).introduction.clone() {
            return Ok(known);
        }
        self.running().await?;
        lock(&self.cache).introduction.clone().ok_or_else(|| "the server gave no details".into())
    }

    /// Returns the process, starting it if needed. Simultaneous callers share one start.
    async fn running(&self) -> Result<Arc<Process>, String> {
        self.touch();
        let mut slot = self.process.lock().await;
        if let Some(process) = slot.as_ref().filter(|process| process.is_running()) {
            return Ok(process.clone());
        }
        self.allow_start()?;
        let (notices, inbox) = mpsc::channel(64);
        let process = Process::start(&self.spec, notices)
            .map_err(|error| format!("could not start '{}': {error}", self.spec.command))?;
        let process = Arc::new(process);
        let greeting = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
            "protocolVersion": PROTOCOL,
            "capabilities": {},
            "clientInfo": {"name": "karkhana", "version": env!("CARGO_PKG_VERSION")},
        }});
        let answer = timeout(START_LIMIT, process.call(0, greeting))
            .await
            .map_err(|_| format!("'{}' did not start in time", self.spec.command))?
            .ok_or_else(|| format!("'{}' stopped while starting", self.spec.command))?;
        let Some(introduction) = answer.get("result").cloned() else {
            return Err(format!("'{}' refused the connection", self.spec.command));
        };
        process.notify(json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await;
        lock(&self.cache).introduction = Some(introduction);
        tokio::spawn(deliver(self.this.clone(), inbox));
        tokio::spawn(refresh(self.this.clone(), Arc::downgrade(&process)));
        *slot = Some(process.clone());
        Ok(process)
    }

    /// Stops a server that keeps crashing from being started in a loop.
    fn allow_start(&self) -> Result<(), String> {
        let mut starts = lock(&self.starts);
        starts.retain(|start| start.elapsed() < START_WINDOW);
        if starts.len() >= MAX_STARTS {
            return Err(format!("'{}' keeps stopping; wait a minute", self.spec.command));
        }
        starts.push_back(Instant::now());
        Ok(())
    }

    async fn stop_if_idle(&self, idle: Duration) {
        let mut slot = self.process.lock().await;
        let busy = slot.as_ref().is_some_and(|p| p.is_running() && p.active_calls() > 0);
        if !busy && lock(&self.last_used).elapsed() >= idle {
            // Dropping the process closes its job, which ends the whole tree.
            slot.take();
        }
    }

    /// Stores a complete first page. Returns whether it differs from what was known.
    fn remember(&self, method: &str, answer: &Value) -> bool {
        let Some(result) = answer.get("result") else { return false };
        if result.get("nextCursor").is_some_and(|cursor| !cursor.is_null()) {
            return false;
        }
        let snapshot = {
            let mut cache = lock(&self.cache);
            let old = cache.lists.insert(method.to_owned(), result.clone());
            if old.as_ref() == Some(result) {
                return false;
            }
            cache.clone()
        };
        let file = self.cache_file.clone();
        tokio::task::spawn_blocking(move || {
            if let Err(error) = save(&file, &snapshot) {
                tracing::warn!(%error, "could not save the MCP tool list");
            }
        });
        true
    }

    async fn tell_everyone(&self, message: Value) {
        let clients: Vec<_> = lock(&self.clients).values().cloned().collect();
        for client in clients {
            // One stuck session must not hold up the others.
            let _ = timeout(Duration::from_secs(5), client.send(message.clone())).await;
        }
    }
}

fn save(file: &Path, cache: &Cache) -> std::io::Result<()> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let temporary = file.with_extension("tmp");
    std::fs::write(&temporary, serde_json::to_vec(cache)?)?;
    std::fs::rename(temporary, file)
}

async fn deliver(server: Weak<Server>, mut inbox: mpsc::Receiver<Notice>) {
    while let Some(notice) = inbox.recv().await {
        let Some(server) = server.upgrade() else { return };
        match notice {
            Notice::Client(client, message) => {
                let outbox = lock(&server.clients).get(&client).cloned();
                if let Some(outbox) = outbox {
                    let _ = outbox.try_send(message);
                }
            }
            Notice::Everyone(message) => {
                let method = message.get("method").and_then(Value::as_str).unwrap_or_default();
                let group = method.trim_start_matches("notifications/").split('/').next();
                let group = group.unwrap_or_default().to_owned();
                // Forget the old list first, so that sessions asking again get the new one.
                lock(&server.cache).lists.retain(|list, _| !list.starts_with(&group));
                server.tell_everyone(message).await;
            }
        }
    }
}

/// After a start, checks the remembered lists against the real ones.
async fn refresh(server: Weak<Server>, process: Weak<Process>) {
    let known: Vec<String> = match server.upgrade() {
        Some(server) => lock(&server.cache).lists.keys().cloned().collect(),
        None => return,
    };
    for method in known {
        let (Some(server), Some(process)) = (server.upgrade(), process.upgrade()) else { return };
        let request = json!({"jsonrpc": "2.0", "id": 0, "method": method, "params": {}});
        let answer = timeout(START_LIMIT, process.call(0, request)).await;
        if let Ok(Some(answer)) = answer
            && server.remember(&method, &answer)
        {
            let group = method.split('/').next().unwrap_or_default();
            let method = format!("notifications/{group}/list_changed");
            server.tell_everyone(json!({"jsonrpc": "2.0", "method": method})).await;
        }
    }
}
