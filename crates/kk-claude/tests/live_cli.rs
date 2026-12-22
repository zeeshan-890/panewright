//! Contract test against the real CLI. Sends control requests only, so it uses no plan limits.
//! Run with: cargo test -p kk-claude --test live_cli -- --ignored --nocapture

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::time::Duration;

use kk_claude::{Event, Launch, PermissionMode, locate, start};
use kk_proto::{HostRequest, Incoming};
use serde_json::{Value, json};

fn server_names(status: &Value, keep: impl Fn(&Value) -> bool) -> Vec<String> {
    let servers = status["mcpServers"].as_array().expect("mcpServers");
    servers.iter().filter(|s| keep(s)).map(|s| s["name"].as_str().unwrap().to_owned()).collect()
}

async fn status_with(claimed_mcp: Vec<String>) -> (Value, kk_platform::JobStats) {
    let cli = locate(None).await.expect("CLI");
    let launch = Launch {
        program: cli.path,
        folder: env!("CARGO_MANIFEST_DIR").into(),
        mode: PermissionMode::Ask,
        allow_full: false,
        resume: None,
        resume_at: None,
        effort: None,
        chrome: false,
        claimed_mcp,
        suggestions: false,
        save_transcript: false,
    };
    let (session, mut events) = start(&launch).expect("start");
    let server = session.clone();
    // Plays a minimal MCP server for every claimed name.
    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            let Event::Message(Incoming::ControlRequest { id, request }) = event else { continue };
            let HostRequest::Mcp { message, .. } = request else {
                let _ = server.refuse(&id, "not supported in this test").await;
                continue;
            };
            let result = match message["method"].as_str() {
                Some("initialize") => json!({
                    "protocolVersion": message["params"]["protocolVersion"],
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "test", "version": "1"},
                }),
                Some("tools/list") => json!({"tools": []}),
                _ => json!({}),
            };
            let answer = json!({"jsonrpc": "2.0", "id": message["id"], "result": result});
            let _ = server.answer_mcp(&id, answer).await;
        }
    });
    let answer = session.initialize().await.expect("initialize");
    assert!(answer["work_in_flight"]["background_tasks"].is_u64(), "hibernation needs this");
    assert!(answer["commands"].is_array() && answer["models"].is_array());
    tokio::time::sleep(Duration::from_secs(9)).await;
    let status = session
        .request("mcp_status", Value::Null, Duration::from_secs(20))
        .await
        .expect("mcp_status");
    let stats = session.stats().expect("stats");
    session.close().await.expect("close");
    (status, stats)
}

#[tokio::test]
#[ignore = "starts the real Claude Code CLI"]
async fn claiming_mcp_servers_saves_memory_and_keeps_connectors() {
    let (before, plain) = status_with(Vec::new()).await;
    let local = server_names(&before, |s| s["transport"] == "stdio");
    // Claiming a server can reveal a plugin's duplicate that the CLI had hidden, so repeat
    // until nothing new appears.
    let mut claims = local.clone();
    let (after, claimed) = loop {
        let (status, stats) = status_with(claims.clone()).await;
        let revealed = server_names(&status, |s| s["transport"] == "stdio");
        if revealed.is_empty() || claims.len() > local.len() + 3 {
            break (status, stats);
        }
        println!("revealed: {revealed:?}");
        claims.extend(revealed);
    };

    println!("plain:   {} MB in {} processes", plain.private_bytes >> 20, plain.processes);
    println!("claimed: {} MB in {} processes", claimed.private_bytes >> 20, claimed.processes);
    println!("claimed servers: {}", claims.len());

    let is_connector = |s: &Value| s["scope"] == "claudeai";
    assert_eq!(server_names(&before, is_connector), server_names(&after, is_connector));
    let missed = server_names(&after, |s| s["transport"] == "stdio");
    assert!(missed.is_empty(), "the CLI still started: {missed:?}");
    if !local.is_empty() {
        assert!(claimed.private_bytes < plain.private_bytes);
    }
}
