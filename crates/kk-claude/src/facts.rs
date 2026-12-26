//! Small facts taken out of the CLI's messages. No I/O.

use std::time::Duration;

use kk_ipc::{Details, Model, RewindPreview, SlashCommand, Task};
use serde_json::Value;

/// Most files named in a preview.
const MAX_CHANGED: usize = 200;
const MAX_TASKS: usize = 100;

fn text(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or_default().to_owned()
}

fn flag(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool) == Some(true)
}

fn list<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> + use<'a> {
    value.get(key).and_then(Value::as_array).into_iter().flatten()
}

/// How full the context was when Claude wrote this message. Subagents have their own context.
pub fn context_tokens(assistant: &Value) -> Option<u64> {
    if assistant.get("parent_tool_use_id").is_some_and(|parent| !parent.is_null()) {
        return None;
    }
    let usage = assistant.pointer("/message/usage")?;
    let keys =
        ["input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens", "output_tokens"];
    let sum: u64 = keys.iter().filter_map(|key| usage.get(*key)?.as_u64()).sum();
    (sum > 0).then_some(sum)
}

/// The size of the context window, from the message that ends a turn.
/// A file that a finished tool changed, and its text before. The text is missing if the tool
/// created the file.
pub fn changed_file(user: &Value) -> Option<(&str, Option<&str>)> {
    let result = user.get("tool_use_result")?;
    let text = |key: &str| result.get(key).and_then(Value::as_str);
    let path = text("filePath").or_else(|| text("notebook_path"))?;
    let before = result.get("originalFile").or_else(|| result.get("original_file"))?;
    Some((path, before.as_str()))
}

pub fn context_window(result: &Value) -> Option<u64> {
    let models = result.get("modelUsage")?.as_object()?;
    // Helper models with a small window can take part in a turn.
    models.values().filter_map(|model| model.get("contextWindow")?.as_u64()).max()
}

/// How long Claude's prompt cache lasts from this message on, if the message wrote to it.
pub fn cache_time(assistant: &Value) -> Option<Duration> {
    if assistant.get("parent_tool_use_id").is_some_and(|parent| !parent.is_null()) {
        return None;
    }
    let written = assistant.pointer("/message/usage/cache_creation")?;
    let tokens = |key: &str| written.get(key).and_then(Value::as_u64).unwrap_or(0);
    if tokens("ephemeral_1h_input_tokens") > 0 {
        Some(Duration::from_secs(3600))
    } else if tokens("ephemeral_5m_input_tokens") > 0 {
        Some(Duration::from_secs(300))
    } else {
        None
    }
}

/// The running background work from `background_tasks_changed`, without the CLI's own tasks.
pub fn tasks(changed: &Value) -> Vec<Task> {
    let mine = list(changed, "tasks").filter(|task| !flag(task, "ambient")).take(MAX_TASKS);
    mine.map(|task| Task {
        id: text(task, "task_id"),
        kind: text(task, "task_type"),
        title: text(task, "description").chars().take(200).collect(),
    })
    .collect()
}

/// What happened to a message we sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    Read,
    Dropped,
}

/// Whether a message tells that Claude read or dropped one of our messages, and which.
pub fn message_fate(raw: &Value) -> Option<(&str, Fate)> {
    let id = |key: &str| raw.get(key).and_then(Value::as_str);
    match id("type")? {
        "command_lifecycle" => {
            let fate = match id("state")? {
                "started" | "completed" => Fate::Read,
                "cancelled" | "discarded" | "refused" => Fate::Dropped,
                _ => return None,
            };
            Some((id("command_uuid")?, fate))
        }
        "user" if flag(raw, "isReplay") => Some((id("uuid")?, Fate::Read)),
        _ => None,
    }
}

/// The `timestamp` of a record, such as `2026-12-24T19:14:11.908Z`, in milliseconds since 1970.
/// The CLI always writes UTC. Any other shape gives nothing rather than a wrong time.
pub fn written_at(raw: &Value) -> Option<u64> {
    let text = raw.get("timestamp")?.as_str()?.strip_suffix('Z')?;
    let (date, time) = text.split_once('T')?;
    let numbers = |text: &str, mark: char| -> Option<[u64; 3]> {
        let parts: Option<Vec<u64>> = text.split(mark).map(|part| part.parse().ok()).collect();
        parts?.try_into().ok()
    };
    let (time, fraction) = time.split_once('.').unwrap_or((time, "0"));
    let ([year, month, day], [hour, minute, second]) = (numbers(date, '-')?, numbers(time, ':')?);
    let millis: u64 = format!("{fraction:0<3}").get(..3)?.parse().ok()?;
    let valid = (1970..10_000).contains(&year)
        && (1..=12).contains(&month)
        && (1..=31).contains(&day)
        && hour < 24
        && minute < 60
        && second <= 60;
    if !valid {
        return None;
    }
    // Days since 1970 of a date in the Gregorian calendar, with years that begin in March.
    let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = 365 * year + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + day - 1;
    let seconds = (days.checked_sub(719_468)? * 24 + hour) * 3600 + minute * 60 + second;
    Some(seconds * 1000 + millis)
}

/// The effort in use, from `get_settings`.
pub fn effort(settings: &Value) -> Option<String> {
    settings.pointer("/applied/effort")?.as_str().map(str::to_owned)
}

fn commands(list: impl Iterator<Item = Value>) -> Vec<SlashCommand> {
    list.map(|command| SlashCommand {
        name: text(&command, "name"),
        description: text(&command, "description").chars().take(300).collect(),
    })
    .collect()
}

/// What a session can use, from its first answer.
pub fn details(answer: &Value) -> Details {
    let models = list(answer, "models").map(|model| Model {
        value: text(model, "value"),
        resolved: text(model, "resolvedModel"),
        name: text(model, "displayName"),
        note: text(model, "description").chars().take(160).collect(),
        efforts: list(model, "supportedEffortLevels")
            .filter_map(|level| level.as_str().map(str::to_owned))
            .collect(),
        fast: flag(model, "supportsFastMode"),
        thinking_off: flag(model, "supportsThinkingOff"),
    });
    Details {
        models: models.collect(),
        commands: commands(list(answer, "commands").cloned()),
        agents: commands(list(answer, "agents").cloned()),
        fast_problem: answer
            .get("fast_mode_disabled_reason")
            .and_then(Value::as_str)
            .map(str::to_owned),
    }
}

/// Takes the new commands and agents after plugins changed.
pub fn refresh_details(details: &mut Details, answer: &Value) {
    details.commands = commands(list(answer, "commands").cloned());
    details.agents = commands(list(answer, "agents").cloned());
}

pub fn rewind_preview(answer: &Value) -> RewindPreview {
    let count = |key: &str| answer.get(key).and_then(Value::as_u64).unwrap_or(0) as u32;
    RewindPreview {
        files: flag(answer, "canRewind"),
        reason: answer.get("error").and_then(Value::as_str).map(str::to_owned),
        changed: list(answer, "filesChanged")
            .filter_map(|file| file.as_str().map(str::to_owned))
            .take(MAX_CHANGED)
            .collect(),
        added: count("insertions"),
        removed: count("deletions"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn context_and_cache_come_from_the_main_conversation_only() {
        let usage = json!({"input_tokens": 10, "cache_read_input_tokens": 900, "output_tokens": 90,
            "cache_creation": {"ephemeral_1h_input_tokens": 5}});
        let mut message = json!({"type": "assistant", "parent_tool_use_id": null,
            "message": {"usage": usage}});
        assert_eq!(context_tokens(&message), Some(1000));
        assert_eq!(cache_time(&message), Some(Duration::from_secs(3600)));
        message["parent_tool_use_id"] = json!("agent");
        assert_eq!(context_tokens(&message), None);
        assert_eq!(cache_time(&message), None);
    }

    #[test]
    fn fates_of_messages() {
        let fate = |state: &str| {
            let raw = json!({"type": "command_lifecycle", "command_uuid": "a", "state": state});
            message_fate(&raw).map(|(_, fate)| fate)
        };
        assert_eq!(fate("queued"), None);
        assert_eq!(fate("started"), Some(Fate::Read));
        assert_eq!(fate("cancelled"), Some(Fate::Dropped));
        let replay = json!({"type": "user", "uuid": "b", "isReplay": true});
        assert_eq!(message_fate(&replay), Some(("b", Fate::Read)));
        assert_eq!(message_fate(&json!({"type": "user", "uuid": "b"})), None);
    }
}
