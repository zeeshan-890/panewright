//! What the control centre needs besides sessions: the action log and saved prompts.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Which lines of the action log to show. Empty fields fit everything.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct ActionFilter {
    pub project: Option<String>,
    pub tool: Option<String>,
    /// Part of the tool's name or input, in any case.
    pub text: String,
    /// Milliseconds since 1970.
    #[ts(type = "number | null")]
    pub since: Option<u64>,
    /// Only what is older than this line's number. Continues a list.
    #[ts(type = "number | null")]
    pub before: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct LoggedAction {
    /// Identifies the line for `ActionFilter::before`.
    #[ts(type = "number")]
    pub at: u64,
    #[ts(type = "number")]
    pub time: u64,
    /// The project's folder, because the project may be gone.
    pub project: String,
    pub session: String,
    pub tool: String,
    pub input: String,
    pub outcome: String,
}

/// Newest first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Actions {
    pub list: Vec<LoggedAction>,
    pub more: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum Schedule {
    Every {
        minutes: u32,
    },
    /// At a time of the day, on some days of the week. Monday is 0.
    At {
        minute: u32,
        days: Vec<u8>,
    },
}

/// A message to use again, by hand or at set times.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(default, rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Prompt {
    /// Empty for a new one.
    pub id: String,
    pub name: String,
    pub text: String,
    /// `None` offers it in every project. A scheduled prompt needs one.
    pub project: Option<String>,
    pub schedule: Option<Schedule>,
    /// Continue the same conversation each time instead of starting a new one.
    pub same_session: bool,
    /// When it runs next, in milliseconds since 1970.
    #[ts(type = "number | null")]
    pub next: Option<u64>,
    /// A time at which it should have run but did not. The user decides what happens.
    #[ts(type = "number | null")]
    pub missed: Option<u64>,
    /// The session of the last scheduled run.
    pub session: Option<String>,
    /// Why the last scheduled run did not start.
    pub problem: Option<String>,
}
