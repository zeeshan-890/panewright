use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use kk_files::Query;
use kk_ipc::{
    Call, DebugAct, FromHost, HostEvent, ToHost, VERSION, read_frame, terminal_output, write_frame,
    write_raw,
};
use kk_lsp::FileProblems;
use kk_platform::create_private_pipe;
use serde_json::Value;
use tokio::net::windows::named_pipe::NamedPipeServer;
use tokio::sync::{Semaphore, mpsc, watch};
use tokio::time::timeout;

use crate::board::Seen;
use crate::debug::send_outputs;
use crate::files::WindowFiles;
use crate::host::Host;

/// At most one update per screen frame or two. Slower windows get larger, rarer updates.
const UPDATE_INTERVAL: Duration = Duration::from_millis(33);
const ALONE_LIMIT: Duration = Duration::from_secs(20);
/// Calls of one window that may run side by side.
const MAX_SIDE_CALLS: usize = 64;
/// Lets terminal output gather, so that a fast program causes few large pieces.
const GATHER: Duration = Duration::from_millis(4);

/// What goes to a window.
pub enum Outgoing {
    Message(FromHost),
    Raw(Vec<u8>),
}

/// Calls that wait for a process, a file or a slow reply. They run on the side, so that they do
/// not hold up what the user types next. The order of all others is kept.
fn is_slow(call: &Call) -> bool {
    matches!(
        call,
        Call::Earlier { .. }
            | Call::ListSaved { .. }
            | Call::Page { .. }
            | Call::Act { .. }
            | Call::Export { .. }
            | Call::PreviewRewind { .. }
            | Call::Rewind { .. }
            | Call::Branch { .. }
            | Call::FindFiles { .. }
            | Call::ListFolder { .. }
            | Call::ReadFile { .. }
            | Call::ReadPicture { .. }
            | Call::CreatePath { .. }
            | Call::RenamePath { .. }
            | Call::DeletePath { .. }
            | Call::RevealPath { .. }
            | Call::CheckPaths { .. }
            | Call::ReviewBefore { .. }
            | Call::SetFast { .. }
            | Call::TakeBack { .. }
            | Call::SendNow { .. }
            | Call::MoveToBackground { .. }
            | Call::CloseSession { .. }
            | Call::RemoveProject { .. }
            | Call::GitStatus { .. }
            | Call::GitCompare { .. }
            | Call::GitHistory { .. }
            | Call::GitDetails { .. }
            | Call::GitBranches { .. }
            | Call::GitStashes { .. }
            | Call::PullRequests { .. }
            | Call::SuggestMessage { .. }
            | Call::Git { .. }
            | Call::AddWorktree { .. }
            | Call::RemoveWorktree { .. }
            | Call::ListActions { .. }
            | Call::RunPrompt { .. }
            | Call::Archive { .. }
            | Call::Code { .. }
            | Call::DebugConfigs { .. }
            | Call::InstallDebugger { .. }
            | Call::StartDebug { .. }
            | Call::DebugAct { act: DebugAct::Restart, .. }
            | Call::DebugAsk { .. }
            | Call::StopAll
            | Call::Terminal { .. }
            | Call::Shells
            | Call::OpenTerminal { .. }
            | Call::CloseTerminal { .. }
    )
}

/// Name of the pipe for a data folder, so that a test host never meets the real one.
pub fn pipe_name(data: &Path) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    data.to_string_lossy().to_lowercase().hash(&mut hasher);
    format!(r"\\.\pipe\karkhana-{:016x}", hasher.finish())
}

/// Serves windows until told to quit, or until no window and no work is left.
pub async fn serve(host: Arc<Host>, data: &Path) -> io::Result<()> {
    let name = pipe_name(data);
    // Fails if another host is running, before the token file is touched.
    let mut pipe = create_private_pipe(&name, true)?;
    let token = uuid::Uuid::new_v4().to_string();
    std::fs::create_dir_all(data)?;
    std::fs::write(data.join("host.token"), &token)?;

    let windows = Arc::new(AtomicUsize::new(0));
    let mut alone_since = Instant::now();
    let mut timer = tokio::time::interval(Duration::from_secs(2));
    loop {
        tokio::select! {
            connected = pipe.connect() => {
                let next = create_private_pipe(&name, false)?;
                let current = std::mem::replace(&mut pipe, next);
                if let Err(error) = connected {
                    tracing::warn!(%error, "a window could not connect");
                    continue;
                }
                let (host, token, windows) = (host.clone(), token.clone(), windows.clone());
                tokio::spawn(async move {
                    windows.fetch_add(1, Ordering::SeqCst);
                    if let Err(error) = connection(host, current, &token).await {
                        tracing::debug!(%error, "a window disconnected");
                    }
                    windows.fetch_sub(1, Ordering::SeqCst);
                });
            }
            _ = timer.tick() => {
                if windows.load(Ordering::SeqCst) > 0 || host.is_busy() {
                    alone_since = Instant::now();
                } else if alone_since.elapsed() >= ALONE_LIMIT {
                    break;
                }
            }
            () = host.quit.notified() => break,
        }
    }
    host.shut_down().await;
    let _ = std::fs::remove_file(data.join("host.token"));
    Ok(())
}

async fn connection(host: Arc<Host>, mut pipe: NamedPipeServer, token: &str) -> io::Result<()> {
    let hello = timeout(Duration::from_secs(5), read_frame(&mut pipe)).await??;
    let refused = |reason| Err(io::Error::new(io::ErrorKind::PermissionDenied, reason));
    match hello {
        ToHost::Hello { token: given, .. } if given != token => return refused("wrong token"),
        ToHost::Hello { version, .. } => {
            // The window compares the versions too, and can then replace an old host.
            write_frame(&mut pipe, &FromHost::Welcome { version: VERSION }).await?;
            if version != VERSION {
                return refused("different version");
            }
        }
        ToHost::Call { .. } => return refused("no greeting"),
    }

    let (mut input, mut output) = tokio::io::split(pipe);
    let (writer, mut lines) = mpsc::channel::<Outgoing>(64);
    let (watching, watched) = watch::channel(Vec::new());
    let updates = tokio::spawn(send_updates(host.clone(), watched, writer.clone()));
    static VIEWERS: AtomicU64 = AtomicU64::new(0);
    let viewer = VIEWERS.fetch_add(1, Ordering::Relaxed);
    let drawing = tokio::spawn(send_terminals(host.clone(), viewer, writer.clone()));
    let files = Arc::new(WindowFiles::new(host.clone(), writer.clone()));
    let watching_files = tokio::spawn(files.clone().tell_changes());
    let problems = tokio::spawn(send_problems(host.clone(), writer.clone()));
    let outputs = tokio::spawn(send_outputs(host.clone(), writer.clone()));
    let places = Arc::new(Semaphore::new(MAX_SIDE_CALLS));
    let writing = tokio::spawn(async move {
        while let Some(message) = lines.recv().await {
            match message {
                Outgoing::Message(message) => write_frame(&mut output, &message).await?,
                Outgoing::Raw(bytes) => write_raw(&mut output, &bytes).await?,
            }
        }
        io::Result::Ok(())
    });
    let result = loop {
        let (id, call) = match read_frame(&mut input).await {
            Ok(ToHost::Call { id, call }) => (id, call),
            Ok(ToHost::Hello { .. }) => continue,
            Err(error) => break Err(error),
        };
        let answer = move |result| Outgoing::Message(FromHost::Reply { id, result });
        match call {
            Call::Watch { sessions } => {
                watching.send_replace(sessions.clone());
                let (host, writer) = (host.clone(), writer.clone());
                tokio::spawn(async move {
                    host.show(&sessions).await;
                    let _ = writer.send(answer(Ok(Value::Null))).await;
                });
            }
            Call::Search { search, projects, text, case, word, regex } => {
                let (files, writer) = (files.clone(), writer.clone());
                tokio::spawn(async move {
                    let query = Query { text, case, word, regex };
                    let result = files.search(search, projects, query).await;
                    let _ = writer.send(answer(result)).await;
                });
            }
            call if is_slow(&call) => {
                let (host, writer) = (host.clone(), writer.clone());
                let place = places.clone().acquire_owned().await;
                tokio::spawn(async move {
                    let result = host.call(call).await;
                    let _ = writer.send(answer(result)).await;
                    drop(place);
                });
            }
            // Everything else runs in order, so that messages are never swapped.
            call => {
                let result = match call {
                    Call::ViewTerminals { terminals, fresh } => {
                        host.terminals.view(viewer, &terminals, &fresh);
                        Ok(Value::Null)
                    }
                    Call::SeenTerminal { terminal, to } => {
                        host.terminals.confirm(viewer, terminal, to);
                        Ok(Value::Null)
                    }
                    Call::WatchFiles { projects } => files.watch(projects).await,
                    call => host.call(call).await,
                };
                if writer.send(answer(result)).await.is_err() {
                    break Ok(());
                }
            }
        }
    };
    updates.abort();
    drawing.abort();
    watching_files.abort();
    problems.abort();
    outputs.abort();
    files.end();
    // Nothing waits any more for a window that is gone.
    host.terminals.view(viewer, &[], &[]);
    host.languages.close_all();
    drop((writer, files));
    let _ = timeout(Duration::from_secs(1), writing).await;
    result
}

async fn send_terminals(host: Arc<Host>, viewer: u64, writer: mpsc::Sender<Outgoing>) {
    let mut news = host.terminals.subscribe();
    while news.changed().await.is_ok() {
        loop {
            let pieces = host.terminals.take(viewer);
            if pieces.is_empty() {
                break;
            }
            for (id, piece) in pieces {
                let raw = terminal_output(id, piece.reset, piece.old, piece.end, &piece.bytes);
                if writer.send(Outgoing::Raw(raw)).await.is_err() {
                    return;
                }
            }
        }
        tokio::time::sleep(GATHER).await;
    }
}

async fn send_problems(host: Arc<Host>, writer: mpsc::Sender<Outgoing>) {
    let mut news = host.languages.problem_news();
    let mut seen = 0;
    loop {
        news.borrow_and_update();
        let (now, files) = host.languages.problems_since(seen);
        seen = now;
        for file in files {
            let FileProblems { project, path, problems } = file;
            let event = HostEvent::Problems { project, path, problems };
            if writer.send(Outgoing::Message(FromHost::Event { event })).await.is_err() {
                return;
            }
        }
        // Servers often report many files one by one.
        tokio::time::sleep(UPDATE_INTERVAL).await;
        if news.changed().await.is_err() {
            return;
        }
    }
}

async fn send_updates(
    host: Arc<Host>,
    mut watched: watch::Receiver<Vec<String>>,
    writer: mpsc::Sender<Outgoing>,
) {
    let mut changes = host.board.subscribe();
    let mut seen = Seen::default();
    loop {
        // Marked as seen before reading, so a change during the read is not missed.
        changes.borrow_and_update();
        let sessions = watched.borrow_and_update().clone();
        for event in host.board.news(&mut seen, &sessions) {
            if writer.send(Outgoing::Message(FromHost::Event { event })).await.is_err() {
                return;
            }
        }
        tokio::time::sleep(UPDATE_INTERVAL).await;
        let closed = tokio::select! {
            result = changes.changed() => result.is_err(),
            result = watched.changed() => result.is_err(),
        };
        if closed {
            return;
        }
    }
}
