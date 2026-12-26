//! Messages between the window and the host, and how they are framed on the pipe.
//! The TypeScript types in `ui/src/generated` come from here: `cargo test -p kk-ipc`.

mod control;
mod debug;
mod frame;
mod git;
mod lang;

pub use control::*;
pub use debug::*;
pub use git::*;
pub use lang::*;

pub use frame::{Frame, MAX_FRAME, read_any, read_frame, terminal_output, write_frame, write_raw};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

/// Raised when either side could misread the other. A mismatch is refused at connection.
pub const VERSION: u32 = 10;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ToHost {
    Hello { version: u32, token: String },
    Call { id: u64, call: Call },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum FromHost {
    Welcome { version: u32 },
    Reply { id: u64, result: Result<Value, String> },
    Event { event: HostEvent },
}

/// Everything the window can ask the host to do.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(tag = "call", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum Call {
    /// Returns the new project's id. The project starts untrusted.
    AddProject {
        folder: String,
    },
    TrustProject {
        project: String,
    },
    RemoveProject {
        project: String,
    },
    SetProfile {
        project: String,
        profile: Profile,
    },
    /// Language servers on or off for one project.
    SetLanguages {
        project: String,
        on: bool,
    },
    /// Makes a copy of the project's repository in its own folder and on its own branch, as a
    /// project of its own. Returns its id.
    AddWorktree {
        project: String,
        name: String,
    },
    /// Deletes such a copy. Refused if something in it is not committed, unless forced.
    RemoveWorktree {
        project: String,
        force: bool,
    },
    /// Returns `Actions`.
    ListActions {
        filter: ActionFilter,
    },
    /// Adds a prompt or replaces the one with the same id.
    SavePrompt {
        prompt: Prompt,
    },
    RemovePrompt {
        prompt: String,
    },
    /// Runs a prompt in its project now. Returns the session.
    RunPrompt {
        prompt: String,
    },
    /// Forgets that a prompt was missed or failed.
    SkipPrompt {
        prompt: String,
    },
    /// Puts a saved conversation out of sight, or back. `conversation` can also be the id of an
    /// open session, which is closed then.
    Archive {
        conversation: String,
        on: bool,
    },
    /// Returns the new session's id. `saved` continues an earlier conversation.
    OpenSession {
        project: String,
        saved: Option<String>,
    },
    CloseSession {
        session: String,
    },
    /// Sessions on screen. Only these receive conversation updates.
    Watch {
        sessions: Vec<String>,
    },
    Send {
        session: String,
        text: String,
        images: Vec<Image>,
    },
    Interrupt {
        session: String,
    },
    Decide {
        session: String,
        request: String,
        answer: Answer,
    },
    SetModel {
        session: String,
        model: String,
    },
    Wake {
        session: String,
    },
    Sleep {
        session: String,
    },
    Pin {
        session: String,
        pinned: bool,
    },
    SaveDraft {
        session: String,
        text: String,
    },
    /// Returns `HistoryPage`.
    Earlier {
        session: String,
        #[ts(type = "number")]
        before: u64,
    },
    /// Returns `Details`.
    Details {
        session: String,
    },
    /// Returns a list of `SavedSession`.
    ListSaved {
        project: String,
    },
    SaveLayout {
        layout: Value,
    },
    Rename {
        session: String,
        title: String,
    },
    /// Starts an empty conversation in the same session. The old one stays in the saved list.
    Clear {
        session: String,
    },
    /// `None` returns to the default of the user's settings.
    SetEffort {
        session: String,
        effort: Option<String>,
    },
    SetThinking {
        session: String,
        on: bool,
    },
    SetFast {
        session: String,
        on: bool,
    },
    /// Lets the session use the user's Chrome. Takes effect when its process starts again.
    SetChrome {
        session: String,
        on: bool,
    },
    /// Returns the id of the central session, which starts and watches the sessions of other
    /// projects. It is made the first time.
    OpenConductor,
    /// Lets the session see the screen and use mouse and keyboard.
    SetDesktop {
        session: String,
        on: bool,
    },
    /// Lets the session that uses the PC go on after the user paused it.
    ContinueDesktop,
    /// Takes a waiting message out of the queue. Returns `TakenBack`, or null if it was too late.
    TakeBack {
        session: String,
        message: String,
    },
    /// Lets a running command or agent of Claude go on in the background, so that Claude need
    /// not wait for it. Returns false if there was nothing to move.
    MoveToBackground {
        session: String,
        tool: String,
    },
    /// Stops the step under way, so that Claude reads the waiting messages now: this one and all
    /// others. Without this they are read when the step has ended. Returns false if too late.
    SendNow {
        session: String,
        message: String,
    },
    /// Returns `RewindPreview`.
    PreviewRewind {
        session: String,
        message: String,
    },
    /// Returns to the moment before a message was sent.
    Rewind {
        session: String,
        message: String,
        files: bool,
        conversation: bool,
    },
    /// Opens a new session that continues from before a message. Returns its id.
    Branch {
        session: String,
        message: String,
    },
    /// Returns `Page`. Wakes the session if needed.
    Page {
        session: String,
        topic: Topic,
        search: String,
    },
    /// Does something a `Page` offered. Returns `Done`.
    Act {
        session: String,
        act: Act,
    },
    /// Files of the project whose path contains the text. Returns a list of relative paths.
    FindFiles {
        project: String,
        text: String,
    },
    /// Returns `Listing`. An empty folder means the project's own.
    ListFolder {
        project: String,
        folder: String,
    },
    /// Returns `FileText`.
    ReadFile {
        project: String,
        path: String,
    },
    /// Returns a data address for the picture at a full path, for a file that Claude looked at.
    ReadPicture {
        path: String,
    },
    /// Returns the new version, or null if the file was changed by others. Then nothing is saved.
    WriteFile {
        project: String,
        path: String,
        saving: Saving,
    },
    /// Keeps text that is not saved yet, or forgets it.
    KeepUnsaved {
        project: String,
        path: String,
        unsaved: Option<Unsaved>,
    },
    CreatePath {
        project: String,
        path: String,
        folder: bool,
    },
    RenamePath {
        project: String,
        from: String,
        to: String,
    },
    /// Moves a file or folder to the Recycle Bin.
    DeletePath {
        project: String,
        path: String,
    },
    /// Shows a file or folder in Windows' File Explorer.
    RevealPath {
        project: String,
        path: String,
    },
    /// For each text, the file of the project it names, or null.
    CheckPaths {
        project: String,
        paths: Vec<String>,
    },
    /// Projects whose changes this window wants to know.
    WatchFiles {
        projects: Vec<String>,
    },
    /// Searches the text of files. Results arrive as `Found` events. Ends the search before it. An
    /// empty text only ends it.
    Search {
        search: u32,
        projects: Vec<String>,
        text: String,
        case: bool,
        word: bool,
        regex: bool,
    },
    /// Returns `Before`, or null if there is nothing to review.
    ReviewBefore {
        project: String,
        path: String,
    },
    /// Some changes of a file were accepted. The rest are compared with this text.
    AcceptPart {
        project: String,
        path: String,
        before: String,
    },
    /// Ends the review of a file, or of all files of a project.
    FinishReview {
        project: String,
        path: Option<String>,
    },
    /// Returns `Exported`. Also writes it to `path` if given.
    Export {
        session: String,
        path: Option<String>,
    },
    /// Opens Claude in a terminal: a copy of this conversation, or the sign-in. Returns the
    /// terminal's id.
    Terminal {
        session: String,
        sign_in: bool,
    },
    /// Returns a list of `Shell`, the default first.
    Shells,
    /// Returns the new terminal's id. `folder` is relative to the project's folder.
    OpenTerminal {
        project: String,
        shell: Option<String>,
        folder: Option<String>,
        columns: u16,
        rows: u16,
    },
    WriteTerminal {
        terminal: u32,
        text: String,
    },
    ResizeTerminal {
        terminal: u32,
        columns: u16,
        rows: u16,
    },
    CloseTerminal {
        terminal: u32,
    },
    /// Terminals on screen. Only these send their output. Those in `fresh` start from the
    /// beginning of what is kept.
    ViewTerminals {
        terminals: Vec<u32>,
        fresh: Vec<u32>,
    },
    /// Confirms output that was drawn. Too much unconfirmed output makes the program wait.
    SeenTerminal {
        terminal: u32,
        #[ts(type = "number")]
        to: u64,
    },
    /// Returns `GitStatus`, or null if the project is not in a repository.
    GitStatus {
        project: String,
    },
    /// Returns `GitSides`.
    GitCompare {
        project: String,
        path: String,
        from: Option<String>,
        compare: GitCompare,
    },
    /// Returns a list of `GitCommit`, newest first. `path` limits it to one file.
    GitHistory {
        project: String,
        skip: u32,
        path: Option<String>,
    },
    /// Returns `GitDetails`.
    GitDetails {
        project: String,
        id: String,
    },
    /// Returns a list of `GitBranch`, the last used first.
    GitBranches {
        project: String,
    },
    /// Returns a list of `GitStash`.
    GitStashes {
        project: String,
    },
    /// Returns `PullRequests`.
    PullRequests {
        project: String,
    },
    /// Returns a commit message written by Claude for what would be committed. Uses a little of
    /// the user's plan.
    SuggestMessage {
        project: String,
    },
    /// Returns what the user should read afterwards, such as an address, or null.
    Git {
        project: String,
        act: GitAct,
    },
    /// What is in an open file now, saved or not, for its language server.
    SyncText {
        project: String,
        path: String,
        text: String,
    },
    CloseText {
        project: String,
        path: String,
    },
    /// Asks the language server of an open file. What it returns depends on the question; null if
    /// there is no answer.
    Code {
        project: String,
        path: String,
        ask: CodeAsk,
    },
    /// Installs a missing language server.
    InstallServer {
        project: String,
        language: String,
    },
    RestartServer {
        project: String,
        language: String,
    },
    /// What can be debugged. Returns a list of `DebugConfig`. `path` is the open file.
    DebugConfigs {
        project: String,
        path: Option<String>,
    },
    /// Downloads a missing debugger. Returns when it is ready.
    InstallDebugger {
        project: String,
        kind: DebugKind,
    },
    /// Returns the id of the new `DebugSession`.
    StartDebug {
        project: String,
        config: String,
        path: Option<String>,
    },
    DebugAct {
        session: u32,
        act: DebugAct,
    },
    /// What it returns depends on the question.
    DebugAsk {
        session: u32,
        ask: DebugAsk,
    },
    /// Replaces all breakpoints of a file.
    SetBreakpoints {
        project: String,
        path: String,
        breakpoints: Vec<Breakpoint>,
    },
    SetPauseOn {
        pause_on: PauseOn,
    },
    /// Stops every session now.
    StopAll,
    /// Ends the host and everything it runs.
    Quit,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Image {
    pub media_type: String,
    /// Base64.
    pub data: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum Answer {
    Allow {
        /// Accept the rules the CLI suggested, so it does not ask again.
        always: bool,
        /// Replaces the tool's input, for example to answer a question.
        input: Option<Value>,
    },
    Deny {
        message: String,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum Profile {
    #[default]
    Ask,
    Edits,
    Plan,
    Auto,
    Full,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "event", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum HostEvent {
    /// Everything except conversations. Sent whole whenever something in it changes.
    State { state: Box<State> },
    /// New and changed parts of one conversation. `reset` replaces what was there.
    Items {
        session: String,
        reset: bool,
        items: Vec<Item>,
        /// Where earlier history continues, if there is any.
        #[ts(type = "number | null")]
        earlier: Option<u64>,
    },
    /// Files of a watched project changed. With `all`, not every change is named.
    /// `git` means that the repository itself changed, such as its branch.
    Files { project: String, paths: Vec<String>, all: bool, git: bool },
    /// All problems of a file now. An empty list means that there are none any more.
    Problems { project: String, path: String, problems: Vec<Problem> },
    /// What a debugged program wrote. `reset` replaces what was there.
    DebugOutput { session: u32, reset: bool, list: Vec<DebugOutput> },
    /// More results of a search. `complete` is set at the end: whether everything was searched.
    Found { search: u32, project: String, files: Vec<FoundFile>, complete: Option<bool> },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct State {
    pub projects: Vec<Project>,
    pub sessions: Vec<Session>,
    pub terminals: Vec<Terminal>,
    /// Language servers of files that were opened.
    pub languages: Vec<LanguageServer>,
    /// Programs in the debugger, oldest first.
    pub debug: Vec<DebugSession>,
    pub breakpoints: Vec<Breakpoint>,
    pub pause_on: PauseOn,
    /// Files Claude changed that the user has not reviewed.
    pub reviews: Vec<Review>,
    pub layout: Value,
    pub prompts: Vec<Prompt>,
    /// The session that uses the screen, mouse and keyboard now.
    pub desktop: Option<DesktopUse>,
    pub usage: Option<Usage>,
    /// Memory of all sessions and shared servers.
    pub memory_mb: u32,
    pub free_mb: u32,
    pub shared_servers: u32,
    /// Why Claude Code cannot be used, if it cannot.
    pub problem: Option<String>,
    /// Sessions that the central session started, newest last. The window puts them in panes.
    pub arrivals: Vec<Arrival>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Arrival {
    /// Grows with every arrival, also across runs.
    #[ts(type = "number")]
    pub seq: u64,
    pub session: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct DesktopUse {
    pub session: String,
    /// The user touched the mouse or keyboard.
    pub paused: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub folder: String,
    pub trusted: bool,
    pub profile: Profile,
    /// For a copy made with `Call::AddWorktree`: the project it belongs to, and its branch.
    pub parent: Option<String>,
    pub branch: Option<String>,
    /// Whether language servers may run for it.
    pub languages: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum Phase {
    Asleep,
    Starting,
    Idle,
    Running,
    NeedsYou,
    Background,
    Crashed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Session {
    pub id: String,
    pub project: String,
    pub title: String,
    pub phase: Phase,
    /// What it is doing now, such as a tool name with its target.
    pub activity: Option<String>,
    /// When the phase began, in milliseconds since 1970.
    #[ts(type = "number")]
    pub since: u64,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub thinking: bool,
    pub fast: bool,
    pub chrome: bool,
    pub desktop: bool,
    /// The address of this session on claude.ai while Remote Control is on.
    pub remote: Option<String>,
    pub approvals: Vec<Approval>,
    /// Messages that Claude will read after the current step.
    pub waiting: Vec<Queued>,
    /// Agents and commands that run in the background.
    pub tasks: Vec<Task>,
    /// Percent of the context window in use.
    pub context: Option<u32>,
    /// When Claude's prompt cache ends. Until then, the next message costs less.
    #[ts(type = "number | null")]
    pub cache_until: Option<u64>,
    pub memory_mb: u32,
    pub pinned: bool,
    pub draft: String,
    /// The end of Claude's last answer.
    pub summary: Option<String>,
    /// What Claude suggests the user says next. Offered in the empty message box.
    pub suggestion: Option<String>,
    pub error: Option<String>,
    /// Counts finished turns, so the window can mark sessions as unread.
    pub turns: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Entry {
    pub name: String,
    pub folder: bool,
}

/// What is in a folder, sorted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Listing {
    pub entries: Vec<Entry>,
    /// The folder holds more than can be shown.
    pub more: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum FileKind {
    #[default]
    Text,
    Image,
    Binary,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum Encoding {
    #[default]
    Utf8,
    Utf8bom,
    Utf16le,
    Utf16be,
    /// Windows-1252, for old files that are not UTF-8.
    Western,
}

/// A file as the editor needs it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct FileText {
    pub kind: FileKind,
    /// With `\n` line ends. For an image, an address that contains it.
    pub text: String,
    /// Tells this version from others. Saving needs it.
    pub stamp: String,
    pub crlf: bool,
    pub encoding: Encoding,
    pub read_only: bool,
    /// The file is too large, so this is only its beginning.
    pub cut: bool,
    #[ts(type = "number")]
    pub size: u64,
    /// Text from an earlier time that was never saved.
    pub unsaved: Option<Unsaved>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Unsaved {
    pub text: String,
    /// The version it was written for.
    pub stamp: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Saving {
    pub text: String,
    /// The version the text is based on, or `None` for a new file.
    pub stamp: Option<String>,
    pub crlf: bool,
    pub encoding: Encoding,
    /// Save even if the file was changed meanwhile.
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct FoundFile {
    pub path: String,
    pub lines: Vec<FoundLine>,
    pub more: bool,
}

/// A line that fits a search, in three parts around the first match.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct FoundLine {
    pub line: u32,
    /// Where the match is in the whole line, in UTF-16 units from 0.
    pub column: u32,
    pub length: u32,
    pub before: String,
    pub text: String,
    pub after: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Review {
    pub project: String,
    pub path: String,
    /// Claude created the file.
    pub new: bool,
}

/// What a file was before Claude changed it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Before {
    /// `None` if there was no file.
    pub text: Option<String>,
}

/// A shell or other program in a terminal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Terminal {
    pub id: u32,
    pub project: String,
    /// The program, such as "PowerShell".
    pub name: String,
    /// What the program calls itself, if that says more.
    pub title: Option<String>,
    /// A development server that runs in it, such as `http://localhost:5173`.
    pub address: Option<String>,
    /// Whether a command is running, so that closing would interrupt it.
    pub running: bool,
    /// The exit code, if the program failed. Terminals that end well disappear.
    pub ended: Option<u32>,
    pub memory_mb: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Shell {
    pub id: String,
    pub name: String,
}

/// What a project's sessions can use. Asked for on demand because it is large.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Details {
    pub models: Vec<Model>,
    pub commands: Vec<SlashCommand>,
    pub agents: Vec<SlashCommand>,
    /// Why this account cannot use fast mode, if it cannot.
    pub fast_problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Queued {
    pub id: String,
    pub text: String,
    pub images: u32,
}

/// A waiting message that Claude will not read, to be edited in the message box.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct TakenBack {
    pub text: String,
    pub images: Vec<Image>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Task {
    pub id: String,
    /// The CLI's name for its type, such as `local_agent` or `local_bash`.
    pub kind: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Model {
    pub value: String,
    /// The full name that `value` stands for.
    pub resolved: String,
    pub name: String,
    pub note: String,
    pub efforts: Vec<String>,
    pub fast: bool,
    pub thinking_off: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct SlashCommand {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Approval {
    pub request: String,
    pub tool: String,
    pub input: Value,
    pub reason: Option<String>,
    /// Whether "always allow" is possible.
    pub can_always: bool,
    #[ts(type = "number")]
    pub since: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Usage {
    /// Percent of the 5-hour and weekly limits used.
    pub five_hour: Option<f64>,
    pub week: Option<f64>,
}

/// One row of a conversation. Rows are sorted by `seq`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Item {
    #[ts(type = "number")]
    pub seq: u64,
    /// The tool call of the subagent that produced this row.
    pub parent: Option<String>,
    pub body: Body,
    /// When it was written or began, in milliseconds since 1970. Missing if the CLI did not save it.
    #[ts(type = "number | null")]
    pub at: Option<u64>,
    /// When the tool call had its result.
    #[ts(type = "number | null")]
    pub ended: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum Body {
    /// `id` is missing for rows that cannot be returned to.
    User {
        id: Option<String>,
        text: String,
        images: u32,
    },
    Text {
        text: String,
        done: bool,
    },
    Thinking {
        text: String,
        done: bool,
    },
    Tool {
        id: String,
        name: String,
        input: Value,
        output: Option<String>,
        failed: bool,
    },
    Notice {
        text: String,
        error: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct HistoryPage {
    pub items: Vec<Item>,
    #[ts(type = "number | null")]
    pub earlier: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct SavedSession {
    pub id: String,
    pub title: String,
    #[ts(type = "number")]
    pub modified: u64,
    pub size_mb: u32,
    pub archived: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct RewindPreview {
    /// Whether files can be restored. `reason` says why not.
    pub files: bool,
    pub reason: Option<String>,
    pub changed: Vec<String>,
    pub added: u32,
    pub removed: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Exported {
    pub name: String,
    pub text: String,
}

/// Information the window can show about a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum Topic {
    Context,
    Usage,
    Status,
    Mcp,
    Hooks,
    Permissions,
    Instructions,
    Memory,
    Styles,
    Skills,
    Agents,
    Plugins,
    Chrome,
    Sandbox,
    Settings,
}

/// A list of facts with things to do about them. Texts that start with `@` are names of
/// translated texts; all others come from the CLI.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Page {
    pub sections: Vec<Section>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Section {
    pub title: String,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Row {
    pub label: String,
    pub value: String,
    pub note: String,
    /// Percent, shown as a bar.
    pub part: Option<f64>,
    /// The one in use, for rows that are choices.
    pub chosen: bool,
    pub acts: Vec<Act>,
    /// For MCP servers on this PC: who uses the same process.
    pub sharing: Option<Sharing>,
}

/// Who uses the same process of an MCP server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum Sharing {
    All,
    Project,
    Session,
    /// Claude Code starts it itself, once per session.
    Native,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "act", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum Act {
    Mcp {
        server: String,
        what: McpAct,
    },
    Share {
        server: String,
        sharing: Sharing,
    },
    Plugin {
        plugin: String,
        what: PluginAct,
        scope: Option<String>,
    },
    Style {
        name: String,
    },
    AddRule {
        rule: String,
        behavior: String,
        scope: String,
    },
    RemoveRule {
        rule: String,
        behavior: String,
        scope: String,
    },
    /// Opens a text file or folder in its usual program. A missing `.md` file is created.
    OpenPath {
        path: String,
    },
    StopTask {
        task: String,
    },
    TaskOutput {
        task: String,
    },
    Remote {
        on: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum McpAct {
    Enable,
    Disable,
    Reconnect,
    SignIn,
    SignOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum PluginAct {
    Enable,
    Disable,
    Install,
    Uninstall,
    Update,
}

/// What an `Act` produced, if anything.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Done {
    pub text: Option<String>,
    /// An address to open in the browser.
    pub url: Option<String>,
}

/// What dictation reports while the microphone is open.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum Dictated {
    Listening,
    /// What is being said now. It can still change.
    Guess {
        text: String,
    },
    /// A finished part.
    Said {
        text: String,
    },
    /// The last report. The microphone is closed.
    Ended {
        why: DictationEnd,
        detail: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum DictationEnd {
    Stopped,
    Silence,
    Limit,
    /// Windows' online speech recognition is switched off.
    Privacy,
    Microphone,
    Network,
    Failed,
}
