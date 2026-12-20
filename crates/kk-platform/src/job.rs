use std::ffi::c_void;
use std::io;
use std::mem::{offset_of, size_of, zeroed};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_MORE_DATA};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_BASIC_PROCESS_ID_LIST,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicProcessIdList,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject,
};
use windows_sys::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};

/// Most processes one job is expected to hold. Larger jobs are reported as truncated.
const MAX_PIDS: usize = 1024;

/// A Windows job object. Closing the last handle ends every process inside it.
#[derive(Debug)]
pub struct Job {
    handle: OwnedHandle,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct JobStats {
    pub processes: usize,
    pub private_bytes: u64,
}

impl Job {
    pub fn new() -> io::Result<Self> {
        // SAFETY: null attributes and name are documented as valid.
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a valid handle that nothing else owns.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw as RawHandle) };

        let job = Self { handle };
        job.limit(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK)?;
        Ok(job)
    }

    /// From now on, processes in the job stay when it is closed.
    pub fn let_go(&self) -> io::Result<()> {
        self.limit(JOB_OBJECT_LIMIT_BREAKAWAY_OK)
    }

    fn limit(&self, flags: JOB_OBJECT_LIMIT) -> io::Result<()> {
        // SAFETY: an all-zero value is valid for this plain C struct.
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
        info.BasicLimitInformation.LimitFlags = flags;
        // SAFETY: the pointer and length describe `info`, which outlives the call.
        let ok = unsafe {
            SetInformationJobObject(
                self.handle.as_raw_handle() as _,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast::<c_void>(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }

    /// Puts the current process in a new job, so that everything it starts ends with it.
    /// Keep the returned value alive for the life of the process: dropping it ends the process.
    pub fn contain_self() -> io::Result<Self> {
        let job = Self::new()?;
        // SAFETY: GetCurrentProcess returns a pseudo handle that is always valid.
        job.assign(unsafe { GetCurrentProcess() } as RawHandle)?;
        Ok(job)
    }

    pub(crate) fn assign(&self, process: RawHandle) -> io::Result<()> {
        // SAFETY: both handles are valid for the duration of the call.
        let ok =
            unsafe { AssignProcessToJobObject(self.handle.as_raw_handle() as _, process as _) };
        if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }

    /// Ends every process in the job immediately.
    pub fn terminate(&self) -> io::Result<()> {
        // SAFETY: the handle is valid.
        let ok = unsafe { TerminateJobObject(self.handle.as_raw_handle() as _, 1) };
        if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }

    pub fn process_ids(&self) -> io::Result<Vec<u32>> {
        // Header plus ids, in usize units so the buffer is correctly aligned.
        let header = offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList);
        let mut buffer = vec![0usize; header.div_ceil(size_of::<usize>()) + MAX_PIDS];
        let bytes = (buffer.len() * size_of::<usize>()) as u32;
        // SAFETY: the pointer and length describe `buffer`.
        let ok = unsafe {
            QueryInformationJobObject(
                self.handle.as_raw_handle() as _,
                JobObjectBasicProcessIdList,
                buffer.as_mut_ptr().cast(),
                bytes,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            let error = io::Error::last_os_error();
            // With ERROR_MORE_DATA the list is still filled up to the buffer size.
            if error.raw_os_error() != Some(ERROR_MORE_DATA as i32) {
                return Err(error);
            }
        }
        // SAFETY: the buffer is large enough for the header, aligned, and was initialised.
        let count = unsafe {
            (*buffer.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>()).NumberOfProcessIdsInList
        } as usize;
        let first = header / size_of::<usize>();
        Ok(buffer.iter().skip(first).take(count).map(|pid| *pid as u32).collect())
    }

    /// Private memory of the whole process tree. Processes that exit meanwhile count as zero.
    pub fn stats(&self) -> io::Result<JobStats> {
        let pids = self.process_ids()?;
        Ok(JobStats {
            processes: pids.len(),
            private_bytes: pids.into_iter().filter_map(private_bytes).sum(),
        })
    }
}

fn private_bytes(pid: u32) -> Option<u64> {
    // SAFETY: OpenProcess accepts any id and returns null on failure.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }
    // SAFETY: an all-zero value is valid for this plain C struct.
    let mut counters: PROCESS_MEMORY_COUNTERS_EX = unsafe { zeroed() };
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    counters.cb = size;
    // SAFETY: the EX struct starts with the base struct, and `size` describes the EX struct.
    let ok = unsafe {
        GetProcessMemoryInfo(process, (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(), size)
    };
    // SAFETY: `process` was opened above and is closed exactly once.
    unsafe { CloseHandle(process) };
    (ok != 0).then_some(counters.PrivateUsage as u64)
}
