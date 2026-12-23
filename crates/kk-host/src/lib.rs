//! The process that owns all sessions. See ARCHITECTURE.md sections 2 to 6.

mod board;
mod code;
mod conductor;
mod debug;
mod files;
mod git;
mod host;
mod inside;
mod prompts;
mod server;
mod session;
mod terminals;
mod transcript;

pub use host::{Host, Options};
pub use server::{pipe_name, serve};

use kk_platform::Job;

/// On Windows, Tokio waits for a child's output on a blocking thread: two for each Claude session
/// and one for each MCP server, for as long as they run. With too few threads the next session
/// starts but is never heard. A waiting thread costs a few dozen kilobytes.
const BLOCKING_THREADS: usize = 512;

fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .max_blocking_threads(BLOCKING_THREADS)
        .enable_all()
        .build()
}

/// Runs the host until it has nothing left to do.
pub fn run() -> std::io::Result<()> {
    // Everything started from here ends with this process, even if it crashes.
    let _job = Job::contain_self()?;
    let data = kk_store::data_folder();
    let home = std::env::var_os("USERPROFILE").map(Into::into).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::NotFound, "the home folder is unknown")
    })?;
    let cli = std::env::var_os("KARKHANA_CLI").map(Into::into);
    let runtime = runtime()?;
    let result = runtime.block_on(async {
        let host = Host::start(Options { data: data.clone(), home, cli });
        serve(host, &data).await
    });
    runtime.shutdown_timeout(std::time::Duration::from_secs(2));
    // Dropping the job would end this process with an error code, so leave it to Windows.
    std::mem::forget(_job);
    result
}

#[cfg(test)]
mod tests {
    use std::process::Stdio;
    use std::time::Duration;

    use tokio::io::AsyncReadExt;
    use tokio::process::Command;

    /// Twenty sessions and the MCP servers must all be heard at the same time.
    #[test]
    fn silent_children_do_not_keep_others_from_being_heard() {
        super::runtime().unwrap().block_on(async {
            let mut silent = Vec::new();
            for _ in 0..50 {
                // Waits for input that never comes.
                let mut command = Command::new("findstr.exe");
                command.arg("x").stdin(Stdio::piped()).stdout(Stdio::piped());
                let mut child = kk_platform::spawn_contained(&mut command).unwrap();
                let mut output = child.child.stdout.take().unwrap();
                let reader = tokio::spawn(async move { output.read_u8().await });
                silent.push((child, reader));
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
            let mut command = Command::new("cmd.exe");
            command.args(["/c", "echo heard"]).stdout(Stdio::piped());
            let mut child = kk_platform::spawn_contained(&mut command).unwrap();
            let mut text = String::new();
            let mut output = child.child.stdout.take().unwrap();
            let read = output.read_to_string(&mut text);
            tokio::time::timeout(Duration::from_secs(10), read).await.unwrap().unwrap();
            assert_eq!(text.trim(), "heard");
        });
    }
}
