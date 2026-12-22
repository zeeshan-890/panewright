//! The user's real MCP servers, served by the pool to several real CLI sessions at once.
//! Sends control requests only, so it uses no plan limits. Run with:
//! cargo test -p kk-mcp --test live_pool -- --ignored --nocapture

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kk_claude::{Event, Launch, PermissionMode, SessionHandle, locate, start};
use kk_mcp::{Connection, Discovered, McpConfig, Pool, ServerSpec, discover};
use kk_proto::{HostRequest, Incoming};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::{sleep, timeout};

const SESSIONS: usize = 3;

fn folder() -> PathBuf {
    env!("CARGO_MANIFEST_DIR").into()
}

fn home() -> PathBuf {
    std::env::var_os("USERPROFILE").unwrap().into()
}

async fn open(
    program: PathBuf,
    pool: &Pool,
    claims: &HashMap<String, ServerSpec>,
) -> SessionHandle {
    let launch = Launch {
        program,
        folder: folder(),
        mode: PermissionMode::Ask,
        allow_full: false,
        resume: None,
        resume_at: None,
        effort: None,
        chrome: false,
        claimed_mcp: claims.keys().cloned().collect(),
        suggestions: false,
        save_transcript: false,
    };
    let (session, mut events) = start(&launch).unwrap();
    let connections: HashMap<String, Arc<Connection>> = claims
        .iter()
        .map(|(name, spec)| (name.clone(), Arc::new(pool.connect(spec, mpsc::channel(64).0))))
        .collect();
    let answers = session.clone();
    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            let Event::Message(Incoming::ControlRequest { id, request }) = event else { continue };
            let HostRequest::Mcp { server, message } = request else { continue };
            let (connection, answers) = (connections[&server].clone(), answers.clone());
            tokio::spawn(async move {
                // Notifications need an answer too.
                let empty = json!({"jsonrpc": "2.0", "id": 0, "result": {}});
                let answer = connection.handle(message).await.unwrap_or(empty);
                let _ = answers.answer_mcp(&id, answer).await;
            });
        }
    });
    session.initialize().await.unwrap();
    session
}

async fn status(session: &SessionHandle) -> Value {
    session.request("mcp_status", Value::Null, Duration::from_secs(20)).await.unwrap()
}

/// Waits until every claimed server has settled. Returns its state and number of tools.
async fn settled(
    session: &SessionHandle,
    claims: &HashMap<String, ServerSpec>,
) -> BTreeMap<String, (String, usize)> {
    let mut states = BTreeMap::new();
    for _ in 0..60 {
        let answer = status(session).await;
        states = answer["mcpServers"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|server| claims.contains_key(server["name"].as_str().unwrap()))
            .map(|server| {
                let tools = server["tools"].as_array().map_or(0, Vec::len);
                let state = server["status"].as_str().unwrap().to_owned();
                (server["name"].as_str().unwrap().to_owned(), (state, tools))
            })
            .collect();
        // Claimed servers are missing from the list for a moment after the start.
        let complete = states.len() == claims.len();
        if complete && states.values().all(|(state, _)| state != "pending") {
            break;
        }
        sleep(Duration::from_secs(1)).await;
    }
    states
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "starts the real CLI and the user's MCP servers"]
async fn real_servers_are_shared_by_real_sessions() {
    let cli = locate(None).await.unwrap();
    let cache = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("live-cache");
    let _ = std::fs::remove_dir_all(&cache);

    // Learn the servers, repeating because a claim can reveal a hidden duplicate.
    let mut claims = HashMap::new();
    for _ in 0..4 {
        let session = open(cli.path.clone(), &Pool::new(cache.clone()), &claims).await;
        let Discovered { servers, native } = {
            let config = McpConfig::read(&home(), &folder());
            discover(&status(&session).await, &config, &home(), &folder())
        };
        session.close().await.unwrap();
        assert!(native.is_empty(), "configuration not found for {native:?}");
        if servers.is_empty() {
            break;
        }
        claims.extend(servers);
    }
    println!("claimed: {:?}", claims.keys().collect::<Vec<_>>());

    for round in ["first run, no cache", "second run, cached"] {
        let pool = Pool::new(cache.clone());
        let mut sessions = Vec::new();
        for _ in 0..SESSIONS {
            sessions.push(open(cli.path.clone(), &pool, &claims).await);
        }
        let mut memory = 0;
        for session in &sessions {
            let states = settled(session, &claims).await;
            assert_eq!(states.len(), claims.len(), "not all servers are listed");
            for (name, (state, tools)) in states {
                println!("  {name}: {state}, {tools} tools");
                assert_eq!(state, "connected", "{name}");
                assert!(tools > 0, "{name} has no tools");
            }
            memory += session.stats().unwrap().private_bytes;
        }
        let shared = pool.status().await;
        let running = shared.iter().filter(|server| server.running).count();
        let shared_memory: u64 = shared.iter().map(|server| server.private_bytes).sum();
        println!(
            "{round}: {SESSIONS} sessions {} MB + {running} shared servers {} MB",
            memory >> 20,
            shared_memory >> 20
        );
        for session in &sessions {
            timeout(Duration::from_secs(15), session.close()).await.unwrap().unwrap();
        }
        sleep(Duration::from_millis(500)).await;
    }
}
