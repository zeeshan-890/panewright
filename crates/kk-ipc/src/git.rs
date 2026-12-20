//! Version control.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// The state of a project's repository.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct GitStatus {
    /// The project's folder inside the repository, ending with `/`, or empty. All paths here are
    /// relative to the repository.
    pub inside: String,
    /// `None` while no branch is checked out.
    pub branch: Option<String>,
    /// The current commit, or `None` before the first one.
    pub commit: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub stashes: u32,
    /// The repository knows at least one server.
    pub remote: bool,
    /// What was begun and must be finished or given up.
    pub doing: Option<GitDoing>,
    pub files: Vec<GitFile>,
    /// There are more files than can be shown.
    pub more: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum GitDoing {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

/// A file with changes. The letters are those of Git: M, A, D, R, C, T.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct GitFile {
    pub path: String,
    /// The old name, if it was renamed.
    pub from: Option<String>,
    /// What the next commit will contain.
    pub staged: Option<char>,
    /// What it will not contain yet. `U` for a file that Git does not know.
    pub changed: Option<char>,
    pub conflict: bool,
}

/// Which two versions of a file are compared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "of", rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum GitCompare {
    /// What is staged, with the file on disk.
    Work,
    /// The last commit, with what is staged.
    Staged,
    /// A commit, with the one before it.
    Commit { id: String },
}

/// Two versions of a file, with `\n` line ends. `None` if it does not exist there.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct GitSides {
    pub before: Option<String>,
    pub after: Option<String>,
    /// One of them is not text, or too large to show.
    pub binary: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct GitCommit {
    pub id: String,
    pub parents: Vec<String>,
    pub author: String,
    /// Seconds since 1970.
    #[ts(type = "number")]
    pub time: i64,
    /// Branches and tags here.
    pub refs: Vec<String>,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct GitDetails {
    pub message: String,
    pub files: Vec<GitFile>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct GitBranch {
    pub name: String,
    /// On a server, such as `origin/main`.
    pub remote: bool,
    pub current: bool,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct GitStash {
    pub index: u32,
    #[ts(type = "number")]
    pub time: i64,
    pub text: String,
}

/// A pull request on GitHub.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct PullRequest {
    pub number: u32,
    pub title: String,
    pub author: String,
    pub branch: String,
    pub draft: bool,
    pub url: String,
    /// `None` while checks run or if there are none.
    pub passed: Option<bool>,
    pub approved: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct PullRequests {
    /// `gh` is not installed, not signed in, or the project is not on GitHub.
    pub problem: Option<String>,
    pub list: Vec<PullRequest>,
}

/// Things that change a repository.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "git", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum GitAct {
    Init,
    Stage {
        paths: Vec<String>,
    },
    Unstage {
        paths: Vec<String>,
    },
    /// Goes back to the staged version. What was on disk goes to the Recycle Bin.
    Discard {
        paths: Vec<String>,
    },
    /// Stages this text for a file, so that parts of it can be staged.
    StageText {
        path: String,
        text: String,
    },
    Commit {
        message: String,
        /// Include all changes, staged or not.
        all: bool,
        amend: bool,
    },
    Fetch,
    Pull,
    /// Also creates the branch on the server if it is not there yet.
    Push,
    Switch {
        branch: String,
    },
    CreateBranch {
        name: String,
    },
    DeleteBranch {
        name: String,
        /// Even if it contains commits that are nowhere else.
        force: bool,
    },
    Merge {
        branch: String,
    },
    /// Finishes a merge, rebase, cherry-pick or revert.
    Continue,
    Abort,
    /// Takes one side of a conflict for whole files.
    TakeSide {
        paths: Vec<String>,
        ours: bool,
    },
    Stash {
        message: String,
    },
    ApplyStash {
        index: u32,
        /// Remove it from the list if it fits.
        drop: bool,
    },
    DropStash {
        index: u32,
    },
    RevertCommit {
        id: String,
    },
    CherryPick {
        id: String,
    },
    /// Returns the address of the new pull request.
    CreatePullRequest {
        title: String,
        text: String,
        draft: bool,
    },
    CheckOutPullRequest {
        number: u32,
    },
}
