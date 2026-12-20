//! Terminals of projects: which program runs where.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use kk_ipc::Shell;
use kk_term::{Program, shells};
use serde_json::Value;

use crate::host::{Host, reply};

/// The size until a window says how much room there is.
const SIZE: (u16, u16) = (100, 30);

/// A folder inside a project. Nothing in `inner` can lead out of it.
fn folder_in(project: &str, inner: Option<&str>) -> Result<PathBuf, String> {
    let inner = Path::new(inner.unwrap_or_default());
    if !inner.components().all(|part| matches!(part, Component::Normal(_))) {
        return Err("This folder is not in the project.".into());
    }
    let folder = Path::new(project).join(inner);
    if !folder.is_dir() {
        return Err(format!("The folder '{}' is missing.", folder.display()));
    }
    Ok(folder)
}

impl Host {
    /// Keeps the list of terminals that windows see up to date.
    pub async fn show_terminals(self: Arc<Self>) {
        loop {
            self.terminals.changed.notified().await;
            let terminals = self.terminals.list();
            self.board.update(|state| state.terminals = terminals);
            // Some programs change their title many times a second.
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub async fn shells(&self) -> Result<Value, String> {
        let found = tokio::task::spawn_blocking(shells).await.map_err(|error| error.to_string())?;
        reply(found.into_iter().map(|(shell, _)| shell).collect::<Vec<Shell>>())
    }

    pub async fn open_terminal(
        &self,
        project: &str,
        shell: Option<String>,
        folder: Option<String>,
        size: (u16, u16),
    ) -> Result<Value, String> {
        let project = self.project(project)?;
        if !project.trusted {
            return Err("Trust this folder first.".into());
        }
        let terminals = self.terminals.clone();
        let open = move || {
            let folder = folder_in(&project.folder, folder.as_deref())?;
            let mut found = shells();
            // A shell that was removed since it was chosen is replaced by the default.
            let at = found.iter().position(|(other, _)| Some(&other.id) == shell.as_ref());
            if found.is_empty() {
                return Err("No shell was found on this PC.".to_owned());
            }
            let (_, program) = found.swap_remove(at.unwrap_or(0));
            let opened = terminals.open(&project.id, &program, &folder, size);
            opened.map_err(|error| error.to_string())
        };
        reply(tokio::task::spawn_blocking(open).await.map_err(|error| error.to_string())??)
    }

    /// Opens Claude's own interface in a terminal.
    pub async fn terminal(&self, session: &str, sign_in: bool) -> Result<Value, String> {
        let (pane, project) = (self.pane(session)?, self.project_of(session)?);
        let resume = pane.conversation.map(|id| format!("--resume={id}"));
        let args = match resume {
            _ if sign_in => vec!["auth".into(), "login".into()],
            // A copy, because two programs must not write to one conversation.
            Some(resume) => vec![resume, "--fork-session".into()],
            None => Vec::new(),
        };
        let program = Program {
            name: "Claude".into(),
            path: self.cli().await?.path,
            args,
            variables: Vec::new(),
            shell: false,
        };
        let terminals = self.terminals.clone();
        let open = move || {
            let folder = folder_in(&project.folder, None)?;
            let opened = terminals.open(&project.id, &program, &folder, SIZE);
            opened.map_err(|error| error.to_string())
        };
        reply(tokio::task::spawn_blocking(open).await.map_err(|error| error.to_string())??)
    }

    pub async fn close_terminal(&self, id: u32) -> Result<Value, String> {
        let terminals = self.terminals.clone();
        let close = tokio::task::spawn_blocking(move || terminals.close(id));
        let closed = close.await.map_err(|error| error.to_string())?;
        closed.map(|()| Value::Null).map_err(|error| error.to_string())
    }

    /// Ends the terminals of a project, or all.
    pub async fn close_terminals(&self, project: Option<String>) {
        let terminals = self.terminals.clone();
        let close = move || terminals.close_all(project.as_deref());
        let _ = tokio::task::spawn_blocking(close).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminals_open_only_inside_the_project() {
        let temp = std::env::temp_dir();
        let project = temp.to_string_lossy();
        assert!(folder_in(&project, None).is_ok());
        for inner in ["..", "a\\..\\..", "C:\\", "\\Windows", "C:x", "kk-missing-folder"] {
            assert!(folder_in(&project, Some(inner)).is_err(), "{inner}");
        }
    }
}
