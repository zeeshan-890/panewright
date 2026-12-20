//! The debugger: which programs run in it, and what windows see of them.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kk_ipc::{Breakpoint, Call, DebugAct, FromHost, HostEvent};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::host::{Host, reply};
use crate::server::Outgoing;

/// Lets output and quick steps gather.
const GATHER: Duration = Duration::from_millis(33);

impl Host {
    /// Keeps what windows see of debugged programs up to date, and saves breakpoints.
    pub async fn show_debuggers(self: Arc<Self>) {
        let mut news = self.debuggers.news();
        loop {
            news.borrow_and_update();
            let sessions = self.debuggers.sessions();
            let (breakpoints, pause_on) = (self.debuggers.breakpoints(), self.debuggers.pause_on());
            self.save_breakpoints(&breakpoints, pause_on);
            self.board.update(|state| {
                state.debug = sessions;
                state.breakpoints = breakpoints;
                state.pause_on = pause_on;
            });
            tokio::time::sleep(GATHER).await;
            if news.changed().await.is_err() {
                return;
            }
        }
    }

    /// The folder of a project whose code may run.
    fn trusted_folder(&self, project: &str) -> Result<PathBuf, String> {
        let project = self.project(project)?;
        if !project.trusted {
            return Err("Trust this folder first.".into());
        }
        Ok(project.folder.into())
    }

    pub async fn debug(&self, call: Call) -> Result<Value, String> {
        match call {
            Call::DebugConfigs { project, path } => {
                let folder = self.trusted_folder(&project)?;
                reply(self.debuggers.configs(&folder, path.as_deref()).await)
            }
            Call::InstallDebugger { project, kind } => {
                let folder = self.trusted_folder(&project)?;
                self.debuggers.install(kind, &folder).await.map(|()| Value::Null)
            }
            Call::StartDebug { project, config, path } => {
                let folder = self.trusted_folder(&project)?;
                self.debuggers.start(&project, &folder, &config, path).await.and_then(reply)
            }
            Call::DebugAct { session, act } => {
                if act == DebugAct::Restart {
                    let sessions = self.debuggers.sessions();
                    let session = sessions.iter().find(|one| one.id == session);
                    self.trusted_folder(session.map_or("", |one| &one.project))?;
                }
                self.debuggers.act(session, act).await.map(|()| Value::Null)
            }
            Call::DebugAsk { session, ask } => self.debuggers.ask(session, ask).await,
            Call::SetBreakpoints { project, path, breakpoints } => {
                self.project(&project)?;
                self.debuggers.set_breakpoints(&project, &path, breakpoints);
                Ok(Value::Null)
            }
            Call::SetPauseOn { pause_on } => {
                self.debuggers.set_pause_on(pause_on);
                Ok(Value::Null)
            }
            _ => Err("not a call for the debugger".into()),
        }
    }
}

/// What is worth saving: whether a running program accepts it is not.
pub fn lasting(breakpoints: &[Breakpoint]) -> Vec<Breakpoint> {
    breakpoints.iter().map(|point| Breakpoint { refused: false, ..point.clone() }).collect()
}

/// Sends a window what debugged programs write.
pub async fn send_outputs(host: Arc<Host>, writer: mpsc::Sender<Outgoing>) {
    let mut news = host.debuggers.news();
    let mut seen = HashMap::new();
    loop {
        news.borrow_and_update();
        for (session, list, reset) in host.debuggers.outputs(&mut seen) {
            let event = HostEvent::DebugOutput { session, reset, list };
            if writer.send(Outgoing::Message(FromHost::Event { event })).await.is_err() {
                return;
            }
        }
        tokio::time::sleep(GATHER).await;
        if news.changed().await.is_err() {
            return;
        }
    }
}
