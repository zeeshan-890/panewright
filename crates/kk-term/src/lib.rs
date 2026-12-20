//! Terminals: shells in pseudo consoles, what they have drawn, and who is looking.
//! See ARCHITECTURE.md section 7, "Terminal output".

mod output;
mod scan;
mod shells;
mod terminal;

pub use output::Chunk;
pub use shells::{Program, shells};
pub use terminal::{TermError, Terminals};
