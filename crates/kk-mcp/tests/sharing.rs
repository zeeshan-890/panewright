#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kk_mcp::{Connection, Pool, ServerSpec};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::{sleep, timeout};

struct Setup {
    folder: PathBuf,
    spec: ServerSpec,
}

impl Setup {
    fn new(name: &str) -> Self {
        let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let log = folder.join("log.txt").to_string_lossy().into_owned();
        let spec = ServerSpec {
            command: env!("CARGO_BIN_EXE_fake-mcp").into(),
            args: Vec::new(),
            env: [("FAKE_LOG".to_owned(), log)].into(),
            folder: folder.clone(),
            owner: String::new(),
        };
        Self { folder, spec }
    }

    fn pool(&self) -> Pool {
        Pool::new(self.folder.join("cache"))
    }

    fn logged(&self, word: &str) -> usize {
        let text = std::fs::read_to_string(self.folder.join("log.txt")).unwrap_or_default();
        text.lines().filter(|line| *line == word).count()
    }
}

fn request(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

fn call(id: u64, arguments: Value) -> Value {
    request(id, "tools/call", json!({"name": "echo", "arguments": arguments}))
}

async fn open(connection: &Connection) -> Value {
    connection.handle(request(0, "initialize", json!({}))).await.unwrap();
    connection.handle(request(1, "tools/list", json!({}))).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn ten_sessions_share_one_process_without_mixing_answers() {
    let setup = Setup::new("ten");
    let pool = setup.pool();
    let mut tasks = Vec::new();
    for session in 0..10u64 {
        let (outbox, mut inbox) = mpsc::channel(256);
        let connection = Arc::new(pool.connect(&setup.spec, outbox));
        tasks.push(tokio::spawn(async move {
            open(&connection).await;
            let mut calls = Vec::new();
            for number in 0..30u64 {
                let connection = connection.clone();
                calls.push(tokio::spawn(async move {
                    // All sessions use the same ids and progress tokens on purpose.
                    let wait = (session * 7 + number * 3) % 20;
                    let arguments = json!({"session": session, "number": number, "wait": wait});
                    let mut message = call(number, arguments.clone());
                    message["params"]["_meta"] = json!({"progressToken": number});
                    let answer = connection.handle(message).await.unwrap();
                    assert_eq!(answer["id"], number);
                    assert_eq!(answer["result"]["echo"], arguments);
                }));
            }
            for call in calls {
                call.await.unwrap();
            }
            let mut progress = 0;
            while let Ok(message) = inbox.try_recv() {
                if message["method"] == "notifications/progress" {
                    let params = &message["params"];
                    assert_eq!(params["echo"]["session"], session, "progress went astray");
                    assert_eq!(params["echo"]["number"], params["progressToken"]);
                    progress += 1;
                }
            }
            assert!(progress > 0);
        }));
    }
    for task in tasks {
        timeout(Duration::from_secs(60), task).await.unwrap().unwrap();
    }
    assert_eq!(setup.logged("start"), 1);
}

#[tokio::test]
async fn a_known_server_starts_only_when_a_tool_is_used() {
    let setup = Setup::new("lazy");
    let first = setup.pool();
    open(&first.connect(&setup.spec, mpsc::channel(8).0)).await;
    assert_eq!(setup.logged("start"), 1);
    sleep(Duration::from_millis(300)).await; // the list is saved in the background
    drop(first);

    let pool = setup.pool();
    let connection = pool.connect(&setup.spec, mpsc::channel(8).0);
    // The introduction is not on disk unless the list was, so both must come from the cache.
    assert_eq!(open(&connection).await["result"]["tools"][0]["name"], "echo");
    assert_eq!(setup.logged("start"), 1, "listing tools started the server");
    connection.handle(call(5, json!({}))).await.unwrap();
    assert_eq!(setup.logged("start"), 2);
}

#[tokio::test]
async fn a_changed_tool_list_is_announced() {
    let mut setup = Setup::new("changed");
    let pool = setup.pool();
    setup.spec.env.insert("FAKE_TOOL".into(), "old".into());
    open(&pool.connect(&setup.spec, mpsc::channel(8).0)).await;
    sleep(Duration::from_millis(300)).await;

    // Same command and variable names, so it finds the old server's cache.
    setup.spec.env.insert("FAKE_TOOL".into(), "new".into());
    let (outbox, mut inbox) = mpsc::channel(8);
    let connection = setup.pool().connect(&setup.spec, outbox);
    assert_eq!(open(&connection).await["result"]["tools"][0]["name"], "old");
    connection.handle(call(2, json!({}))).await.unwrap();
    let notice = timeout(Duration::from_secs(5), inbox.recv()).await.unwrap().unwrap();
    assert_eq!(notice["method"], "notifications/tools/list_changed");
    let tools = connection.handle(request(3, "tools/list", json!({}))).await.unwrap();
    assert_eq!(tools["result"]["tools"][0]["name"], "new");
}

#[tokio::test]
async fn a_crash_fails_the_call_and_the_next_call_restarts() {
    let setup = Setup::new("crash");
    let pool = setup.pool();
    let connection = pool.connect(&setup.spec, mpsc::channel(8).0);
    let answer = connection.handle(call(1, json!({"crash": true}))).await.unwrap();
    assert_eq!(answer["id"], 1);
    assert!(answer["error"]["message"].is_string());
    let answer = connection.handle(call(2, json!({"ok": 1}))).await.unwrap();
    assert_eq!(answer["result"]["echo"]["ok"], 1);

    // A server that keeps crashing is not restarted forever.
    for number in 3..9 {
        connection.handle(call(number, json!({"crash": true}))).await.unwrap();
    }
    assert!(setup.logged("start") <= 3);
}

#[tokio::test]
async fn abandoned_calls_are_cancelled_and_idle_servers_stop() {
    let setup = Setup::new("idle");
    let pool = setup.pool();
    let connection = pool.connect(&setup.spec, mpsc::channel(8).0);
    open(&connection).await;
    let slow = connection.handle(call(1, json!({"wait": 3000})));
    assert!(timeout(Duration::from_millis(300), slow).await.is_err());
    sleep(Duration::from_millis(300)).await;
    assert_eq!(setup.logged("cancelled"), 1);

    let status = pool.status().await;
    assert!(status[0].running && status[0].private_bytes > 0 && status[0].clients == 1);
    pool.stop_idle(Duration::from_secs(60)).await;
    assert!(pool.status().await[0].running, "stopped too early");
    pool.stop_idle(Duration::ZERO).await;
    assert!(!pool.status().await[0].running);
    let answer = connection.handle(call(2, json!({"back": 1}))).await.unwrap();
    assert_eq!(answer["result"]["echo"]["back"], 1);
}
