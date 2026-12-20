//! Runs `claude.exe` and speaks its protocol: finding it, starting it, requests, life cycle.

pub mod facts;
pub mod history;
mod lines;
mod locate;
pub mod pages;
mod session;
mod state;
pub mod tool;

pub use locate::{CliBinary, LocateError, MINIMUM_VERSION, Version, locate};
pub use session::{Event, Launch, PermissionMode, SessionError, SessionHandle, start};
pub use state::{SessionState, StateTracker};
