//! Reads the CLI's information screens into one simple form, and carries out what they offer.

use std::time::Duration;

use kk_ipc::{Act, Details, Done, McpAct, Page, Row, Section, SlashCommand, Topic};
use serde_json::{Value, json};

use crate::{SessionError, SessionHandle};

const QUICK: Duration = Duration::from_secs(30);
/// Usage is fetched from the internet.
const SLOW: Duration = Duration::from_secs(60);
/// Signing in to an MCP server waits for its website.
const SIGN_IN: Duration = Duration::from_secs(90);
/// Longest text kept for one cell.
const MAX_CELL: usize = 2000;

fn text(value: &Value, key: &str) -> String {
    match value.get(key).unwrap_or(&Value::Null) {
        Value::String(text) => text.chars().take(MAX_CELL).collect(),
        Value::Null | Value::Object(_) | Value::Array(_) => String::new(),
        other => other.to_string(),
    }
}

fn number(value: &Value, key: &str) -> Option<f64> {
    value.get(key)?.as_f64()
}

fn flag(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool) == Some(true)
}

fn list<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> + use<'a> {
    value.get(key).and_then(Value::as_array).into_iter().flatten()
}

fn row(label: impl Into<String>, value: impl Into<String>) -> Row {
    Row { label: label.into(), value: value.into(), ..Row::default() }
}

fn section(title: impl Into<String>, rows: impl IntoIterator<Item = Row>) -> Section {
    Section { title: title.into(), rows: rows.into_iter().collect() }
}

/// `1234567` as `1,234,567`.
fn grouped(number: f64) -> String {
    let digits = format!("{:.0}", number.max(0.0));
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// Rows grouped by a name, in order of first appearance.
fn by_name(rows: impl IntoIterator<Item = (String, Row)>) -> Vec<Section> {
    let mut sections: Vec<Section> = Vec::new();
    for (title, row) in rows {
        match sections.iter_mut().find(|section| section.title == title) {
            Some(section) => section.rows.push(row),
            None => sections.push(section(title, [row])),
        }
    }
    sections
}

fn keep_filled(mut sections: Vec<Section>) -> Vec<Section> {
    sections.retain(|section| !section.rows.is_empty());
    sections
}

/// Asks a running session for one of its information screens. Some topics are empty here,
/// because their facts do not come from a session request.
pub async fn page(handle: &SessionHandle, topic: Topic) -> Result<Page, SessionError> {
    let ask = |subtype: &'static str, limit| handle.request(subtype, Value::Null, limit);
    let sections = match topic {
        Topic::Context => context(&ask("get_context_usage", QUICK).await?),
        Topic::Usage => usage(&ask("get_usage", SLOW).await?),
        Topic::Status => status(&ask("get_status", QUICK).await?),
        Topic::Mcp => mcp(&ask("mcp_status", QUICK).await?),
        Topic::Hooks => hooks(&ask("get_hooks_listing", QUICK).await?),
        Topic::Permissions => permissions(&ask("list_permission_rules", QUICK).await?),
        Topic::Instructions => instructions(&ask("get_memory_dialog", QUICK).await?),
        Topic::Memory => memory(&ask("get_memory_dialog", QUICK).await?),
        Topic::Skills => skills(&ask("get_skills_dialog", QUICK).await?),
        Topic::Chrome => chrome(&ask("get_chrome_dialog", QUICK).await?),
        Topic::Sandbox => sandbox(&ask("get_sandbox_dialog", QUICK).await?),
        Topic::Styles => {
            let settings = ask("get_settings", QUICK).await?;
            let current = settings.pointer("/effective/outputStyle").and_then(Value::as_str);
            let found = ask("reload_output_styles", QUICK).await?;
            styles(&found, current.unwrap_or("default"))
        }
        Topic::Plugins | Topic::Agents | Topic::Settings => Vec::new(),
    };
    Ok(Page { sections })
}

fn context(answer: &Value) -> Vec<Section> {
    let max = number(answer, "maxTokens").unwrap_or(0.0).max(1.0);
    let total = number(answer, "totalTokens").unwrap_or(0.0);
    let sum = Row {
        part: Some(total / max * 100.0),
        ..row("@contextUsed", format!("{} / {}", grouped(total), grouped(max)))
    };
    let parts = |kind: &'static str| {
        list(answer, "categories").filter(move |part| text(part, "kind") == kind).map(move |part| {
            let tokens = number(part, "tokens").unwrap_or(0.0);
            Row {
                part: matches!(kind, "used" | "buffer").then_some(tokens / max * 100.0),
                ..row(text(part, "name"), grouped(tokens))
            }
        })
    };
    let files = list(answer, "memoryFiles")
        .map(|file| row(text(file, "path"), grouped(number(file, "tokens").unwrap_or(0.0))));
    keep_filled(vec![
        section("", [sum]),
        section("@contextParts", parts("used")),
        section("@contextFree", parts("free").chain(parts("buffer"))),
        section("@contextLater", parts("deferred")),
        section("@contextFiles", files),
    ])
}

fn usage(answer: &Value) -> Vec<Section> {
    let names = [
        ("five_hour", "@fiveHour"),
        ("seven_day", "@week"),
        ("seven_day_opus", "Opus"),
        ("seven_day_sonnet", "Sonnet"),
    ];
    let windows = names.into_iter().filter_map(|(key, name)| {
        let window = answer.get("rate_limits")?.get(key)?;
        let percent = number(window, "utilization")?;
        Some(Row {
            part: Some(percent),
            note: text(window, "resets_at"),
            ..row(name, format!("{percent:.0}%"))
        })
    });
    let mut sections = vec![section("@usageLimits", windows)];
    if let Some(session) = answer.get("session") {
        let cost = number(session, "total_cost_usd").unwrap_or(0.0);
        let lines = |key| grouped(number(session, key).unwrap_or(0.0));
        let mut rows = vec![
            row("@usageCost", format!("${cost:.2}")),
            row("@usageAdded", lines("total_lines_added")),
            row("@usageRemoved", lines("total_lines_removed")),
        ];
        let models = session.get("model_usage").and_then(Value::as_object);
        for (model, used) in models.into_iter().flatten() {
            let keys =
                ["inputTokens", "outputTokens", "cacheReadInputTokens", "cacheCreationInputTokens"];
            let tokens: f64 = keys.iter().filter_map(|key| number(used, key)).sum();
            rows.push(row(model, format!("{} tokens", grouped(tokens))));
        }
        sections.push(section("@usageSession", rows));
    }
    let plan = text(answer, "subscription_type");
    if !plan.is_empty() {
        sections.push(section("@usageAccount", [row("@usagePlan", plan)]));
    }
    let days = answer.pointer("/behaviors/week").or(answer.pointer("/behaviors/day"));
    let advice = days.into_iter().flat_map(|days| list(days, "recommendations"));
    let advice = advice.map(|tip| Row { note: text(tip, "detail"), ..row(text(tip, "title"), "") });
    sections.push(section("@usageAdvice", advice));
    keep_filled(sections)
}

fn status(answer: &Value) -> Vec<Section> {
    let sections = list(answer, "sections").map(|part| {
        let rows = list(part, "rows").map(|fact| row(text(fact, "label"), text(fact, "value")));
        section(text(part, "title"), rows)
    });
    sections.collect()
}

fn mcp(answer: &Value) -> Vec<Section> {
    by_name(list(answer, "mcpServers").map(|server| {
        let (name, state) = (text(server, "name"), text(server, "status"));
        let act = |what| Act::Mcp { server: name.clone(), what };
        let acts = match state.as_str() {
            "disabled" => vec![act(McpAct::Enable)],
            "needs-auth" => vec![act(McpAct::SignIn), act(McpAct::Disable)],
            // Only servers on the internet have a sign-in.
            "connected" if matches!(text(server, "transport").as_str(), "http" | "sse") => {
                vec![act(McpAct::Reconnect), act(McpAct::Disable), act(McpAct::SignOut)]
            }
            _ => vec![act(McpAct::Reconnect), act(McpAct::Disable)],
        };
        let tools = server.get("tools").and_then(Value::as_array).map(Vec::len);
        let name_of = |count| if count == 1 { "1 tool".into() } else { format!("{count} tools") };
        let tools = tools.map(name_of).unwrap_or_default();
        let error = text(server, "error");
        let note = if error.is_empty() { tools } else { error };
        let state = match state.as_str() {
            "connected" => "@connected",
            "pending" => "@pending",
            "failed" => "@failed",
            "needs-auth" => "@needsSignIn",
            "disabled" => "@off",
            other => other,
        };
        let scope = text(server, "scope");
        let scope = match scope.as_str() {
            "dynamic" => "@onThisPc",
            "claudeai" => "claude.ai",
            other => other,
        };
        (scope.to_owned(), Row { note, acts, ..row(name.clone(), state) })
    }))
}

fn hooks(answer: &Value) -> Vec<Section> {
    by_name(list(answer, "hooks").map(|hook| {
        let command = text(hook, "commandText");
        let note = if command.is_empty() { text(hook, "displayText") } else { command };
        let source = [text(hook, "sourceLabel"), text(hook, "pluginName")];
        let source: Vec<String> = source.into_iter().filter(|part| !part.is_empty()).collect();
        let matcher = text(hook, "matcher");
        let label = if matcher.is_empty() { "*".into() } else { matcher };
        (text(hook, "event"), Row { note, ..row(label, source.join(", ")) })
    }))
}

fn permissions(answer: &Value) -> Vec<Section> {
    let empty = Value::Null;
    let state = answer.get("state").unwrap_or(&empty);
    let rules = list(state, "rules").map(|rule| {
        let (name, behavior) = (text(rule, "rule"), text(rule, "behavior"));
        let scope = text(rule, "source");
        let label = row(name.clone(), format!("@{scope}"));
        let title = format!("@rule_{behavior}");
        // Rules from a company policy or the command line cannot be changed here.
        let editable = text(rule, "editability") == "persistent";
        let act = editable.then_some(Act::RemoveRule { rule: name, behavior, scope });
        let about = rule.get("description").unwrap_or(&empty);
        let note = format!("{} {}", text(about, "prefix"), text(about, "emphasis"));
        (title, Row { note: note.trim().to_owned(), acts: act.into_iter().collect(), ..label })
    });
    let mut sections = by_name(rules);
    let folders = list(state, "workspaceDirectories")
        .map(|folder| row(text(folder, "path"), format!("@{}", text(folder, "source"))));
    sections.push(section("@ruleFolders", folders));
    keep_filled(sections)
}

fn path_row(file: &Value, value: &str) -> Row {
    let (path, label) = (text(file, "path"), text(file, "label"));
    Row {
        label: if label.is_empty() { path.clone() } else { label },
        value: value.to_owned(),
        note: path.clone(),
        acts: vec![Act::OpenPath { path }],
        ..Row::default()
    }
}

fn instructions(answer: &Value) -> Vec<Section> {
    let files = list(answer, "files")
        .map(|file| path_row(file, if flag(file, "exists") { "" } else { "@notCreated" }));
    keep_filled(vec![section("", files)])
}

fn memory(answer: &Value) -> Vec<Section> {
    let auto = answer.get("auto_memory").map(|auto| text(auto, "status")).unwrap_or_default();
    let folders = list(answer, "folders").map(|folder| path_row(folder, ""));
    let saved = list(answer, "memories").map(|file| path_row(file, ""));
    keep_filled(vec![
        section("", [row("@autoMemory", auto)]),
        section("@folders", folders),
        section("@savedMemories", saved),
    ])
}

fn skills(answer: &Value) -> Vec<Section> {
    by_name(list(answer, "skills").map(|skill| {
        let tokens = number(skill, "tokens").map(|count| format!("{} tokens", grouped(count)));
        let state = text(skill, "state");
        let value = if state == "on" { tokens.unwrap_or_default() } else { state };
        let shown = text(skill, "display_name");
        let name = if shown.is_empty() { text(skill, "name") } else { shown };
        (text(skill, "source"), Row { note: text(skill, "description"), ..row(name, value) })
    }))
}

fn chrome(answer: &Value) -> Vec<Section> {
    let yes = |key| if flag(answer, key) { "@yes" } else { "@no" };
    let mut rows = vec![
        row("@chromeAllowed", yes("allowed")),
        row("@chromeInstalled", yes("installed")),
        row("@chromeConnected", yes("connected")),
    ];
    for (name, url) in answer.get("urls").and_then(Value::as_object).into_iter().flatten() {
        if let Some(url) = url.as_str() {
            rows.push(row(format!("@chrome_{name}"), url));
        }
    }
    vec![section("", rows)]
}

fn sandbox(answer: &Value) -> Vec<Section> {
    let state =
        if flag(answer, "supported") { text(answer, "mode") } else { "@sandboxMissing".into() };
    let limits = answer.get("restrictions").and_then(Value::as_object);
    let limits = limits.into_iter().flatten().filter_map(|(name, paths)| {
        let paths: Vec<&str> = paths.as_array()?.iter().filter_map(Value::as_str).collect();
        (!paths.is_empty()).then(|| row(name.replace('_', " "), paths.join(", ")))
    });
    keep_filled(vec![section("", [row("@sandbox", state)]), section("@sandboxLimits", limits)])
}

fn styles(answer: &Value, current: &str) -> Vec<Section> {
    let names = list(answer, "available_output_styles").filter_map(Value::as_str);
    let rows = names.map(|name| Row {
        chosen: name == current,
        acts: vec![Act::Style { name: name.to_owned() }],
        ..row(name, "")
    });
    vec![section("", rows)]
}

pub fn agents(details: &Details) -> Page {
    let line = |agent: &SlashCommand| Row {
        note: agent.description.clone(),
        ..row(agent.name.clone(), "")
    };
    Page { sections: vec![section("", details.agents.iter().map(line))] }
}

/// Carries out the acts that a session request can do. `None` for all others.
pub async fn act(handle: &SessionHandle, act: &Act) -> Option<Result<Done, SessionError>> {
    let (subtype, fields, limit) = match act {
        Act::Mcp { server, what } => {
            let name = json!({ "serverName": server });
            let toggle = |on: bool| json!({"serverName": server, "enabled": on});
            match what {
                McpAct::Enable => ("mcp_toggle", toggle(true), SLOW),
                McpAct::Disable => ("mcp_toggle", toggle(false), SLOW),
                McpAct::Reconnect => ("mcp_reconnect", name, SLOW),
                McpAct::SignIn => ("mcp_authenticate", name, SIGN_IN),
                McpAct::SignOut => ("mcp_clear_auth", name, QUICK),
            }
        }
        Act::Style { name } => {
            let settings = json!({ "outputStyle": name });
            let fields = json!({"source": "localSettings", "settings": settings});
            ("update_settings", fields, QUICK)
        }
        Act::StopTask { task } => ("stop_task", json!({ "task_id": task }), QUICK),
        Act::TaskOutput { task } => ("get_task_output", json!({ "task_id": task }), QUICK),
        Act::Remote { on } => ("remote_control", json!({ "enabled": on }), SLOW),
        Act::AddRule { .. }
        | Act::RemoveRule { .. }
        | Act::Plugin { .. }
        | Act::Share { .. }
        | Act::OpenPath { .. } => return None,
    };
    let answer = handle.request(subtype, fields, limit).await;
    Some(answer.map(|answer| {
        let found = |key: &str| answer.get(key).and_then(Value::as_str).map(str::to_owned);
        Done { text: found("output"), url: found("authUrl").or(found("session_url")) }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_grouped() {
        assert_eq!(grouped(0.0), "0");
        assert_eq!(grouped(999.0), "999");
        assert_eq!(grouped(1_234_567.0), "1,234,567");
    }

    #[test]
    fn only_rules_in_files_can_be_removed() {
        let sections = permissions(&json!({"state": {"rules": [
            {"behavior": "allow", "source": "userSettings", "rule": "Bash(ls)", "editability": "persistent"},
            {"behavior": "deny", "source": "policySettings", "rule": "Read(x)", "editability": "locked"}]}}));
        let acts: Vec<usize> = sections.iter().map(|s| s.rows[0].acts.len()).collect();
        assert_eq!(acts, [1, 0]);
        assert_eq!(sections[0].title, "@rule_allow");
    }

    #[test]
    fn damaged_answers_give_empty_pages() {
        for answer in [Value::Null, json!([]), json!({"state": 4, "categories": {}, "hooks": "x"})]
        {
            assert!(mcp(&answer).is_empty());
            assert!(hooks(&answer).is_empty());
            assert!(permissions(&answer).is_empty());
            assert!(usage(&answer).is_empty());
            assert_eq!(context(&answer).len(), 1);
        }
    }
}
