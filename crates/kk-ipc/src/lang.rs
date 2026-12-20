//! Language servers: what the editor asks and what it gets. Lines and columns count from 0, and
//! columns count UTF-16 units, as in the editor.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS,
)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Spot {
    pub line: u32,
    pub column: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Span {
    pub from: Spot,
    pub to: Spot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

/// An error or a remark about a part of a file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Problem {
    pub span: Span,
    pub severity: Severity,
    pub text: String,
    /// Who found it, with its code, such as `ts 2322`.
    pub source: String,
    /// Something unused, which is shown paler.
    pub unused: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum ServerPhase {
    Starting,
    Ready,
    /// Stopped because it was not used. It starts again when it is needed.
    Asleep,
    /// Not on this PC. `note` says what would be installed.
    Missing,
    Installing,
    Failed,
}

/// The language server for one kind of file in one project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct LanguageServer {
    pub project: String,
    /// Such as `rust`.
    pub language: String,
    pub phase: ServerPhase,
    /// What it is doing, what went wrong, or what would be installed.
    pub note: Option<String>,
    pub memory_mb: u32,
    /// Characters after which it has something to suggest.
    pub triggers: Vec<String>,
    /// Characters after which it can explain the parameters of a call.
    pub call_triggers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "ask", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum CodeAsk {
    /// Returns `Suggestions`.
    Complete {
        at: Spot,
        trigger: Option<String>,
    },
    /// Returns `SuggestionMore` for one of the suggestions.
    More {
        list: u32,
        index: u32,
    },
    /// Returns Markdown, or null.
    Hover {
        at: Spot,
    },
    /// Returns `CallHelp`, or null.
    Call {
        at: Spot,
    },
    /// These return lists of `CodePlace`.
    Definition {
        at: Spot,
    },
    TypeDefinition {
        at: Spot,
    },
    Implementations {
        at: Spot,
    },
    References {
        at: Spot,
    },
    /// Returns lists of `FileEdits`, which the window applies.
    Rename {
        at: Spot,
        name: String,
    },
    Format {
        tab: u32,
        spaces: bool,
    },
    /// Returns `Fixes`.
    Fixes {
        span: Span,
    },
    /// Returns a list of `FileEdits`.
    Fix {
        list: u32,
        index: u32,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Suggestions {
    pub list: u32,
    pub items: Vec<Suggestion>,
    /// Typing more may bring others.
    pub more: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Suggestion {
    pub index: u32,
    pub label: String,
    pub detail: String,
    /// Such as `function`.
    pub kind: String,
    /// What is compared with the typed text.
    pub filter: String,
    pub insert: String,
    /// `insert` has places to fill in, such as `${1:name}`.
    pub snippet: bool,
    /// What is replaced. Without it, the word before the cursor.
    pub span: Option<Span>,
    pub deprecated: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct SuggestionMore {
    pub detail: String,
    /// Markdown.
    pub text: String,
    /// Changes elsewhere in the file, such as an import.
    pub edits: Vec<CodeEdit>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct CallHelp {
    pub label: String,
    /// The parameter being written, as a part of `label`.
    pub from: u32,
    pub to: u32,
    /// Markdown.
    pub text: String,
}

/// A place in a file. Files outside the project have their full path, with `/`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct CodePlace {
    pub path: String,
    pub span: Span,
    /// The text of its first line.
    pub line: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct CodeEdit {
    pub span: Span,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct FileEdits {
    pub path: String,
    pub edits: Vec<CodeEdit>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Fixes {
    pub list: u32,
    pub titles: Vec<String>,
}
