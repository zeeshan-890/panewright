//! The debugger. Lines count from 1, as the user sees them. Ids of threads, frames and variables
//! are texts, because several debug adapters can work on one session and use the same numbers.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum DebugKind {
    Python,
    Node,
    /// Rust, C and C++.
    Native,
}

/// Something that can be started with the debugger.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct DebugConfig {
    pub id: String,
    pub name: String,
    pub kind: DebugKind,
    /// From `.vscode/launch.json`.
    pub own: bool,
    /// Why it cannot start, if the debugger is missing: what would be installed.
    pub missing: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum DebugPhase {
    Building,
    Starting,
    Running,
    Paused,
    Ended,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct DebugSession {
    pub id: u32,
    pub project: String,
    pub name: String,
    pub phase: DebugPhase,
    pub threads: Vec<DebugThread>,
    /// The thread that is shown.
    pub thread: Option<String>,
    /// Why it paused, such as `breakpoint` or `exception`.
    pub reason: Option<String>,
    /// The message of an exception, or why the session ended.
    pub note: Option<String>,
    /// Of the shown thread, innermost first.
    pub frames: Vec<DebugFrame>,
    /// Counts pauses, so that the window knows when values are old.
    pub pauses: u32,
    pub memory_mb: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct DebugThread {
    pub id: String,
    pub name: String,
    pub paused: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct DebugFrame {
    pub id: String,
    pub name: String,
    /// In the project, or a full path with `/`. `None` if there is no source.
    pub path: Option<String>,
    pub line: u32,
    /// Code of a library or of the language itself.
    pub quiet: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Breakpoint {
    pub project: String,
    pub path: String,
    pub line: u32,
    pub enabled: bool,
    /// Pauses only if this is true.
    pub condition: Option<String>,
    /// Writes this instead of pausing. `{x}` shows a value.
    pub log: Option<String>,
    /// While debugging: the program cannot pause here.
    #[serde(default)]
    pub refused: bool,
}

/// When an error in the program pauses it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum PauseOn {
    Nothing,
    #[default]
    Uncaught,
    All,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "act", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum DebugAct {
    Continue,
    Pause,
    StepOver,
    StepIn,
    StepOut,
    Stop,
    Restart,
    /// Shows another thread.
    Thread {
        thread: String,
    },
    /// Removes an ended session from the list.
    Close,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "ask", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum DebugAsk {
    /// The groups of variables of a frame. Returns a list of `DebugValue`.
    Scopes { frame: String },
    /// The parts of a value. Returns a list of `DebugValue`.
    Inside { value: String },
    /// Returns a `DebugValue`. Without `show`, errors are normal, as for a word under the mouse.
    Evaluate { frame: Option<String>, text: String, show: bool },
    /// Returns the new `DebugValue`.
    Set { parent: String, name: String, text: String },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct DebugValue {
    pub name: String,
    pub value: String,
    pub kind: String,
    /// For looking inside, if it has parts.
    pub inside: Option<String>,
    /// Reading it takes long, so it is only opened by the user.
    pub slow: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum OutputKind {
    /// What the program writes.
    Output,
    Error,
    /// What the debugger says.
    Note,
    /// What the user asked, and the answer.
    Asked,
    Answer,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct DebugOutput {
    pub kind: OutputKind,
    pub text: String,
}
