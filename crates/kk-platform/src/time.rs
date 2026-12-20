use std::io;
use std::mem::zeroed;

use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime,
};

/// From 1601, where Windows begins to count, to 1970.
const EPOCH_MS: u64 = 11_644_473_600_000;
const MINUTE_MS: u64 = 60_000;

/// What clocks here show at a moment: days since 1970-01-01, and the minute of that day.
/// Follows daylight saving time.
pub fn local_time(ms: u64) -> io::Result<(u64, u32)> {
    let ticks = (ms + EPOCH_MS) * 10_000;
    let time = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    // SAFETY: all-zero values are valid for these plain C structs.
    let (mut utc, mut local, mut back): (SYSTEMTIME, SYSTEMTIME, FILETIME) =
        unsafe { (zeroed(), zeroed(), zeroed()) };
    // SAFETY: all pointers are to live local values; a null time zone means the current one.
    let done = unsafe {
        FileTimeToSystemTime(&raw const time, &raw mut utc) != 0
            && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &raw const utc, &raw mut local)
                != 0
            && SystemTimeToFileTime(&raw const local, &raw mut back) != 0
    };
    if !done {
        return Err(io::Error::last_os_error());
    }
    let ticks = u64::from(back.dwHighDateTime) << 32 | u64::from(back.dwLowDateTime);
    let minutes = (ticks / 10_000).saturating_sub(EPOCH_MS) / MINUTE_MS;
    Ok((minutes / 1440, (minutes % 1440) as u32))
}
