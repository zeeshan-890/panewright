use std::collections::HashMap;
use std::io;
use std::mem::{size_of, zeroed};

use tokio::process::{Child, Command};
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW, CREATE_SUSPENDED, OpenThread, ResumeThread,
    THREAD_SUSPEND_RESUME,
};

use crate::Job;

/// A child process and the job that contains it and everything it starts.
#[derive(Debug)]
pub struct ContainedChild {
    pub child: Child,
    pub job: Job,
}

/// Starts a process inside its own job. The process is created suspended and resumed only once
/// it is in the job, so it cannot start a child that escapes.
pub fn spawn_contained(command: &mut Command) -> io::Result<ContainedChild> {
    let job = Job::new()?;
    command.creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW).kill_on_drop(true);
    // On any early return below, `kill_on_drop` ends the suspended process.
    let child = command.spawn()?;
    let gone = || io::Error::new(io::ErrorKind::NotFound, "process ended while starting");
    job.assign(child.raw_handle().ok_or_else(gone)?)?;
    resume(child.id().ok_or_else(gone)?)?;
    Ok(ContainedChild { child, job })
}

/// Starts a process that outlives this one, with no window and no shared streams.
pub fn spawn_detached(program: &std::path::Path, args: &[&str]) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    let start = |flags| {
        std::process::Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(flags)
            .spawn()
            .map(drop)
    };
    // A job that forbids breaking away makes the first attempt fail.
    start(CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB).or_else(|_| start(CREATE_NO_WINDOW))
}

/// Shows a file or folder in Windows' File Explorer, selected.
pub fn reveal(path: &std::path::Path) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    if !path.exists() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "This path no longer exists."));
    }
    // Windows does not allow quotes in names, so the path cannot end the quoted part.
    let path = path.to_string_lossy().replace('/', "\\");
    std::process::Command::new("explorer.exe")
        .raw_arg(format!("/select,\"{path}\""))
        .spawn()
        .map(drop)
}

/// How many direct children each process has, by process id. Processes without any are missing.
pub fn child_counts() -> io::Result<HashMap<u32, usize>> {
    // SAFETY: plain call; failure is reported as INVALID_HANDLE_VALUE.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: an all-zero value is valid for this plain C struct.
    let mut entry: PROCESSENTRY32W = unsafe { zeroed() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let mut counts = HashMap::new();
    // SAFETY: `snapshot` is valid and `entry` is writable with its size set.
    let mut more = unsafe { Process32FirstW(snapshot, &raw mut entry) } != 0;
    while more {
        *counts.entry(entry.th32ParentProcessID).or_default() += 1;
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot, &raw mut entry) } != 0;
    }
    // SAFETY: closed exactly once.
    unsafe { CloseHandle(snapshot) };
    Ok(counts)
}

/// Resumes the threads of a process that was created suspended (it has exactly one).
fn resume(pid: u32) -> io::Result<()> {
    // SAFETY: plain call; failure is reported as INVALID_HANDLE_VALUE.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: an all-zero value is valid for this plain C struct.
    let mut entry: THREADENTRY32 = unsafe { zeroed() };
    entry.dwSize = size_of::<THREADENTRY32>() as u32;
    let mut result = Err(io::Error::new(io::ErrorKind::NotFound, "no thread to resume"));

    // SAFETY: `snapshot` is valid and `entry` is writable with its size set.
    let mut more = unsafe { Thread32First(snapshot, &raw mut entry) } != 0;
    while more {
        if entry.th32OwnerProcessID == pid {
            result = resume_thread(entry.th32ThreadID);
            if result.is_err() {
                break;
            }
        }
        // SAFETY: as above.
        more = unsafe { Thread32Next(snapshot, &raw mut entry) } != 0;
    }
    // SAFETY: closed exactly once.
    unsafe { CloseHandle(snapshot) };
    result
}

fn resume_thread(id: u32) -> io::Result<()> {
    // SAFETY: OpenThread accepts any id and returns null on failure.
    let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, id) };
    if thread.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `thread` is valid and closed exactly once, after its last use.
    let previous = unsafe { ResumeThread(thread) };
    let error = io::Error::last_os_error();
    // SAFETY: see above.
    unsafe { CloseHandle(thread) };
    if previous == u32::MAX { Err(error) } else { Ok(()) }
}
