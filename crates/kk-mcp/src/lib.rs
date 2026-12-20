//! Runs each local MCP server once and shares it between all sessions.
//! See ARCHITECTURE.md section 5 and PROTOCOL.md section 6.

pub mod desktop;
mod discover;
mod pool;
mod process;

pub use discover::{Discovered, McpConfig, discover};
pub use pool::{Connection, Pool, ServerStatus};

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

/// How to start a server. Two sessions share a server when their specs are equal.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ServerSpec {
    pub command: String,
    pub args: Vec<String>,
    /// Can hold secrets, so it is never printed, logged or stored.
    pub env: BTreeMap<String, String>,
    pub folder: PathBuf,
    /// Who has this server for itself: a project's folder, a session's id, or nobody.
    pub owner: String,
}

impl fmt::Debug for ServerSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerSpec")
            .field("command", &self.command)
            .field("args", &self.args.len())
            .field("env", &self.env.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}
