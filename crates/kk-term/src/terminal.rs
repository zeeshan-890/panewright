use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use kk_ipc::Terminal as View;
use kk_platform::{Pty, Started, child_counts, spawn_pty};
use tokio::sync::{Notify, watch};

use crate::{Chunk, Program, output::Output};

const MAX_TERMINALS: usize = 50;
const STACK: usize = 256 * 1024;
/// How long a program waits for a window that stopped drawing, such as one that is hanging.
const PATIENCE: Duration = Duration::from_secs(5);
const END_LIMIT: Duration = Duration::from_secs(10);
/// Pieces of typed or pasted text that the program has not read yet.
const MAX_TYPED: usize = 256;
const MAX_PASTE: usize = 8 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum TermError {
    #[error("This terminal is no longer open.")]
    Gone,
    #[error("At most {MAX_TERMINALS} terminals can be open. Close one first.")]
    TooMany,
    #[error("'{0}' could not be started: {1}")]
    Start(String, io::Error),
    #[error("The program in the terminal is not reading what you type.")]
    NotReading,
    #[error("This text is too long to paste.")]
    TooLong,
}

struct Terminal {
    view: Mutex<View>,
    shell: bool,
    pty: Pty,
    typed: SyncSender<Vec<u8>>,
    output: Mutex<Output>,
    /// Signalled when a window has caught up.
    room: Condvar,
}

#[derive(Default)]
struct Inner {
    all: BTreeMap<u32, Arc<Terminal>>,
    last: u32,
}

/// All open terminals. Locks are taken in the order list, output, view, and held only briefly.
pub struct Terminals {
    inner: Mutex<Inner>,
    /// Counts up when there may be output to fetch.
    news: watch::Sender<u64>,
    /// Something in `list` changed.
    pub changed: Notify,
}

impl Default for Terminals {
    fn default() -> Self {
        Self { inner: Mutex::default(), news: watch::Sender::new(0), changed: Notify::new() }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Terminals {
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.news.subscribe()
    }

    fn get(&self, id: u32) -> Result<Arc<Terminal>, TermError> {
        lock(&self.inner).all.get(&id).cloned().ok_or(TermError::Gone)
    }

    /// Starts a program in a new terminal and returns the terminal's id. Blocks briefly.
    pub fn open(
        self: &Arc<Self>,
        project: &str,
        program: &Program,
        folder: &Path,
        size: (u16, u16),
    ) -> Result<u32, TermError> {
        let failed = |error| TermError::Start(program.name.clone(), error);
        if lock(&self.inner).all.len() >= MAX_TERMINALS {
            return Err(TermError::TooMany);
        }
        // How this app itself was started is not the business of programs in a terminal.
        let own: Vec<String> = std::env::vars_os()
            .filter_map(|(name, _)| name.into_string().ok())
            .filter(|name| name.starts_with("KARKHANA_") || name.starts_with("WEBVIEW2_"))
            .collect();
        let mut variables: Vec<(&str, Option<&str>)> =
            own.iter().map(|name| (name.as_str(), None)).collect();
        variables.extend([("TERM_PROGRAM", Some("Karkhana")), ("COLORTERM", Some("truecolor"))]);
        variables.extend(program.variables.iter().map(|(name, value)| (*name, Some(*value))));
        let args: Vec<&str> = program.args.iter().map(String::as_str).collect();
        let started = spawn_pty(&program.path, &args, folder, &variables, size);
        let Started { pty, input, output } = started.map_err(failed)?;

        let (typed, keys) = mpsc::sync_channel(MAX_TYPED);
        let id = {
            let mut inner = lock(&self.inner);
            inner.last += 1;
            inner.last
        };
        let view = View {
            id,
            project: project.into(),
            name: program.name.clone(),
            title: None,
            address: None,
            running: !program.shell,
            ended: None,
            memory_mb: 0,
        };
        let terminal = Arc::new(Terminal {
            view: Mutex::new(view),
            shell: program.shell,
            pty,
            typed,
            output: Mutex::default(),
            room: Condvar::new(),
        });
        let thread = |name: &str| std::thread::Builder::new().name(name.into()).stack_size(STACK);
        thread("terminal-keys").spawn(move || write_keys(&keys, input)).map_err(failed)?;
        let (done, ended) = mpsc::sync_channel::<()>(1);
        let (all, this) = (self.clone(), terminal.clone());
        let read = move || {
            all.read_output(&this, output);
            drop(done);
        };
        thread("terminal-output").spawn(read).map_err(failed)?;
        // Listed before its end is watched, so that a program that ends at once is removed again.
        lock(&self.inner).all.insert(id, terminal.clone());
        self.changed.notify_one();
        let all = self.clone();
        thread("terminal-end").spawn(move || all.see_end(id, &terminal, &ended)).map_err(failed)?;
        Ok(id)
    }

    fn read_output(&self, terminal: &Terminal, mut from: File) {
        let mut buffer = vec![0; 32 * 1024];
        while let Ok(count @ 1..) = from.read(&mut buffer) {
            let mut output = lock(&terminal.output);
            while output.is_full() {
                let waited = terminal.room.wait_timeout(output, PATIENCE);
                let (next, late) = waited.unwrap_or_else(PoisonError::into_inner);
                output = next;
                if late.timed_out() {
                    output.give_up();
                }
            }
            if output.add(buffer.get(..count).unwrap_or_default()) {
                let mut view = lock(&terminal.view);
                view.title = output.scanner.title.clone();
                view.address = output.scanner.address.clone();
                self.changed.notify_one();
            }
            drop(output);
            self.announce();
        }
    }

    fn see_end(&self, id: u32, terminal: &Terminal, output_ended: &mpsc::Receiver<()>) {
        let code = terminal.pty.wait().unwrap_or(1);
        terminal.pty.close();
        if output_ended.recv_timeout(END_LIMIT) == Err(RecvTimeoutError::Timeout) {
            tracing::warn!(id, "the output of a terminal did not end");
        }
        // Programs with their own window, such as an editor, stay when their terminal goes.
        let _ = terminal.pty.job.let_go();
        if code == 0 {
            lock(&self.inner).all.remove(&id);
        } else {
            let mut view = lock(&terminal.view);
            view.ended = Some(code);
            view.running = false;
            view.address = None;
        }
        self.changed.notify_one();
    }

    fn announce(&self) {
        self.news.send_modify(|count| *count = count.wrapping_add(1));
    }

    pub fn list(&self) -> Vec<View> {
        lock(&self.inner).all.values().map(|terminal| lock(&terminal.view).clone()).collect()
    }

    /// Finds out what runs in each terminal and how much memory it uses. Blocks briefly.
    pub fn measure(&self) {
        let all: Vec<Arc<Terminal>> = lock(&self.inner).all.values().cloned().collect();
        if all.is_empty() {
            return;
        }
        let children = child_counts().unwrap_or_default();
        for terminal in all {
            let stats = terminal.pty.job.stats().unwrap_or_default();
            let busy = children.contains_key(&terminal.pty.process_id());
            let mut output = lock(&terminal.output);
            let mut view = lock(&terminal.view);
            view.memory_mb = (stats.private_bytes >> 20) as u32;
            view.running = view.ended.is_none() && (busy || !terminal.shell);
            if !view.running {
                // The server that had this address has stopped.
                output.scanner.address = None;
                view.address = None;
            }
        }
        self.changed.notify_one();
    }

    pub fn write(&self, id: u32, text: String) -> Result<(), TermError> {
        if text.len() > MAX_PASTE {
            return Err(TermError::TooLong);
        }
        self.get(id)?.typed.try_send(text.into_bytes()).map_err(|error| match error {
            TrySendError::Full(_) => TermError::NotReading,
            TrySendError::Disconnected(_) => TermError::Gone,
        })
    }

    pub fn resize(&self, id: u32, columns: u16, rows: u16) -> Result<(), TermError> {
        if let Err(error) = self.get(id)?.pty.resize(columns, rows) {
            tracing::warn!(id, %error, "could not resize a terminal");
        }
        Ok(())
    }

    /// Ends a terminal: the programs in it are asked to stop, and then stopped. Blocks for up to
    /// two seconds.
    pub fn close(&self, id: u32) -> Result<(), TermError> {
        let terminal = lock(&self.inner).all.remove(&id).ok_or(TermError::Gone)?;
        self.changed.notify_one();
        terminal.end();
        Ok(())
    }

    /// Ends the terminals of one project, or all. Blocks.
    pub fn close_all(&self, project: Option<&str>) {
        let all: Vec<(u32, Arc<Terminal>)> =
            lock(&self.inner).all.iter().map(|(id, terminal)| (*id, terminal.clone())).collect();
        let fits = |terminal: &Terminal| {
            project.is_none_or(|project| lock(&terminal.view).project == project)
        };
        std::thread::scope(|scope| {
            for (id, terminal) in &all {
                if fits(terminal) {
                    lock(&self.inner).all.remove(id);
                    let thread = std::thread::Builder::new().stack_size(STACK);
                    let _ = thread.spawn_scoped(scope, || terminal.end());
                }
            }
        });
        self.changed.notify_one();
    }

    // ----- windows -----

    /// Sets which terminals a window shows. Those in `fresh` are sent from the beginning.
    pub fn view(&self, viewer: u64, shown: &[u32], fresh: &[u32]) {
        for (id, terminal) in &lock(&self.inner).all {
            lock(&terminal.output).view(viewer, shown.contains(id), fresh.contains(id));
            terminal.room.notify_all();
        }
        self.announce();
    }

    pub fn confirm(&self, viewer: u64, id: u32, to: u64) {
        if let Ok(terminal) = self.get(id) {
            lock(&terminal.output).confirm(viewer, to);
            terminal.room.notify_all();
            self.announce();
        }
    }

    /// The next piece of output for a window, from each of the terminals it shows.
    pub fn take(&self, viewer: u64) -> Vec<(u32, Chunk)> {
        let inner = lock(&self.inner);
        let next = |(id, terminal): (&u32, &Arc<Terminal>)| {
            lock(&terminal.output).take(viewer).map(|chunk| (*id, chunk))
        };
        inner.all.iter().filter_map(next).collect()
    }
}

impl Terminal {
    fn end(&self) {
        // Console programs are told that their window closes.
        self.pty.close();
        for _ in 0..20 {
            if self.pty.has_ended() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = self.pty.job.terminate();
    }
}

fn write_keys(keys: &mpsc::Receiver<Vec<u8>>, mut input: File) {
    while let Ok(text) = keys.recv() {
        if input.write_all(&text).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn cmd() -> Program {
        let mut shells = crate::shells().into_iter();
        shells.find(|(shell, _)| shell.id == "cmd").unwrap().1
    }

    #[track_caller]
    fn until(mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(20), "took too long");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn read_until(all: &Terminals, viewer: u64, text: &str) {
        let mut seen = String::new();
        until(|| {
            for (id, chunk) in all.take(viewer) {
                if chunk.reset {
                    seen.clear();
                }
                seen.push_str(&String::from_utf8_lossy(&chunk.bytes));
                all.confirm(viewer, id, chunk.end);
                if chunk.bytes.windows(3).any(|part| part == b"\x1b[c") {
                    all.write(id, "\x1b[?62;c".into()).unwrap();
                }
            }
            seen.contains(text)
        });
    }

    fn open(all: &Arc<Terminals>) -> u32 {
        let id = all.open("p", &cmd(), &std::env::temp_dir(), (80, 25)).unwrap();
        all.view(1, &[id], &[]);
        id
    }

    #[test]
    fn a_terminal_is_seen_by_late_windows_and_goes_when_its_shell_exits() {
        let all = Arc::new(Terminals::default());
        let id = open(&all);
        all.write(id, "echo he^llo\r".into()).unwrap();
        read_until(&all, 1, "hello");
        all.view(2, &[id], &[]);
        read_until(&all, 2, "hello");
        all.write(id, "exit\r".into()).unwrap();
        until(|| all.list().is_empty());
        assert!(all.write(id, "x".into()).is_err());
    }

    /// The exit code of a failed command arrives, in shells that this PC has.
    #[test]
    fn shells_tell_how_a_command_ended() {
        let shells = crate::shells().into_iter().filter(|(shell, _)| shell.id != "cmd");
        for (shell, program) in shells {
            let all = Arc::new(Terminals::default());
            let id = all.open("p", &program, &std::env::temp_dir(), (80, 25)).unwrap();
            all.view(1, &[id], &[]);
            read_until(&all, 1, "\x1b]133;B\x07");
            let command = if shell.id == "bash" { "(exit 7)\r" } else { "cmd /c exit 7\r" };
            all.write(id, command.into()).unwrap();
            read_until(&all, 1, "\x1b]133;D;7\x07");
            all.write(id, "echo fine\r".into()).unwrap();
            read_until(&all, 1, "\x1b]133;D;0\x07");
        }
    }

    #[test]
    fn failures_stay_and_running_programs_are_noticed() {
        let all = Arc::new(Terminals::default());
        let id = open(&all);
        read_until(&all, 1, ">");
        all.measure();
        assert!(!all.list()[0].running);
        all.write(id, "ping -n 30 127.0.0.1 >nul\r".into()).unwrap();
        until(|| {
            all.measure();
            all.list()[0].running
        });
        assert!(all.list()[0].memory_mb < 500);
        // A program that has only just been created does not listen yet.
        std::thread::sleep(Duration::from_millis(500));
        all.write(id, "\x03".into()).unwrap();
        // Ctrl+C discards what is typed along with it, so wait until it has worked.
        until(|| {
            all.measure();
            !all.list()[0].running
        });
        all.write(id, "exit 3\r".into()).unwrap();
        until(|| all.list()[0].ended == Some(3));
        all.close(id).unwrap();
        assert!(all.list().is_empty());
    }

    #[test]
    fn closing_ends_what_runs_inside() {
        let all = Arc::new(Terminals::default());
        let id = open(&all);
        all.write(id, "ping -n 60 127.0.0.1\r".into()).unwrap();
        read_until(&all, 1, "127.0.0.1:");
        let terminal = all.get(id).unwrap();
        all.close_all(Some("other"));
        assert_eq!(all.list().len(), 1);
        all.close_all(Some("p"));
        until(|| terminal.pty.job.process_ids().unwrap().is_empty());
    }
}
