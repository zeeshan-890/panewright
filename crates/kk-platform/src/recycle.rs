use std::io;
use std::mem::zeroed;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows_sys::Win32::UI::Shell::{
    FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING,
    SHFILEOPSTRUCTW, SHFileOperationW,
};

/// Moves a file or folder to the Recycle Bin. If it does not fit there, Windows asks the user
/// before deleting for good. Can take long: call it on a thread that may block.
pub fn recycle(path: &Path) -> io::Result<()> {
    if !path.is_absolute() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "the path is not complete"));
    }
    // The path is a list that ends with an empty entry.
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();
    // SAFETY: an all-zero value is valid for this plain C struct.
    let mut operation: SHFILEOPSTRUCTW = unsafe { zeroed() };
    operation.wFunc = FO_DELETE;
    operation.pFrom = path.as_ptr();
    operation.fFlags =
        (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOF_WANTNUKEWARNING)
            as u16;
    // SAFETY: `operation` and the path it points to outlive the call.
    let code = unsafe { SHFileOperationW(&raw mut operation) };
    if code != 0 {
        // These codes are not system errors, so they have no text of their own.
        return Err(io::Error::other(format!("Windows could not delete it (code {code:#x})")));
    }
    if operation.fAnyOperationsAborted != 0 {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "deleting was cancelled"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_what_it_cannot_delete() {
        assert!(recycle(Path::new("notes.txt")).is_err());
        assert!(recycle(&std::env::temp_dir().join("kk-does-not-exist")).is_err());
    }
}
