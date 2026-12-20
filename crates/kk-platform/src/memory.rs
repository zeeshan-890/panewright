use std::io;
use std::mem::{size_of, zeroed};

use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemMemory {
    pub total: u64,
    pub free: u64,
}

pub fn system_memory() -> io::Result<SystemMemory> {
    // SAFETY: an all-zero value is valid for this plain C struct.
    let mut status: MEMORYSTATUSEX = unsafe { zeroed() };
    status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: `status` is writable and its length field is set.
    if unsafe { GlobalMemoryStatusEx(&raw mut status) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(SystemMemory { total: status.ullTotalPhys, free: status.ullAvailPhys })
}
