//! Language servers: programs that understand code, one for each project and language in use.
//! They start when a file is opened and stop when nothing happens.

mod asks;
mod client;
mod known;
mod languages;
mod problems;
pub mod wire;

pub use known::{Language, on_path, run};
pub use languages::Languages;
pub use problems::FileProblems;
