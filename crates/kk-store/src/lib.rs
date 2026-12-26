//! What the app keeps on disk: one small state file and the action log.
//! Conversations are not stored here; the CLI's transcripts are the only copy.

mod log;

pub use log::{ActionLog, Wanted, list as list_actions, mask};

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use kk_ipc::{Breakpoint, PauseOn, Profile, Prompt, Sharing};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub projects: Vec<SavedProject>,
    pub sessions: Vec<SavedPane>,
    pub layout: Value,
    pub breakpoints: Vec<Breakpoint>,
    pub pause_on: PauseOn,
    pub prompts: Vec<Prompt>,
    /// Conversations the user put out of sight.
    pub archived: Vec<String>,
    /// Who uses the same process of an MCP server, where the user chose it.
    pub sharing: BTreeMap<String, Sharing>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedProject {
    pub id: String,
    pub folder: String,
    #[serde(default)]
    pub trusted: bool,
    #[serde(default)]
    pub profile: Profile,
    /// For a worktree: the project it belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The branch it was made with, which is also its name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default)]
    pub no_languages: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedPane {
    pub id: String,
    pub project: String,
    #[serde(default)]
    pub title: String,
    /// The CLI's id, once the conversation has one.
    #[serde(default)]
    pub conversation: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub draft: String,
    /// `None` uses the default of the user's settings.
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub no_thinking: bool,
    /// `None` follows Claude Code's own "on by default" setting. The older `chrome` key is not
    /// read: it said `false` for every session in which the user had chosen nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_chrome: Option<bool>,
    #[serde(default)]
    pub desktop: bool,
    /// The central session, which starts and watches the sessions of other projects.
    #[serde(default)]
    pub conductor: bool,
    /// The central session that started this one.
    #[serde(default)]
    pub led_by: Option<String>,
    /// The user went back to an earlier point. The next message continues from there.
    #[serde(default)]
    pub cut: Option<SavedCut>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedCut {
    /// Claude's last message that still counts.
    pub after: String,
    /// Where in the conversation's file the rest begins.
    pub offset: u64,
}

/// Where everything is. `KARKHANA_HOME` moves it, which tests use.
pub fn data_folder() -> PathBuf {
    if let Some(folder) = std::env::var_os("KARKHANA_HOME") {
        return folder.into();
    }
    let base = std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from);
    base.join("Karkhana")
}

pub struct StateFile {
    path: PathBuf,
}

impl StateFile {
    pub fn new(folder: &Path) -> Self {
        Self { path: folder.join("state.json") }
    }

    /// Reads the state. A damaged file is kept under another name and an empty state is used.
    pub fn load(&self) -> Saved {
        let Ok(bytes) = std::fs::read(&self.path) else { return Saved::default() };
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            tracing::error!(%error, "the state file is damaged");
            let _ = std::fs::rename(&self.path, self.path.with_extension("damaged.json"));
            Saved::default()
        })
    }

    /// Replaces the file in one step, so a crash leaves either the old or the new one.
    pub fn save(&self, state: &Saved) -> io::Result<()> {
        if let Some(folder) = self.path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let temporary = self.path.with_extension("tmp");
        std::fs::write(&temporary, serde_json::to_vec_pretty(state)?)?;
        std::fs::rename(temporary, &self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_survives_and_damage_is_set_aside() {
        let folder = std::env::temp_dir().join(format!("kk-store-{}", std::process::id()));
        let file = StateFile::new(&folder);
        assert_eq!(file.load(), Saved::default());
        let state = Saved {
            projects: vec![SavedProject {
                id: "p".into(),
                folder: "C:\\x".into(),
                trusted: true,
                profile: Profile::Auto,
                ..SavedProject::default()
            }],
            ..Saved::default()
        };
        file.save(&state).unwrap();
        assert_eq!(file.load(), state);
        std::fs::write(folder.join("state.json"), b"{broken").unwrap();
        assert_eq!(file.load(), Saved::default());
        assert!(folder.join("state.damaged.json").exists());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
