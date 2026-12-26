//! Turns CLI messages into the rows of a conversation. No I/O.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;

use kk_claude::facts;
use kk_ipc::{Body, Item};
use kk_proto::{Incoming, StreamKind};
use serde_json::{Value, json};

use crate::host::now_ms;

/// Shown when the user stopped a turn. A text with `@` names a translated one.
const INTERRUPTED: &str = "@interrupted";
const MAX_ITEMS: usize = 2000;
const MAX_TEXT: usize = 64 * 1024;

/// Messages that carry nothing to show in a conversation.
const QUIET: [&str; 9] = [
    "command_lifecycle",
    "rate_limit_event",
    "keep_alive",
    "auth_status",
    "tool_progress",
    "tool_use_summary",
    "prompt_suggestion",
    "streamlined_text",
    "streamlined_tool_use_summary",
];

#[derive(Debug, Default)]
pub struct Transcript {
    /// Each row with the revision of its last change. `seq` has no gaps.
    items: VecDeque<(u64, Item)>,
    next_seq: u64,
    revision: u64,
    /// Receivers older than this must start over.
    reset_at: u64,
    pub earlier: Option<u64>,
    /// The file that `earlier` is a position in.
    pub source: Option<PathBuf>,
    tools: HashMap<String, u64>,
    /// Rows still being written, by the subagent they belong to.
    open: HashMap<Option<String>, Vec<Open>>,
    clock: Clock,
}

/// What time the rows get that are added or finished now.
#[derive(Debug, Default, Clone, Copy)]
enum Clock {
    #[default]
    Now,
    /// While saved records are read. A record without a time must not look new.
    Saved(Option<u64>),
}

#[derive(Debug)]
struct Open {
    index: u64,
    seq: u64,
}

/// Changes since a revision, as sent to the window.
#[derive(Debug, PartialEq)]
pub struct Changes {
    pub revision: u64,
    pub reset: bool,
    pub items: Vec<Item>,
}

impl Transcript {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn changes_since(&self, seen: Option<u64>) -> Option<Changes> {
        let reset = seen.is_none_or(|seen| seen < self.reset_at);
        let seen = if reset { None } else { seen };
        if !reset && seen == Some(self.revision) {
            return None;
        }
        let new = |revision: u64| seen.is_none_or(|seen| revision > seen);
        let changed = self.items.iter().filter(|(revision, _)| new(*revision));
        let items = changed.map(|(_, item)| item.clone()).collect();
        Some(Changes { revision: self.revision, reset, items })
    }

    /// Forgets everything. Used when a sleeping session leaves the screen.
    pub fn clear(&mut self) {
        let revision = self.revision + 1;
        *self = Self { revision, reset_at: revision, ..Self::default() };
    }

    /// Fills an empty conversation from saved records.
    pub fn load(&mut self, records: &[Value], earlier: Option<u64>) {
        self.clear();
        for record in records {
            self.clock = Clock::Saved(facts::written_at(record));
            self.record(record);
        }
        self.finish_open();
        self.clock = Clock::Now;
        self.earlier = earlier;
    }

    pub fn user(&mut self, id: &str, text: &str, images: u32) {
        let id = Some(id.to_owned());
        self.push(None, Body::User { id, text: clamp(text), images });
    }

    pub fn notice(&mut self, text: impl Into<String>, error: bool) {
        self.push(None, Body::Notice { text: text.into(), error });
    }

    pub fn observe(&mut self, message: &Incoming) {
        match message {
            Incoming::Stream(StreamKind::Partial, raw) => self.partial(raw),
            Incoming::Stream(StreamKind::Assistant, raw) => self.assistant(raw),
            Incoming::Stream(StreamKind::User, raw) => self.user_message(raw),
            Incoming::Stream(StreamKind::Result, raw) => self.result(raw),
            Incoming::Stream(StreamKind::System(subtype), raw) => self.system(subtype, raw),
            Incoming::Unknown(raw) => {
                let kind = raw.get("type").and_then(Value::as_str).unwrap_or("?");
                if !QUIET.contains(&kind) {
                    self.notice(format!("Unrecognised message from Claude Code: {kind}"), false);
                }
            }
            _ => {}
        }
    }

    fn record(&mut self, record: &Value) {
        match record.get("type").and_then(Value::as_str) {
            Some("assistant") => self.assistant(record),
            Some("user") => self.user_message(record),
            _ => {}
        }
    }

    fn time(&self) -> Option<u64> {
        match self.clock {
            Clock::Now => Some(now_ms()),
            Clock::Saved(time) => time,
        }
    }

    fn push(&mut self, parent: Option<String>, body: Body) -> u64 {
        self.revision += 1;
        let seq = self.next_seq;
        self.next_seq += 1;
        if let Body::Tool { id, .. } = &body {
            self.tools.insert(id.clone(), seq);
        }
        let at = self.time();
        self.items.push_back((self.revision, Item { seq, parent, body, at, ended: None }));
        if self.items.len() > MAX_ITEMS
            && let Some((_, Item { body: Body::Tool { id, .. }, .. })) = self.items.pop_front()
        {
            self.tools.remove(&id);
        }
        seq
    }

    fn change(&mut self, seq: u64, edit: impl FnOnce(&mut Body)) {
        self.change_item(seq, |item| edit(&mut item.body));
    }

    fn change_item(&mut self, seq: u64, edit: impl FnOnce(&mut Item)) {
        let first = self.items.front().map_or(0, |(_, item)| item.seq);
        let Some(index) = seq.checked_sub(first) else { return };
        if let Some((revision, item)) = self.items.get_mut(index as usize) {
            self.revision += 1;
            *revision = self.revision;
            edit(item);
        }
    }

    fn partial(&mut self, raw: &Value) {
        let parent = parent(raw);
        let Some(event) = raw.get("event") else { return };
        let index = event.get("index").and_then(Value::as_u64).unwrap_or(0);
        match event.get("type").and_then(Value::as_str) {
            Some("message_start") => drop(self.open.remove(&parent)),
            Some("content_block_start") => {
                let block = event.get("content_block").unwrap_or(&Value::Null);
                let body = match block.get("type").and_then(Value::as_str) {
                    Some("text") => Body::Text { text: String::new(), done: false },
                    Some("thinking") => Body::Thinking { text: String::new(), done: false },
                    Some("tool_use") => {
                        let Some((id, name)) = tool_name(block) else { return };
                        Body::Tool { id, name, input: json!({}), output: None, failed: false }
                    }
                    _ => return,
                };
                let seq = self.push(parent.clone(), body);
                self.open.entry(parent).or_default().push(Open { index, seq });
            }
            Some("content_block_delta") => {
                let delta = event.get("delta").unwrap_or(&Value::Null);
                let added = delta.get("text").or_else(|| delta.get("thinking"));
                let Some(added) = added.and_then(Value::as_str) else { return };
                let open = self.open.get(&parent).into_iter().flatten();
                let Some(seq) = open.rev().find(|open| open.index == index).map(|open| open.seq)
                else {
                    return;
                };
                self.change(seq, |body| {
                    if let Body::Text { text, done: false } | Body::Thinking { text, done: false } =
                        body
                    {
                        text.push_str(added);
                    }
                });
            }
            _ => {}
        }
    }

    /// A complete message. Its blocks replace the ones that were streamed.
    fn assistant(&mut self, raw: &Value) {
        let parent = parent(raw);
        for block in raw.pointer("/message/content").and_then(Value::as_array).into_iter().flatten()
        {
            let text =
                |key: &str| clamp(block.get(key).and_then(Value::as_str).unwrap_or_default());
            let body = match block.get("type").and_then(Value::as_str) {
                Some("text") => Body::Text { text: text("text"), done: true },
                Some("thinking") => Body::Thinking { text: text("thinking"), done: true },
                Some("tool_use") => {
                    let Some((id, name)) = tool_name(block) else { continue };
                    let mut input = block.get("input").cloned().unwrap_or_default();
                    clamp_all(&mut input);
                    if let Some(seq) = self.tools.get(&id).copied() {
                        let at = self.time();
                        self.change_item(seq, |item| {
                            if let Body::Tool { input: slot, .. } = &mut item.body {
                                *slot = input;
                                // Until now Claude was writing the input. The call begins here.
                                item.at = at;
                            }
                        });
                        continue;
                    }
                    Body::Tool { id, name, input, output: None, failed: false }
                }
                _ => continue,
            };
            match self.take_open(&parent, &body) {
                Some(seq) => self.change(seq, |slot| {
                    // Streamed thinking can be fuller than the final, shortened version.
                    if let (Body::Thinking { text, done }, Body::Thinking { text: last, .. }) =
                        (&mut *slot, &body)
                        && last.is_empty()
                    {
                        let _ = text;
                        *done = true;
                        return;
                    }
                    *slot = body;
                }),
                None => drop(self.push(parent.clone(), body)),
            }
        }
    }

    /// The oldest unfinished row of the same kind.
    fn take_open(&mut self, parent: &Option<String>, body: &Body) -> Option<u64> {
        let first = self.items.front().map_or(0, |(_, item)| item.seq);
        let items = &self.items;
        let open = self.open.get_mut(parent)?;
        let same = |open: &Open| {
            let row = open.seq.checked_sub(first).and_then(|index| items.get(index as usize));
            row.is_some_and(|(_, item)| {
                std::mem::discriminant(&item.body) == std::mem::discriminant(body)
            })
        };
        let position = open.iter().position(same)?;
        Some(open.remove(position).seq)
    }

    fn user_message(&mut self, raw: &Value) {
        let flag = |key: &str| raw.get(key).and_then(Value::as_bool) == Some(true);
        let content = raw.pointer("/message/content").unwrap_or(&Value::Null);
        let mut text = content.as_str().unwrap_or_default().to_owned();
        let mut images = 0;
        for block in content.as_array().into_iter().flatten() {
            match block.get("type").and_then(Value::as_str) {
                Some("tool_result") => self.tool_result(block),
                Some("text") => {
                    text.push_str(block.get("text").and_then(Value::as_str).unwrap_or_default());
                    text.push('\n');
                }
                Some("image") => images += 1,
                _ => {}
            }
        }
        if let Some(output) = between(&text, "local-command-stdout") {
            return self.notice(output.trim(), false);
        }
        // The CLI reports a finished background task in the user's name.
        if let Some(task) = between(&text, "task-notification") {
            let done = between(task, "status") == Some("completed");
            return self.notice(if done { "@taskFinished" } else { "@taskFailed" }, !done);
        }
        // Our own messages were added when they were sent, and come back as replays.
        if flag("isReplay") || flag("isSynthetic") || parent(raw).is_some() {
            return;
        }
        let text = readable(&text);
        // The CLI writes this in the user's name when a turn is stopped.
        if text.starts_with("[Request interrupted by user") {
            return self.notice(INTERRUPTED, false);
        }
        if !text.is_empty() || images > 0 {
            let id = raw.get("uuid").and_then(Value::as_str).map(str::to_owned);
            self.push(None, Body::User { id, text: clamp(&text), images });
        }
    }

    fn tool_result(&mut self, block: &Value) {
        let id = block.get("tool_use_id").and_then(Value::as_str).unwrap_or_default();
        let Some(seq) = self.tools.get(id).copied() else { return };
        let content = block.get("content").unwrap_or(&Value::Null);
        let mut text = content.as_str().unwrap_or_default().to_owned();
        for part in content.as_array().into_iter().flatten() {
            match part.get("text").and_then(Value::as_str) {
                Some(part) => text.push_str(part),
                None => text.push_str("[image]"),
            }
            text.push('\n');
        }
        let is_error = block.get("is_error").and_then(Value::as_bool) == Some(true);
        let ended = self.time();
        self.change_item(seq, |item| {
            if let Body::Tool { output, failed, .. } = &mut item.body {
                *output = Some(clamp(text.trim_end()));
                *failed = is_error;
                item.ended = ended;
            }
        });
    }

    fn result(&mut self, raw: &Value) {
        self.finish_open();
        if raw.get("is_error").and_then(Value::as_bool) == Some(true) {
            let subtype = raw.get("subtype").and_then(Value::as_str).unwrap_or("error");
            let text = raw.get("result").and_then(Value::as_str).unwrap_or(subtype);
            let last = self.items.back().map(|(_, item)| &item.body);
            let stopped = matches!(last, Some(Body::Notice { text, .. }) if text == INTERRUPTED);
            if !(stopped && subtype == "error_during_execution") {
                self.notice(text, true);
            }
        }
    }

    fn system(&mut self, subtype: &str, raw: &Value) {
        match subtype {
            "compact_boundary" => self.notice("@compacted", false),
            "api_retry" => {
                // Retries come in bursts. One row is enough.
                let text = "@retrying";
                let last = self.items.back().map(|(_, item)| &item.body);
                if !matches!(last, Some(Body::Notice { text: last, .. }) if last == text) {
                    self.notice(text, false);
                }
            }
            "informational" => {
                if let Some(text) = raw.get("content").and_then(Value::as_str) {
                    self.notice(text, false);
                }
            }
            _ => {}
        }
    }

    fn finish_open(&mut self) {
        let open: Vec<u64> = self.open.drain().flat_map(|(_, open)| open).map(|o| o.seq).collect();
        for seq in open {
            self.change(seq, |body| {
                if let Body::Text { done, .. } | Body::Thinking { done, .. } = body {
                    *done = true;
                }
            });
        }
    }

    /// Ends rows that will not be completed because the process stopped.
    pub fn interrupted(&mut self) {
        self.finish_open();
        let waiting = self.items.iter().filter_map(|(_, item)| match &item.body {
            Body::Tool { output: None, .. } => Some(item.seq),
            _ => None,
        });
        for seq in waiting.collect::<Vec<_>>() {
            self.change(seq, |body| {
                if let Body::Tool { output, failed, .. } = body {
                    *output = Some("Stopped before it finished.".into());
                    *failed = true;
                }
            });
        }
    }
}

fn parent(raw: &Value) -> Option<String> {
    raw.get("parent_tool_use_id")?.as_str().map(str::to_owned)
}

fn tool_name(block: &Value) -> Option<(String, String)> {
    let text = |key: &str| block.get(key).and_then(Value::as_str).map(str::to_owned);
    Some((text("id")?, text("name")?))
}

/// Removes the parts of a message that the CLI or an editor added for Claude.
fn readable(text: &str) -> String {
    if let Some(name) = between(text, "command-name") {
        let arguments = between(text, "command-args").unwrap_or_default();
        return format!("{name} {arguments}").trim().to_owned();
    }
    let mut text = text.to_owned();
    for tag in ["system-reminder", "ide_opened_file", "ide_selection", "local-command-caveat"] {
        let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
        while let Some((before, rest)) = text.split_once(&open) {
            let after = rest.split_once(&close).map_or("", |(_, after)| after);
            text = format!("{before}{after}");
        }
    }
    text.trim().to_owned()
}

fn between<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let (_, rest) = text.split_once(&format!("<{tag}>"))?;
    Some(rest.split_once(&format!("</{tag}>"))?.0)
}

fn clamp(text: &str) -> String {
    if text.len() <= MAX_TEXT {
        return text.to_owned();
    }
    let end = text.floor_char_boundary(MAX_TEXT);
    format!(
        "{}\n… shortened, {} KB in total",
        text.get(..end).unwrap_or_default(),
        text.len() / 1024
    )
}

fn clamp_all(value: &mut Value) {
    match value {
        Value::String(text) if text.len() > MAX_TEXT => *text = clamp(text),
        Value::Array(list) => list.iter_mut().for_each(clamp_all),
        Value::Object(map) => map.values_mut().for_each(clamp_all),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kk_proto::parse_line;

    fn feed(transcript: &mut Transcript, messages: &[Value]) {
        for message in messages {
            transcript.observe(&parse_line(message.to_string().as_bytes()).unwrap());
        }
    }

    fn bodies(transcript: &Transcript) -> Vec<Body> {
        transcript.items.iter().map(|(_, item)| item.body.clone()).collect()
    }

    fn event(event: Value) -> Value {
        json!({"type": "stream_event", "parent_tool_use_id": null, "event": event})
    }

    #[test]
    fn streamed_text_and_tools_are_not_duplicated_by_the_final_message() {
        let mut transcript = Transcript::default();
        feed(
            &mut transcript,
            &[
                event(json!({"type": "message_start", "message": {"id": "m"}})),
                event(
                    json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
                ),
                event(
                    json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "He"}}),
                ),
                event(
                    json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "llo"}}),
                ),
            ],
        );
        assert_eq!(bodies(&transcript), [Body::Text { text: "Hello".into(), done: false }]);
        feed(
            &mut transcript,
            &[
                json!({"type": "assistant", "message": {"id": "m", "content": [{"type": "text", "text": "Hello."}]}}),
                event(json!({"type": "content_block_stop", "index": 0})),
                event(
                    json!({"type": "content_block_start", "index": 1, "content_block": {"type": "tool_use", "id": "t", "name": "Bash"}}),
                ),
                json!({"type": "assistant", "message": {"id": "m", "content": [{"type": "tool_use", "id": "t", "name": "Bash", "input": {"command": "ls"}}]}}),
                json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t", "content": [{"type": "text", "text": "a.txt"}]}]}}),
            ],
        );
        assert_eq!(
            bodies(&transcript),
            [
                Body::Text { text: "Hello.".into(), done: true },
                Body::Tool {
                    id: "t".into(),
                    name: "Bash".into(),
                    input: json!({"command": "ls"}),
                    output: Some("a.txt".into()),
                    failed: false
                },
            ]
        );
    }

    #[test]
    fn rows_know_when_they_began_and_ended() {
        let tool = json!({"type": "assistant", "timestamp": "2026-12-24T19:14:11.908Z", "message":
            {"content": [{"type": "tool_use", "id": "t", "name": "Bash", "input": {}}]}});
        let result = json!({"type": "user", "timestamp": "2026-12-24T19:14:15.408Z", "message":
            {"content": [{"type": "tool_result", "tool_use_id": "t", "content": "ok"}]}});
        let undated = json!({"type": "user", "message": {"content": "hello"}});
        let mut transcript = Transcript::default();
        transcript.load(&[tool, result, undated], None);
        let times = |at: usize| (transcript.items[at].1.at, transcript.items[at].1.ended);
        assert_eq!(times(0), (Some(1_798_139_651_908), Some(1_798_139_655_408)));
        assert_eq!(times(1), (None, None), "an old row without a time must not look new");

        let before = now_ms();
        transcript.user("a", "new", 0);
        assert!(transcript.items[2].1.at >= Some(before));
    }

    #[test]
    fn only_changes_are_sent_and_clearing_resets() {
        let mut transcript = Transcript::default();
        transcript.user("a", "one", 0);
        let first = transcript.changes_since(None).unwrap();
        assert!(first.reset && first.items.len() == 1);
        assert_eq!(transcript.changes_since(Some(first.revision)), None);
        transcript.user("b", "two", 0);
        let second = transcript.changes_since(Some(first.revision)).unwrap();
        assert!(!second.reset && second.items.len() == 1);
        transcript.clear();
        let third = transcript.changes_since(Some(second.revision)).unwrap();
        assert!(third.reset && third.items.is_empty());
    }

    #[test]
    fn rows_stay_addressable_after_old_ones_are_dropped() {
        let mut transcript = Transcript::default();
        for number in 0..MAX_ITEMS + 50 {
            transcript.user("a", &number.to_string(), 0);
        }
        feed(
            &mut transcript,
            &[
                json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "t", "name": "X", "input": {}}]}}),
                json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t", "content": "done"}]}}),
            ],
        );
        assert_eq!(transcript.items.len(), MAX_ITEMS);
        assert!(matches!(
            bodies(&transcript).last(),
            Some(Body::Tool { output: Some(output), .. }) if output == "done"
        ));
    }

    #[test]
    fn a_task_report_is_not_shown_as_something_the_user_said() {
        let mut transcript = Transcript::default();
        let report = "<task-notification><status>completed</status></task-notification>";
        feed(
            &mut transcript,
            &[json!({"type": "user", "message": {"content": [{"type": "text", "text": report}]}})],
        );
        assert!(matches!(
            bodies(&transcript).last(),
            Some(Body::Notice { text, .. }) if text == "@taskFinished"
        ));
    }

    #[test]
    fn added_context_is_removed_from_user_messages() {
        assert_eq!(readable("<ide_opened_file>x</ide_opened_file>fix it"), "fix it");
        assert_eq!(
            readable("<command-name>/model</command-name><command-args>opus</command-args>"),
            "/model opus"
        );
        assert_eq!(readable("<system-reminder>x</system-reminder>"), "");
    }
}
