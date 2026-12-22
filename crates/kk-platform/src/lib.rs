//! All unsafe Win32 code lives here: job objects, contained process start, pseudo consoles,
//! the Recycle Bin, memory figures, the screen, mouse and keyboard.

pub mod desktop;
mod job;
mod keys;
mod memory;
mod parakeet;
mod pipe;
mod process;
mod pty;
mod recycle;
mod time;

pub use job::{Job, JobStats};
pub use keys::start_voice_typing;
pub use memory::{SystemMemory, system_memory};
pub use parakeet::Parakeet;
pub use pipe::create_private_pipe;
pub use process::{ContainedChild, child_counts, reveal, spawn_contained, spawn_detached};
pub use pty::{Pty, Started, spawn_pty};
pub use recycle::recycle;
pub use time::local_time;
