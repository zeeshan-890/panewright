use std::collections::HashSet;

use kk_proto::{HostRequest, Incoming, StreamKind};
use serde_json::Value;

/// States of a session whose process is running, plus `Ended`. See ARCHITECTURE.md section 4.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    Starting,
    Idle,
    Running,
    NeedsYou,
    Background,
    Ended,
}

/// Works out the state of a session from its messages. No I/O.
#[derive(Debug, Default)]
pub struct StateTracker {
    ready: bool,
    ended: bool,
    running: bool,
    background: u64,
    /// Unanswered approvals, by request id.
    waiting: HashSet<String>,
}

impl StateTracker {
    pub fn state(&self) -> SessionState {
        if self.ended {
            SessionState::Ended
        } else if !self.waiting.is_empty() {
            SessionState::NeedsYou
        } else if !self.ready {
            SessionState::Starting
        } else if self.running {
            SessionState::Running
        } else if self.background > 0 {
            SessionState::Background
        } else {
            SessionState::Idle
        }
    }

    /// Takes the `initialize` answer.
    pub fn initialized(&mut self, answer: &Value) {
        self.ready = true;
        if let Some(work) = answer.get("work_in_flight") {
            let count = |key| work.get(key).and_then(Value::as_u64).unwrap_or(0);
            self.background = count("background_tasks") + count("session_crons");
        }
    }

    pub fn message_sent(&mut self) {
        self.running = true;
    }

    pub fn answered(&mut self, request_id: &str) {
        self.waiting.remove(request_id);
    }

    pub fn ended(&mut self) {
        self.ended = true;
        self.waiting.clear();
    }

    pub fn observe(&mut self, message: &Incoming) {
        match message {
            Incoming::ControlRequest { id, request: HostRequest::CanUseTool(_) } => {
                self.waiting.insert(id.clone());
            }
            Incoming::ControlCancel { id } => {
                self.waiting.remove(id);
            }
            Incoming::Stream(StreamKind::Result, _) => self.running = false,
            Incoming::Stream(StreamKind::Partial | StreamKind::Assistant, _) => self.running = true,
            Incoming::Stream(StreamKind::System(subtype), raw) => match subtype.as_str() {
                "session_state_changed" => match raw.get("state").and_then(Value::as_str) {
                    Some("idle") => self.running = false,
                    Some("running") => self.running = true,
                    _ => {}
                },
                "background_tasks_changed" => {
                    let tasks = raw.get("tasks").and_then(Value::as_array);
                    // If the shape is unknown, assume work exists: never sleep by mistake.
                    // Ambient tasks are the CLI's own and last as long as the session.
                    let ambient = |task: &&Value| task.get("ambient") == Some(&true.into());
                    self.background = tasks
                        .map_or(1, |tasks| tasks.iter().filter(|t| !ambient(t)).count() as u64);
                }
                _ => {}
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kk_proto::parse_line;
    use serde_json::json;

    fn feed(tracker: &mut StateTracker, value: Value) {
        tracker.observe(&parse_line(value.to_string().as_bytes()).unwrap());
    }

    #[test]
    fn a_turn_with_an_approval() {
        let mut tracker = StateTracker::default();
        assert_eq!(tracker.state(), SessionState::Starting);
        tracker.initialized(&json!({"work_in_flight": {"background_tasks": 0}}));
        assert_eq!(tracker.state(), SessionState::Idle);
        tracker.message_sent();
        assert_eq!(tracker.state(), SessionState::Running);
        feed(
            &mut tracker,
            json!({"type": "control_request", "request_id": "q",
                   "request": {"subtype": "can_use_tool", "tool_name": "Bash"}}),
        );
        assert_eq!(tracker.state(), SessionState::NeedsYou);
        tracker.answered("q");
        assert_eq!(tracker.state(), SessionState::Running);
        feed(&mut tracker, json!({"type": "result", "subtype": "success"}));
        assert_eq!(tracker.state(), SessionState::Idle);
    }

    #[test]
    fn background_work_is_never_idle() {
        let mut tracker = StateTracker::default();
        tracker.initialized(&json!({"work_in_flight": {"session_crons": 1}}));
        assert_eq!(tracker.state(), SessionState::Background);
        let changed = |extra: Value| {
            let mut message = json!({"type": "system", "subtype": "background_tasks_changed"});
            message.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            message
        };
        feed(&mut tracker, changed(json!({"tasks": []})));
        assert_eq!(tracker.state(), SessionState::Idle);
        feed(&mut tracker, changed(json!({"tasks": [{"task_id": "a", "ambient": true}]})));
        assert_eq!(tracker.state(), SessionState::Idle);
        feed(&mut tracker, changed(json!({"unexpected": true})));
        assert_eq!(tracker.state(), SessionState::Background);
    }
}
