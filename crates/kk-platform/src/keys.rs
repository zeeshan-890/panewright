use std::io;
use std::mem::{size_of, zeroed};

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_KEYBOARD, KEYEVENTF_KEYUP, SendInput, VK_H, VK_LWIN,
};

/// Opens Windows' own voice typing by pressing Win+H. It types into the focused text box.
pub fn start_voice_typing() -> io::Result<()> {
    let press = |key: u16, flags: u32| {
        // SAFETY: an all-zero value is valid for this plain C struct.
        let mut input: INPUT = unsafe { zeroed() };
        input.r#type = INPUT_KEYBOARD;
        input.Anonymous.ki.wVk = key;
        input.Anonymous.ki.dwFlags = flags;
        input
    };
    let keys = [
        press(VK_LWIN, 0),
        press(VK_H, 0),
        press(VK_H, KEYEVENTF_KEYUP),
        press(VK_LWIN, KEYEVENTF_KEYUP),
    ];
    // SAFETY: the pointer and count describe `keys`, and the size is that of one element.
    let sent = unsafe { SendInput(keys.len() as u32, keys.as_ptr(), size_of::<INPUT>() as i32) };
    if sent as usize == keys.len() { Ok(()) } else { Err(io::Error::last_os_error()) }
}
