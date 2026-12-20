//! A small MCP server for tests. Writes one line to the file in `FAKE_LOG` each time it starts
//! and for each cancellation it receives. `FAKE_TOOL` sets the name of its only tool.

use std::io::{BufRead, Write};
use std::time::Duration;

use serde_json::{Value, json};

fn say(value: &Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{value}");
    let _ = out.flush();
}

fn log(text: &str) {
    if let Some(path) = std::env::var_os("FAKE_LOG")
        && let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path)
    {
        let _ = writeln!(file, "{text}");
    }
}

fn main() {
    log("start");
    println!("servers sometimes print plain text");
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
        let method = message.get("method").and_then(Value::as_str).unwrap_or_default().to_owned();
        if method == "notifications/cancelled" {
            log("cancelled");
        }
        let Some(id) = message.get("id").cloned() else { continue };
        // Every request gets its own thread, so answers come back out of order.
        std::thread::spawn(move || {
            let result = match method.as_str() {
                "initialize" => json!({"protocolVersion": "2025-06-18",
                    "capabilities": {"tools": {"listChanged": true}},
                    "serverInfo": {"name": "fake", "version": "1"}}),
                "tools/list" => {
                    let name = std::env::var("FAKE_TOOL").unwrap_or_else(|_| "echo".into());
                    json!({"tools": [{"name": name, "inputSchema": {"type": "object"}}]})
                }
                _ => {
                    let input = message.pointer("/params/arguments").cloned().unwrap_or_default();
                    if input.get("crash").is_some() {
                        std::process::exit(1);
                    }
                    if let Some(token) = message.pointer("/params/_meta/progressToken") {
                        say(&json!({"jsonrpc": "2.0", "method": "notifications/progress",
                            "params": {"progressToken": token, "progress": 1, "echo": input}}));
                    }
                    let wait = input.get("wait").and_then(Value::as_u64).unwrap_or(0);
                    std::thread::sleep(Duration::from_millis(wait));
                    json!({ "echo": input })
                }
            };
            say(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
        });
    }
}
