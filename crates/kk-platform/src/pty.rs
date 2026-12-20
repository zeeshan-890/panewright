//! Pseudo consoles: programs that draw in a terminal, with the terminal on our side of two pipes.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString, c_void};
use std::fs::File;
use std::io;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
    SetConsoleCtrlHandler,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, GetProcessId,
    INFINITE, InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
    PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess,
    UpdateProcThreadAttribute, WaitForSingleObject,
};

use crate::Job;

/// Larger sizes are refused by Windows, because it counts cells in 16 bits.
const MAX_SIDE: u16 = 1000;

/// A program in a pseudo console, contained in a job with everything it starts.
#[derive(Debug)]
pub struct Pty {
    /// `None` once closed.
    console: Mutex<Option<HPCON>>,
    process: OwnedHandle,
    pub job: Job,
}

/// What `spawn_pty` gives: the program, where to write keys, and where to read what it draws.
#[derive(Debug)]
pub struct Started {
    pub pty: Pty,
    pub input: File,
    pub output: File,
}

/// Closes the console unless it was handed over.
struct Console(HPCON);

impl Drop for Console {
    fn drop(&mut self) {
        // SAFETY: the value came from CreatePseudoConsole and is closed exactly once.
        unsafe { ClosePseudoConsole(self.0) };
    }
}

fn size(columns: u16, rows: u16) -> COORD {
    let side = |cells: u16| cells.clamp(2, MAX_SIDE) as i16;
    COORD { X: side(columns), Y: side(rows) }
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let (mut read, mut write) = (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: both pointers are writable; null attributes make handles that are not inherited.
    check(unsafe { CreatePipe(&raw mut read, &raw mut write, std::ptr::null(), 64 * 1024) })?;
    // SAFETY: both handles are valid, and nothing else owns them.
    Ok(unsafe {
        (OwnedHandle::from_raw_handle(read as _), OwnedHandle::from_raw_handle(write as _))
    })
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// Quotes one argument the way C programs on Windows take it apart.
fn quote(argument: &str, line: &mut String) {
    if !line.is_empty() {
        line.push(' ');
    }
    if !argument.is_empty() && !argument.contains([' ', '\t', '"']) {
        line.push_str(argument);
        return;
    }
    line.push('"');
    let mut slashes = 0;
    for char in argument.chars() {
        match char {
            '\\' => slashes += 1,
            '"' => {
                // Backslashes before a quote count double, and the quote needs one of its own.
                line.extend(std::iter::repeat_n('\\', slashes + 1));
                slashes = 0;
            }
            _ => slashes = 0,
        }
        line.push(char);
    }
    line.extend(std::iter::repeat_n('\\', slashes));
    line.push('"');
}

/// The environment of this process with changes, as Windows wants it: sorted, each entry ended
/// by a zero, and one more zero. `None` as a value removes a variable.
fn environment(changes: &[(&str, Option<&str>)]) -> Vec<u16> {
    let mut all: BTreeMap<String, (OsString, OsString)> = std::env::vars_os()
        .map(|(name, value)| (name.to_string_lossy().to_uppercase(), (name, value)))
        .collect();
    for (name, value) in changes {
        match value {
            Some(value) => {
                all.insert(name.to_uppercase(), (name.into(), value.into()));
            }
            None => {
                all.remove(&name.to_uppercase());
            }
        }
    }
    let mut block = Vec::new();
    for (name, value) in all.into_values() {
        block.extend(name.encode_wide());
        block.push(u16::from(b'='));
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

/// Starts a program in a new pseudo console. Like `spawn_contained`, it is created suspended and
/// resumed only once it is in its job.
pub fn spawn_pty(
    program: &Path,
    args: &[&str],
    folder: &Path,
    changes: &[(&str, Option<&str>)],
    (columns, rows): (u16, u16),
) -> io::Result<Started> {
    // Programs inherit whether Ctrl+C is ignored. Whoever started this app may have set that, and
    // then Ctrl+C would stop nothing in the terminal.
    // SAFETY: a null handler only changes this setting.
    unsafe { SetConsoleCtrlHandler(None, 0) };
    let (their_input, input) = pipe()?;
    let (output, their_output) = pipe()?;
    let mut raw: HPCON = 0;
    // SAFETY: the handles are valid, and `raw` is writable. The console makes its own copies.
    let result = unsafe {
        CreatePseudoConsole(
            size(columns, rows),
            their_input.as_raw_handle() as HANDLE,
            their_output.as_raw_handle() as HANDLE,
            0,
            &raw mut raw,
        )
    };
    if result < 0 {
        return Err(io::Error::from_raw_os_error(result));
    }
    let console = Console(raw);
    // Only the console may hold these, so that the output ends when it does.
    drop((their_input, their_output));

    let job = Job::new()?;
    let process = create(&console, program, args, folder, changes, &job)?;
    let pty = Pty { console: Mutex::new(Some(console.0)), process, job };
    std::mem::forget(console);
    Ok(Started { pty, input: input.into(), output: output.into() })
}

fn create(
    console: &Console,
    program: &Path,
    args: &[&str],
    folder: &Path,
    changes: &[(&str, Option<&str>)],
    job: &Job,
) -> io::Result<OwnedHandle> {
    let mut bytes = 0;
    // SAFETY: with a null list this only reports the size that is needed.
    unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &raw mut bytes) };
    // usize units keep the list aligned.
    let mut list = vec![0usize; bytes.div_ceil(size_of::<usize>())];
    let list: *mut c_void = list.as_mut_ptr().cast();
    // SAFETY: the buffer has the size that was asked for.
    check(unsafe { InitializeProcThreadAttributeList(list, 1, 0, &raw mut bytes) })?;
    // SAFETY: the list is initialised. For this attribute the value is the console itself.
    let updated = check(unsafe {
        UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
            console.0 as *const c_void,
            size_of::<HPCON>(),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    });

    let mut line = String::new();
    quote(&program.to_string_lossy(), &mut line);
    args.iter().for_each(|argument| quote(argument, &mut line));
    let mut line = wide(OsStr::new(&line));
    let program = wide(program.as_os_str());
    let folder = wide(folder.as_os_str());
    let environment = environment(changes);
    // SAFETY: all-zero values are valid for these plain C structs.
    let (mut startup, mut started): (STARTUPINFOEXW, PROCESS_INFORMATION) =
        unsafe { (zeroed(), zeroed()) };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    // Without this, the program would write to this process's streams if they are redirected.
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
    startup.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
    startup.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
    startup.lpAttributeList = list;
    let mut start = |extra| {
        // SAFETY: all pointers are to live, zero-terminated buffers; `line` is writable.
        check(unsafe {
            CreateProcessW(
                program.as_ptr(),
                line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                EXTENDED_STARTUPINFO_PRESENT
                    | CREATE_UNICODE_ENVIRONMENT
                    | CREATE_SUSPENDED
                    | extra,
                environment.as_ptr().cast(),
                folder.as_ptr(),
                (&raw const startup).cast(),
                &raw mut started,
            )
        })
    };
    // Outside the job of this process, so that programs the user starts from a terminal can stay
    // when this app closes. A job that forbids breaking away makes the first attempt fail.
    let created = updated.and_then(|()| start(CREATE_BREAKAWAY_FROM_JOB).or_else(|_| start(0)));
    // SAFETY: the list was initialised above and is not used again.
    unsafe { DeleteProcThreadAttributeList(list) };
    created?;
    // SAFETY: CreateProcessW gave these handles to us alone.
    let (process, thread) = unsafe {
        (
            OwnedHandle::from_raw_handle(started.hProcess as RawHandle),
            OwnedHandle::from_raw_handle(started.hThread as RawHandle),
        )
    };
    let contained = job.assign(process.as_raw_handle()).and_then(|()| {
        // SAFETY: the thread handle is valid.
        let previous = unsafe { ResumeThread(thread.as_raw_handle() as HANDLE) };
        if previous == u32::MAX { Err(io::Error::last_os_error()) } else { Ok(()) }
    });
    if let Err(error) = contained {
        // SAFETY: the process handle is valid. It never ran, so nothing is lost.
        unsafe { TerminateProcess(process.as_raw_handle() as HANDLE, 1) };
        return Err(error);
    }
    Ok(process)
}

impl Pty {
    pub fn resize(&self, columns: u16, rows: u16) -> io::Result<()> {
        let console = self.console.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(console) = *console else { return Ok(()) };
        // SAFETY: the lock keeps the console open during the call.
        let result = unsafe { ResizePseudoConsole(console, size(columns, rows)) };
        if result < 0 { Err(io::Error::from_raw_os_error(result)) } else { Ok(()) }
    }

    /// Waits until the program ends, and returns its exit code. Blocks the thread.
    pub fn wait(&self) -> io::Result<u32> {
        let process = self.process.as_raw_handle() as HANDLE;
        // SAFETY: the handle is valid for as long as `self`.
        if unsafe { WaitForSingleObject(process, INFINITE) } != WAIT_OBJECT_0 {
            return Err(io::Error::last_os_error());
        }
        let mut code = 0;
        // SAFETY: the handle is valid and `code` is writable.
        check(unsafe { GetExitCodeProcess(process, &raw mut code) })?;
        Ok(code)
    }

    pub fn process_id(&self) -> u32 {
        // SAFETY: the handle is valid for as long as `self`.
        unsafe { GetProcessId(self.process.as_raw_handle() as HANDLE) }
    }

    pub fn has_ended(&self) -> bool {
        // SAFETY: the handle is valid for as long as `self`.
        unsafe { WaitForSingleObject(self.process.as_raw_handle() as HANDLE, 0) == WAIT_OBJECT_0 }
    }

    /// Closes the console. Its output ends after what is left in it was read, so the output must
    /// be read on another thread: some Windows versions wait for that here.
    pub fn close(&self) {
        let console = self.console.lock().unwrap_or_else(PoisonError::into_inner).take();
        drop(console.map(Console));
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn arguments_survive_quoting() {
        let quoted = |argument| {
            let mut line = String::new();
            quote(argument, &mut line);
            line
        };
        assert_eq!(quoted("--login"), "--login");
        assert_eq!(quoted("a b"), "\"a b\"");
        assert_eq!(quoted("c:\\a b\\"), "\"c:\\a b\\\\\"");
        assert_eq!(quoted("say \"x\\\""), "\"say \\\"x\\\\\\\"\"");
        assert_eq!(quoted(""), "\"\"");
    }

    #[test]
    fn a_shell_draws_answers_and_ends() {
        let cmd = std::path::PathBuf::from(std::env::var_os("ComSpec").unwrap());
        let changes = [("KK_TEST", Some("seen")), ("SystemDrive", None)];
        let Started { pty, mut input, mut output } =
            spawn_pty(&cmd, &["/q"], &std::env::temp_dir(), &changes, (80, 25)).unwrap();
        let reader = std::thread::spawn(move || {
            let mut all = Vec::new();
            let _ = output.read_to_end(&mut all);
            String::from_utf8_lossy(&all).into_owned()
        });
        // What a terminal answers when the console asks what it is.
        input.write_all(b"\x1b[?62;c").unwrap();
        input.write_all(b"echo %KK_TEST%-%SystemDrive%-\r\nexit 7\r\n").unwrap();
        pty.resize(100, 30).unwrap();
        assert_eq!(pty.wait().unwrap(), 7);
        pty.close();
        pty.resize(90, 20).unwrap(); // harmless after the end
        let seen = reader.join().unwrap();
        assert!(seen.contains("seen-%SystemDrive%-"), "{seen:?}");
    }
}
