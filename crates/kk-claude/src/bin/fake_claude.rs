//! Stand-in for `claude.exe` in tests. The folder name it is started in selects the behaviour.

use std::collections::VecDeque;
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};

fn say(value: &Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{value}");
    let _ = out.flush();
}

const CONVERSATION: &str = "00000000-0000-4000-8000-000000000001";

/// A small conversation, chosen by the words in the message.
fn converse(message: &Value) {
    let text = message.pointer("/message/content/0/text").and_then(Value::as_str);
    let text = text.unwrap_or_default();
    let event = |event: Value| {
        say(&json!({"type": "stream_event", "session_id": CONVERSATION, "event": event}));
    };
    let done = |text: &str| {
        say(&json!({"type": "result", "session_id": CONVERSATION, "result": text}));
    };
    // `desktop click {"x": 1, "y": 2}` uses a tool of an MCP server that the app runs.
    let words: Vec<&str> = text.splitn(3, ' ').collect();
    if let [server @ ("desktop" | "notes"), tool, input @ ..] = words.as_slice() {
        let input = input.first().copied().unwrap_or("{}");
        let input: Value = serde_json::from_str(input).unwrap_or_default();
        return say(&json!({"type": "control_request", "request_id": "pc", "request": {
            "subtype": "mcp_message", "server_name": server, "message": {"jsonrpc": "2.0", "id": 7,
            "method": "tools/call", "params": {"name": tool, "arguments": input}}}}));
    }
    match text {
        "die" => std::process::exit(9),
        "tour" => {
            tour();
            done("Everything is in place. Two tests were added.");
        }
        "question" => ask(
            "AskUserQuestion",
            json!({"questions": [
            {"question": "Which database should the app use?", "header": "Database", "multiSelect": false,
             "options": [{"label": "SQLite", "description": "One file, nothing to install"},
                {"label": "PostgreSQL", "description": "Better for several users"}]},
            {"question": "Which checks should run?", "header": "Checks", "multiSelect": true,
             "options": [{"label": "Lint", "description": ""}, {"label": "Tests", "description": ""}]}]}),
        ),
        "plan" => ask(
            "ExitPlanMode",
            json!({"plan":
            "## Plan\n\n1. Move the parser to its own file\n2. Add tests for `empty` input\n\nNothing else changes."}),
        ),
        // Changes `demo.ts` in the project like the Edit tool, and creates `new.ts`.
        "edit" => {
            let folder = std::env::current_dir().unwrap_or_default();
            let path = folder.join("demo.ts");
            let before = std::fs::read_to_string(&path).unwrap_or_default();
            let line = |(at, line): (usize, &str)| match at {
                1 => "export const second = \"changed by Claude\";\n".to_owned(),
                15 => format!("// added by Claude\n{line}"),
                18 => String::new(),
                _ => line.to_owned(),
            };
            let after: String = before.split_inclusive('\n').enumerate().map(line).collect();
            let new = folder.join("new.ts");
            let _ = std::fs::write(&path, &after);
            let _ = std::fs::write(&new, "export const fresh = true;\n");
            let changed = |path: &std::path::Path, original: Value| {
                say(&json!({"type": "user", "session_id": CONVERSATION,
                    "message": {"content": [{"type": "tool_result", "tool_use_id": "x", "content": "ok"}]},
                    "tool_use_result": {"filePath": path, "originalFile": original}}));
            };
            changed(&path, json!(before));
            changed(&new, Value::Null);
            done("Two files changed.");
        }
        // Answers with the options it was started with.
        "options" => {
            let options = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
            say(&json!({"type": "assistant", "session_id": CONVERSATION,
                "message": {"content": [{"type": "text", "text": options}]}}));
            done(&options);
        }
        "hang" => event(json!({"type": "message_start"})),
        "ask" => {
            say(&json!({"type": "assistant", "session_id": CONVERSATION, "message": {"content": [
                {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "ls"}}]}}));
            say(&json!({"type": "control_request", "request_id": "r1", "request": {
                "subtype": "can_use_tool", "tool_name": "Bash", "input": {"command": "ls"},
                "permission_suggestions": [{"type": "addRules"}]}}));
        }
        _ => {
            event(json!({"type": "message_start"}));
            event(json!({"type": "content_block_start", "index": 0,
                "content_block": {"type": "text", "text": ""}}));
            let reply = format!("You said: {text}");
            for word in reply.split_inclusive(' ') {
                event(json!({"type": "content_block_delta", "index": 0,
                    "delta": {"type": "text_delta", "text": word}}));
                std::thread::sleep(Duration::from_millis(15));
            }
            say(&json!({"type": "assistant", "session_id": CONVERSATION,
                "message": {"content": [{"type": "text", "text": reply}]}}));
            done(&reply);
        }
    }
}

/// Asks for approval with an id of its own, so that several can wait at once.
fn ask(tool: &str, input: Value) {
    let id = format!("{tool}-{}", std::process::id());
    say(&json!({"type": "control_request", "request_id": id, "request": {
        "subtype": "can_use_tool", "tool_name": tool, "input": input}}));
}

/// One of everything a conversation can contain.
fn tour() {
    let block = |parent: Option<&str>, block: Value| {
        say(&json!({"type": "assistant", "session_id": CONVERSATION, "parent_tool_use_id": parent,
            "message": {"content": [block]}}));
    };
    let call = |parent: Option<&str>, id: &str, name: &str, input: Value| {
        block(parent, json!({"type": "tool_use", "id": id, "name": name, "input": input}));
    };
    let result = |id: &str, text: &str, failed: bool| {
        say(&json!({"type": "user", "session_id": CONVERSATION, "message": {"content": [
            {"type": "tool_result", "tool_use_id": id, "content": text, "is_error": failed}]}}));
    };
    block(None, json!({"type": "thinking", "thinking": "The parser fails on **empty** input."}));
    block(None, json!({"type": "text", "text": "I will look at the parser first."}));
    call(None, "a", "Read", json!({"file_path": "C:\\work\\src\\parser.rs"}));
    result("a", "fn parse() {}\nfn other() {}\n", false);
    call(
        None,
        "b",
        "Edit",
        json!({"file_path": "C:\\work\\src\\parser.rs",
        "old_string": "fn parse(text: &str) -> Vec<Token> {\n    let first = text[0];\n    scan(text)\n}",
        "new_string": "fn parse(text: &str) -> Vec<Token> {\n    if text.is_empty() {\n        return Vec::new();\n    }\n    scan(text)\n}"}),
    );
    result("b", "ok", false);
    call(
        None,
        "c",
        "Bash",
        json!({"command": "cargo test --workspace", "description": "Run the tests"}),
    );
    result("c", "\u{1b}[31merror\u{1b}[0m: test failed\n  left: 1\n right: 2", true);
    call(
        None,
        "d",
        "TodoWrite",
        json!({"todos": [
        {"content": "Fix the parser", "status": "completed"},
        {"content": "Add tests", "status": "in_progress"},
        {"content": "Update the notes", "status": "pending"}]}),
    );
    result("d", "ok", false);
    call(None, "e", "Task", json!({"description": "Find other callers", "prompt": "Search"}));
    call(Some("e"), "f", "Grep", json!({"pattern": "parse\\("}));
    result("f", "src/main.rs:4\nsrc/lib.rs:9", false);
    result("e", "Two callers, both fine.", false);
    call(None, "g", "mcp__files__list", json!({"path": "src"}));
    result("g", "main.rs", false);
    let text = "## Done\n\nThe parser now accepts empty input. Both callers in `src/main.rs` are fine:\n\n\
        ```rust\nif text.is_empty() {\n    return Vec::new();\n}\n```\n\n\
        | File | Change |\n|---|---|\n| parser.rs | guard added |\n| tests.rs | two tests |\n\n\
        - First point with a [link](https://example.com)\n- Second point\n\n\
        \u{641}\u{627}\u{626}\u{644} `src/parser.rs` \u{645}\u{6cc}\u{6ba} \u{62a}\u{628}\u{62f}\u{6cc}\u{644}\u{6cc} \u{6c1}\u{648} \u{6af}\u{626}\u{6cc} \u{6c1}\u{6d2} \u{627}\u{648}\u{631} tests \u{686}\u{644} \u{631}\u{6c1}\u{6d2} \u{6c1}\u{6cc}\u{6ba}\u{6d4}\n\n\
        <img src=x onerror=alert(1)> stays plain text.\n\nEverything is in place. Two tests were added.";
    block(None, json!({"type": "text", "text": text}));
}

/// Answers of the information screens, in the shape of the real CLI.
fn answer(request: &Value) -> Result<Value, String> {
    let text = |key: &str| request.get(key).and_then(Value::as_str).unwrap_or_default();
    Ok(match text("subtype") {
        "initialize" => json!({"fake": true,
            "models": [{"value": "fake-large", "resolvedModel": "claude-fake-large-5", "displayName": "Fake Large",
                    "description": "Most capable", "supportsFastMode": true, "supportsThinkingOff": true,
                    "supportedEffortLevels": ["low", "medium", "high", "xhigh", "max"]},
                {"value": "fake-small", "displayName": "Fake Small", "description": "Quick", "supportsThinkingOff": true}],
            "agents": [{"name": "Explore", "description": "Searches the code"}],
            "commands": [{"name": "compact", "description": "Shorten the conversation"},
                {"name": "review", "description": "Review the current changes"},
                {"name": "init", "description": "Write a CLAUDE.md file"}]}),
        "get_settings" => {
            json!({"effective": {"outputStyle": "Concise"}, "applied": {"effort": "medium"}})
        }
        "get_context_usage" => json!({"totalTokens": 41857, "maxTokens": 1000000, "categories": [
            {"name": "System prompt", "kind": "used", "tokens": 3226}, {"name": "Messages", "kind": "used", "tokens": 38631},
            {"name": "Free space", "kind": "free", "tokens": 925143}]}),
        "get_usage" => {
            json!({"session": {"total_cost_usd": 1.5, "total_lines_added": 1200, "total_lines_removed": 8},
            "subscription_type": "max", "rate_limits": {"five_hour": {"utilization": 34, "resets_at": "2026-12-20T10:00:00Z"}}})
        }
        "get_status" => {
            json!({"sections": [{"title": "Session", "rows": [{"label": "Version", "value": "0 (fake)"}]}]})
        }
        // With a `.mcp.json` there is a third one, which the app can run.
        "mcp_status" if std::path::Path::new(".mcp.json").exists() => {
            let exe = std::env::current_exe().unwrap_or_default().with_file_name("fake-mcp.exe");
            json!({"mcpServers": [{"name": "notes", "status": "connected", "transport": "stdio",
                "scope": "project", "config": {"command": exe, "args": []}, "tools": [{}]}]})
        }
        "mcp_status" => json!({"mcpServers": [
            {"name": "files", "status": "connected", "transport": "stdio", "scope": "user", "tools": [{}, {}]},
            {"name": "mail", "status": "needs-auth", "transport": "http", "scope": "user"}]}),
        "mcp_toggle" | "mcp_reconnect" if text("serverName") == "files" => json!({}),
        "mcp_authenticate" => {
            json!({"authUrl": "https://example.com/sign-in", "requiresUserAction": true})
        }
        "get_hooks_listing" => {
            json!({"hooks": [{"event": "PreToolUse", "matcher": "Bash", "sourceLabel": "User",
            "commandText": "check.cmd"}]})
        }
        "list_permission_rules" => json!({"state": {"rules": [
            {"behavior": "allow", "source": "userSettings", "rule": "Bash(git *)", "editability": "persistent"},
            {"behavior": "deny", "source": "policySettings", "rule": "Read(secret)", "editability": "locked"}]}}),
        "get_memory_dialog" => {
            json!({"files": [{"kind": "project", "label": "Project instructions", "exists": false,
                "path": std::env::current_dir().unwrap_or_default().join("CLAUDE.md")}],
            "folders": [], "auto_memory": {"status": "on"}})
        }
        "get_skills_dialog" => {
            json!({"skills": [{"name": "tidy", "source": "user", "state": "on", "tokens": 1234,
            "description": "Cleans up"}]})
        }
        "reload_output_styles" => {
            json!({"available_output_styles": ["default", "Concise", "Learning"]})
        }
        "get_chrome_dialog" => json!({"allowed": true, "installed": true, "connected": false,
            "urls": {"install": "https://example.com/chrome"}}),
        "get_sandbox_dialog" => json!({"supported": false}),
        "rewind_files" => json!({"canRewind": true, "filesChanged": ["C:\\work\\src\\parser.rs"],
            "insertions": 4, "deletions": 1}),
        "export_conversation" => {
            json!({"text": "You: tour\nClaude: done", "default_filename": "conversation.txt"})
        }
        "get_task_output" => {
            json!({"output": "line 1\nline 2", "total_bytes": 13, "truncated": false})
        }
        "stop_task" => {
            say(&json!({"type": "system", "subtype": "background_tasks_changed", "tasks": []}));
            json!({})
        }
        "remote_control" if request.get("enabled") == Some(&json!(true)) => {
            json!({"session_url": "https://example.com/session"})
        }
        "mcp_toggle" | "mcp_reconnect" => return Err("no such server".into()),
        _ => json!({}),
    })
}

/// Messages that arrive during a turn wait, as in the real CLI.
#[derive(Default)]
struct Desk {
    busy: bool,
    waiting: VecDeque<Value>,
}

fn lock(desk: &Mutex<Desk>) -> MutexGuard<'_, Desk> {
    desk.lock().unwrap_or_else(PoisonError::into_inner)
}

fn life(message: &Value, state: &str) {
    say(&json!({"type": "command_lifecycle", "command_uuid": message.get("uuid"), "state": state}));
}

fn take(desk: &Arc<Mutex<Desk>>, message: Value) {
    let text = message.pointer("/message/content/0/text").and_then(Value::as_str);
    if text != Some("slow") {
        return converse(&message);
    }
    lock(desk).busy = true;
    say(&json!({"type": "assistant", "session_id": CONVERSATION, "message": {
        "content": [{"type": "text", "text": "This takes a while."}],
        "usage": {"input_tokens": 250000, "cache_creation": {"ephemeral_1h_input_tokens": 5}}}}));
    say(&json!({"type": "system", "subtype": "background_tasks_changed", "tasks": [
        {"task_id": "b1", "task_type": "local_bash", "description": "npm run dev"}]}));
    let desk = desk.clone();
    std::thread::spawn(move || {
        for _ in 0..60 {
            std::thread::sleep(Duration::from_millis(100));
            if !lock(&desk).busy {
                break;
            }
        }
        say(&json!({"type": "result", "session_id": CONVERSATION, "result": "slow work done",
            "modelUsage": {"fake": {"contextWindow": 1000000}}}));
        lock(&desk).busy = false;
        loop {
            // Not in the loop's condition, where the lock would be held during the answer.
            let next = lock(&desk).waiting.pop_front();
            let Some(next) = next else { return };
            life(&next, "started");
            converse(&next);
            life(&next, "completed");
        }
    });
}

fn control(desk: &Arc<Mutex<Desk>>, message: &Value) {
    let empty = Value::Null;
    let request = message.get("request").unwrap_or(&empty);
    let result = match request.get("subtype").and_then(Value::as_str) {
        Some("interrupt") => {
            let mut desk = lock(desk);
            let id = request.get("message_uuid");
            if id.is_some() && !desk.waiting.iter().any(|waiting| waiting.get("uuid") == id) {
                Ok(json!({"send_now": "nothing_waiting"}))
            } else {
                desk.busy = false;
                Ok(json!({"send_now": id.map(|_| "stopped")}))
            }
        }
        Some("cancel_async_message") => {
            let mut desk = lock(desk);
            let before = desk.waiting.len();
            desk.waiting.retain(|waiting| waiting.get("uuid") != request.get("message_uuid"));
            let cancelled = desk.waiting.len() < before;
            if cancelled {
                // The real CLI also reports this before it answers.
                say(&json!({"type": "system", "subtype": "command_lifecycle",
                    "command_uuid": request.get("message_uuid"), "state": "cancelled"}));
            }
            Ok(json!({"cancelled": cancelled}))
        }
        _ => answer(request),
    };
    let id = message.get("request_id").cloned().unwrap_or_default();
    let response = match result {
        Ok(answer) => json!({"subtype": "success", "request_id": id, "response": answer}),
        Err(error) => json!({"subtype": "error", "request_id": id, "error": error}),
    };
    say(&json!({"type": "control_response", "response": response}));
}

fn main() {
    // A single question, as for a commit message.
    if std::env::args().any(|arg| arg == "--system-prompt") {
        let change = std::io::read_to_string(std::io::stdin()).unwrap_or_default();
        let files = change.matches("diff --git").count();
        println!("```\nChange {files} file(s)\n\nBecause it was needed.\n```");
        return;
    }
    let folder = std::env::current_dir().unwrap_or_default();
    let script = folder.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let desk = Arc::new(Mutex::new(Desk::default()));
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
        let kind = message.get("type").and_then(Value::as_str).unwrap_or_default();
        match (kind, script.as_str()) {
            ("control_request", "silent") => {}
            ("control_request", "crash") => {
                eprintln!("fatal: scripted crash");
                std::process::exit(3);
            }
            ("control_request", _) => control(&desk, &message),
            ("user", "flood") => {
                for number in 0..20_000 {
                    say(&json!({"type": "stream_event", "number": number}));
                }
                say(&json!({"type": "result"}));
            }
            ("user", "damaged") => {
                println!("this is not json");
                say(&json!({"type": "from_the_future"}));
                say(&json!({"type": "result"}));
            }
            ("user", _) if lock(&desk).busy => {
                life(&message, "queued");
                lock(&desk).waiting.push_back(message);
            }
            ("user", _) => take(&desk, message),
            ("control_response", _) if message.pointer("/response/request_id") == Some(&json!("pc")) => {
                let content = message.pointer("/response/response/mcp_response/result/content");
                let parts = content.and_then(Value::as_array).cloned().unwrap_or_default();
                let text: Vec<String> = parts
                    .iter()
                    .map(|part| match part.get("data").and_then(Value::as_str) {
                        Some(data) => format!("picture of {} KB", data.len() / 1024),
                        None => part["text"].as_str().unwrap_or_default().to_owned(),
                    })
                    .collect();
                let text = if parts.is_empty() { message.to_string() } else { text.join(", ") };
                say(&json!({"type": "assistant", "session_id": CONVERSATION,
                    "message": {"content": [{"type": "text", "text": text}]}}));
                // The real CLI ends the turn later, so the use of the PC goes on a little.
                std::thread::sleep(Duration::from_millis(1500));
                say(&json!({"type": "result", "session_id": CONVERSATION, "result": text}));
            }
            ("control_response", _) => {
                // The answer to the approval asked for in `converse`.
                let allowed =
                    message.pointer("/response/response/behavior") == Some(&json!("allow"));
                let text = if allowed { "done" } else { "refused" };
                say(&json!({"type": "user", "session_id": CONVERSATION, "message": {"content": [
                    {"type": "tool_result", "tool_use_id": "t1", "content": text, "is_error": !allowed}]}}));
                say(&json!({"type": "result", "session_id": CONVERSATION, "result": text}));
            }
            _ => {}
        }
    }
    if script == "stubborn" {
        std::thread::sleep(Duration::from_secs(600));
    }
}
