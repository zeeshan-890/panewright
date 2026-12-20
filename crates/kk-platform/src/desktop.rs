//! Seeing and using the desktop: pictures of a screen, mouse and keyboard, and noticing when the
//! user takes over. Positions are real pixels of the whole desktop, which can be negative for
//! screens to the left of the main one. Everything here can block for some milliseconds.

use std::cell::Cell;
use std::io;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, CreateCompatibleBitmap, CreateCompatibleDC,
    CreateFontW, CreateRoundRectRgn, CreateSolidBrush, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER,
    DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, EndPaint, EnumDisplayMonitors,
    FW_SEMIBOLD, FillRect, GetDC, GetDIBits, GetMonitorInfoW, HALFTONE, HDC, HMONITOR,
    InvalidateRect, MONITORINFO, PAINTSTRUCT, ReleaseDC, SRCCOPY, SelectObject, SetBkMode,
    SetBrushOrgEx, SetStretchBltMode, SetTextColor, SetWindowRgn, StretchBlt, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem,
    SetThreadDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_KEYBOARD, INPUT_MOUSE, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, SendInput, VK_BACK,
    VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_HOME, VK_INSERT, VK_LEFT, VK_LWIN,
    VK_MENU, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SNAPSHOT, VK_SPACE, VK_TAB,
    VK_UP, VkKeyScanW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, CallNextHookEx, CreateWindowExW, DI_NORMAL, DefWindowProcW,
    DestroyWindow, DispatchMessageW, DrawIconEx, GetClientRect, GetCursorInfo, GetCursorPos,
    GetIconInfo, GetMessageW, GetSystemMetrics, GetWindowTextW, ICONINFO, KBDLLHOOKSTRUCT,
    LLKHF_INJECTED, LLMHF_INJECTED, LWA_ALPHA, MONITORINFOF_PRIMARY, MSG, MSLLHOOKSTRUCT,
    PM_NOREMOVE, PeekMessageW, PostThreadMessageW, RegisterClassW, SM_CXSCREEN, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOWNOACTIVATE,
    SetLayeredWindowAttributes, SetWindowDisplayAffinity, SetWindowTextW, SetWindowsHookExW,
    ShowWindow, TranslateMessage, UnhookWindowsHookEx, WDA_EXCLUDEFROMCAPTURE, WH_KEYBOARD_LL,
    WH_MOUSE_LL, WM_APP, WM_MOUSEMOVE, WM_PAINT, WM_QUIT, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

const MAX_SCREENS: usize = 16;
/// Larger pictures than any screen are refused instead of filling the memory.
const MAX_PIXELS: i64 = 16384 * 8640;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// A picture with 3 bytes for each pixel: red, green, blue.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

/// Makes positions on this thread mean real pixels, whatever the zoom of each screen is.
struct RealPixels(DPI_AWARENESS_CONTEXT);

impl RealPixels {
    fn new() -> Self {
        // SAFETY: changes only this thread, with a constant that Windows defines.
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}

impl Drop for RealPixels {
    fn drop(&mut self) {
        // SAFETY: puts back the value that Windows returned. It ignores a null one.
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}

// ----- seeing -----

unsafe extern "system" fn add_screen(
    monitor: HMONITOR,
    _: HDC,
    _: *mut RECT,
    list: LPARAM,
) -> windows_sys::core::BOOL {
    // SAFETY: `screens` passes a pointer to its list, which outlives the enumeration.
    let list = unsafe { &mut *(list as *mut Vec<(bool, Area)>) };
    // SAFETY: an all-zero value is valid for this plain C struct.
    let mut info: MONITORINFO = unsafe { zeroed() };
    info.cbSize = size_of::<MONITORINFO>() as u32;
    // SAFETY: the monitor comes from Windows and `info` has its size set.
    if unsafe { GetMonitorInfoW(monitor, &raw mut info) } != 0 {
        let RECT { left, top, right, bottom } = info.rcMonitor;
        let area = Area { x: left, y: top, width: right - left, height: bottom - top };
        list.push((info.dwFlags & MONITORINFOF_PRIMARY != 0, area));
    }
    (list.len() < MAX_SCREENS).into()
}

/// All screens, the main one first.
pub fn screens() -> Vec<Area> {
    let _real = RealPixels::new();
    let mut list: Vec<(bool, Area)> = Vec::new();
    // SAFETY: the callback only uses the list during this call.
    unsafe {
        EnumDisplayMonitors(null_mut(), null(), Some(add_screen), (&raw mut list) as LPARAM)
    };
    list.sort_by_key(|(main, area)| (!main, area.x, area.y));
    list.into_iter().map(|(_, area)| area).collect()
}

/// Objects that Windows' drawing functions need. Freed in the right order on every path.
struct Canvas {
    screen: HDC,
    memory: HDC,
    bitmap: *mut core::ffi::c_void,
    before: *mut core::ffi::c_void,
}

impl Canvas {
    fn new(width: i32, height: i32) -> io::Result<Self> {
        // SAFETY: null asks for the whole desktop.
        let screen = unsafe { GetDC(null_mut()) };
        if screen.is_null() {
            return Err(io::Error::other("the desktop cannot be seen now"));
        }
        // SAFETY: `screen` is valid.
        let memory = unsafe { CreateCompatibleDC(screen) };
        // SAFETY: `screen` is valid and the size was checked by the caller.
        let bitmap = unsafe { CreateCompatibleBitmap(screen, width, height) };
        // SAFETY: Windows accepts null here and then does nothing.
        let before = unsafe { SelectObject(memory, bitmap) };
        let canvas = Self { screen, memory, bitmap, before };
        if memory.is_null() || bitmap.is_null() {
            return Err(io::Error::other("there is no memory for a picture of the screen"));
        }
        Ok(canvas)
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: each object was made by `new` and is freed once. Null ones are ignored.
        unsafe {
            SelectObject(self.memory, self.before);
            DeleteObject(self.bitmap);
            DeleteDC(self.memory);
            ReleaseDC(null_mut(), self.screen);
        }
    }
}

/// Takes a picture of a part of the desktop, made smaller so that no side is above `longest`.
pub fn capture(area: Area, longest: u32) -> io::Result<Picture> {
    let _real = RealPixels::new();
    let pixels = i64::from(area.width) * i64::from(area.height);
    if area.width <= 0 || area.height <= 0 || pixels > MAX_PIXELS {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "this part of the screen is empty"));
    }
    let scale = (f64::from(longest) / f64::from(area.width.max(area.height))).min(1.0);
    let width = ((f64::from(area.width) * scale).round() as i32).max(1);
    let height = ((f64::from(area.height) * scale).round() as i32).max(1);
    let canvas = Canvas::new(width, height)?;
    // SAFETY: both contexts are valid, and all sizes are positive.
    let copied = unsafe {
        SetStretchBltMode(canvas.memory, HALFTONE);
        SetBrushOrgEx(canvas.memory, 0, 0, null_mut());
        StretchBlt(
            canvas.memory,
            0,
            0,
            width,
            height,
            canvas.screen,
            area.x,
            area.y,
            area.width,
            area.height,
            SRCCOPY,
        )
    };
    if copied == 0 {
        return Err(io::Error::other("the screen cannot be seen now. It may be locked"));
    }
    draw_pointer(&canvas, area, scale);

    // SAFETY: an all-zero value is valid for this plain C struct.
    let mut info: BITMAPINFO = unsafe { zeroed() };
    info.bmiHeader = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: width,
        biHeight: -height, // from top to bottom
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        ..info.bmiHeader
    };
    let mut bytes = vec![0_u8; width as usize * height as usize * 4];
    // SAFETY: `bytes` holds `height` lines of `width` pixels with 4 bytes, as `info` says.
    let lines = unsafe {
        GetDIBits(
            canvas.screen,
            canvas.bitmap,
            0,
            height as u32,
            bytes.as_mut_ptr().cast(),
            &raw mut info,
            DIB_RGB_COLORS,
        )
    };
    if lines != height {
        return Err(io::Error::other("the picture of the screen is not complete"));
    }
    let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
    for [blue, green, red, _] in bytes.as_chunks::<4>().0 {
        rgb.extend_from_slice(&[*red, *green, *blue]);
    }
    Ok(Picture { width: width as u32, height: height as u32, rgb })
}

/// The pointer is not part of the screen's picture, so it is drawn in. Failing is harmless.
fn draw_pointer(canvas: &Canvas, area: Area, scale: f64) {
    // SAFETY: an all-zero value is valid for these plain C structs.
    let (mut cursor, mut icon): (CURSORINFO, ICONINFO) = unsafe { (zeroed(), zeroed()) };
    cursor.cbSize = size_of::<CURSORINFO>() as u32;
    // SAFETY: `cursor` has its size set.
    if unsafe { GetCursorInfo(&raw mut cursor) } == 0 || cursor.flags != CURSOR_SHOWING {
        return;
    }
    // SAFETY: the handle comes from Windows. The two bitmaps it returns are freed below.
    if unsafe { GetIconInfo(cursor.hCursor, &raw mut icon) } == 0 {
        return;
    }
    let at = |position: i32, start: i32, spot: u32| {
        (f64::from(position - start) * scale) as i32 - spot as i32
    };
    let x = at(cursor.ptScreenPos.x, area.x, icon.xHotspot);
    let y = at(cursor.ptScreenPos.y, area.y, icon.yHotspot);
    // SAFETY: all handles are valid here, and the bitmaps are not used afterwards.
    unsafe {
        DrawIconEx(canvas.memory, x, y, cursor.hCursor, 0, 0, 0, null_mut(), DI_NORMAL);
        DeleteObject(icon.hbmMask);
        DeleteObject(icon.hbmColor);
    }
}

// ----- mouse and keyboard -----

fn send(inputs: &[INPUT]) -> io::Result<()> {
    // SAFETY: the pointer and count describe `inputs`, and the size is that of one element.
    let sent =
        unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) };
    if sent as usize == inputs.len() {
        Ok(())
    } else {
        Err(io::Error::other("Windows did not accept the input. The screen may be locked"))
    }
}

fn mouse(flags: u32, data: i32, at: Option<(i32, i32)>) -> INPUT {
    // SAFETY: an all-zero value is valid for this plain C struct.
    let mut input: INPUT = unsafe { zeroed() };
    input.r#type = INPUT_MOUSE;
    let mut flags = flags;
    if let Some((x, y)) = at {
        // SAFETY: these calls only read sizes.
        let (left, top, width, height) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        // Windows counts 65536 steps over all screens. The middle of a pixel survives rounding.
        let steps = |position: i32, start: i32, size: i32| {
            let position = (i64::from(position) - i64::from(start)) * 2 + 1;
            (position * 65536 / (i64::from(size.max(1)) * 2)) as i32
        };
        input.Anonymous.mi.dx = steps(x, left, width);
        input.Anonymous.mi.dy = steps(y, top, height);
        flags |= MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
    }
    input.Anonymous.mi.mouseData = data as u32;
    input.Anonymous.mi.dwFlags = flags;
    input
}

pub fn move_pointer(x: i32, y: i32) -> io::Result<()> {
    let _real = RealPixels::new();
    send(&[mouse(0, 0, Some((x, y)))])
}

/// Presses or lets go of a mouse button where the pointer is.
pub fn press_button(button: Button, down: bool) -> io::Result<()> {
    let flags = match (button, down) {
        (Button::Left, true) => MOUSEEVENTF_LEFTDOWN,
        (Button::Left, false) => MOUSEEVENTF_LEFTUP,
        (Button::Right, true) => MOUSEEVENTF_RIGHTDOWN,
        (Button::Right, false) => MOUSEEVENTF_RIGHTUP,
        (Button::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
        (Button::Middle, false) => MOUSEEVENTF_MIDDLEUP,
    };
    send(&[mouse(flags, 0, None)])
}

/// Turns the wheel. Positive means down or to the right.
pub fn turn_wheel(notches: i32, sideways: bool) -> io::Result<()> {
    let notches = notches.clamp(-100, 100) * 120;
    let input = if sideways {
        mouse(MOUSEEVENTF_HWHEEL, notches, None)
    } else {
        mouse(MOUSEEVENTF_WHEEL, -notches, None)
    };
    send(&[input])
}

fn key(code: u16, unicode: u16, flags: u32) -> INPUT {
    // SAFETY: an all-zero value is valid for this plain C struct.
    let mut input: INPUT = unsafe { zeroed() };
    input.r#type = INPUT_KEYBOARD;
    input.Anonymous.ki.wVk = code;
    input.Anonymous.ki.wScan = unicode;
    input.Anonymous.ki.dwFlags = flags;
    input
}

/// Types a text into the focused window, whatever the keyboard layout is.
pub fn type_text(text: &str) -> io::Result<()> {
    let mut inputs = Vec::with_capacity(text.len() * 2);
    for letter in text.chars() {
        let named = match letter {
            '\r' => continue,
            '\n' => VK_RETURN,
            '\t' => VK_TAB,
            _ => 0,
        };
        if named != 0 {
            inputs.extend([key(named, 0, 0), key(named, 0, KEYEVENTF_KEYUP)]);
            continue;
        }
        for unit in letter.encode_utf16(&mut [0; 2]) {
            inputs.push(key(0, *unit, KEYEVENTF_UNICODE));
            inputs.push(key(0, *unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
        }
    }
    if inputs.is_empty() { Ok(()) } else { send(&inputs) }
}

/// Keys in the extra block need a mark, or Windows takes them for the number pad.
const EXTRA: [u16; 11] = [
    VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN, VK_HOME, VK_END, VK_PRIOR, VK_NEXT, VK_INSERT, VK_DELETE,
    VK_LWIN,
];

fn key_codes(name: &str) -> Option<Vec<u16>> {
    let one = |code: u16| Some(vec![code]);
    match name {
        "ctrl" | "control" => one(VK_CONTROL),
        "shift" => one(VK_SHIFT),
        "alt" => one(VK_MENU),
        "win" | "windows" | "super" | "meta" | "cmd" => one(VK_LWIN),
        "enter" | "return" => one(VK_RETURN),
        "esc" | "escape" => one(VK_ESCAPE),
        "tab" => one(VK_TAB),
        "space" => one(VK_SPACE),
        "backspace" => one(VK_BACK),
        "delete" | "del" => one(VK_DELETE),
        "insert" | "ins" => one(VK_INSERT),
        "home" => one(VK_HOME),
        "end" => one(VK_END),
        "pageup" | "page_up" | "pgup" => one(VK_PRIOR),
        "pagedown" | "page_down" | "pgdn" => one(VK_NEXT),
        "left" => one(VK_LEFT),
        "right" => one(VK_RIGHT),
        "up" => one(VK_UP),
        "down" => one(VK_DOWN),
        "printscreen" | "print_screen" => one(VK_SNAPSHOT),
        "plus" => key_codes("+"),
        _ => {
            if let Some(number) = name.strip_prefix('f').and_then(|rest| rest.parse::<u16>().ok())
                && (1..=24).contains(&number)
            {
                return one(VK_F1 + number - 1);
            }
            let mut letters = name.encode_utf16();
            let (Some(letter), None) = (letters.next(), letters.next()) else { return None };
            // SAFETY: a plain function of one value.
            let found = unsafe { VkKeyScanW(letter) };
            let (code, held) = (found as u16 & 0xff, found as u16 >> 8);
            if found == -1 {
                return None;
            }
            let held = [(1, VK_SHIFT), (2, VK_CONTROL), (4, VK_MENU)]
                .into_iter()
                .filter(|(bit, _)| held & bit != 0)
                .map(|(_, code)| code);
            Some(held.chain([code]).collect())
        }
    }
}

/// The keys in a combination such as `ctrl+shift+s`.
pub struct Keys(Vec<u16>);

impl Keys {
    /// `None` if it has a key with an unknown name.
    pub fn parse(combination: &str) -> Option<Self> {
        let combination = combination.trim().to_lowercase();
        let names: Vec<&str> = match combination.as_str() {
            "+" => vec!["+"],
            text => text.split('+').map(str::trim).collect(),
        };
        let mut codes: Vec<u16> = Vec::new();
        for name in names {
            for code in key_codes(name)? {
                if !codes.contains(&code) {
                    codes.push(code);
                }
            }
        }
        (codes.len() <= 8).then_some(Self(codes))
    }

    fn inputs(&self, down: bool) -> Vec<INPUT> {
        let flags = if down { 0 } else { KEYEVENTF_KEYUP };
        let one = |code: &u16| {
            let extra = if EXTRA.contains(code) { KEYEVENTF_EXTENDEDKEY } else { 0 };
            key(*code, 0, flags | extra)
        };
        if down {
            self.0.iter().map(one).collect()
        } else {
            self.0.iter().rev().map(one).collect()
        }
    }

    pub fn hold(&self) -> io::Result<()> {
        send(&self.inputs(true))
    }

    pub fn release(&self) -> io::Result<()> {
        send(&self.inputs(false))
    }

    /// Presses and lets go of all keys in one step, so that nothing can stay down.
    pub fn press(&self) -> io::Result<()> {
        let mut inputs = self.inputs(true);
        inputs.extend(self.inputs(false));
        send(&inputs)
    }
}

// ----- noticing the user -----

const USER_INPUT: u32 = WM_APP + 1;
const NEW_LABEL: u32 = WM_APP + 2;
/// A desk that is bumped moves the mouse a little. That is not the user taking over.
const MOVED_ENOUGH: i32 = 12;
const MOVE_PAUSE: u32 = 500;

thread_local! {
    /// How far the mouse went lately, and when it last moved.
    static MOVED: Cell<(i32, u32)> = const { Cell::new((0, 0)) };
}

fn tell_loop() {
    // SAFETY: posts a message without pointers to this thread's own queue.
    unsafe { PostThreadMessageW(GetCurrentThreadId(), USER_INPUT, 0, 0) };
}

unsafe extern "system" fn on_mouse(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: Windows passes this struct to hooks of this kind.
        let event = unsafe { &*(data as *const MSLLHOOKSTRUCT) };
        if event.flags & LLMHF_INJECTED == 0 {
            if message as u32 == WM_MOUSEMOVE {
                let mut now = POINT { x: event.pt.x, y: event.pt.y };
                // SAFETY: `now` is writable. If the call fails, it stays as it is.
                unsafe { GetCursorPos(&raw mut now) };
                let step = (event.pt.x - now.x).abs() + (event.pt.y - now.y).abs();
                let (far, last) = MOVED.get();
                let far = if event.time.wrapping_sub(last) > MOVE_PAUSE { 0 } else { far };
                MOVED.set((far.saturating_add(step), event.time));
                if far + step >= MOVED_ENOUGH {
                    tell_loop();
                }
            } else {
                tell_loop();
            }
        }
    }
    // SAFETY: passes on exactly what was received.
    unsafe { CallNextHookEx(null_mut(), code, message, data) }
}

unsafe extern "system" fn on_key(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: Windows passes this struct to hooks of this kind.
        let event = unsafe { &*(data as *const KBDLLHOOKSTRUCT) };
        if event.flags & LLKHF_INJECTED == 0 {
            tell_loop();
        }
    }
    // SAFETY: passes on exactly what was received.
    unsafe { CallNextHookEx(null_mut(), code, message, data) }
}

unsafe extern "system" fn bar_events(
    window: HWND,
    message: u32,
    first: WPARAM,
    second: LPARAM,
) -> LRESULT {
    if message == WM_PAINT {
        paint_bar(window);
        return 0;
    }
    // SAFETY: passes on exactly what was received.
    unsafe { DefWindowProcW(window, message, first, second) }
}

const BAR_COLOUR: COLORREF = 0x0026_1fc4; // red, written as blue, green, red

fn paint_bar(window: HWND) {
    // SAFETY: all-zero values are valid for these plain C structs.
    let (mut paint, mut area): (PAINTSTRUCT, RECT) = unsafe { (zeroed(), zeroed()) };
    let mut text = [0_u16; 200];
    let font_name = wide("Segoe UI");
    // SAFETY: called only for our own window while it is painted. Every object made here is
    // freed here, after the old one was put back.
    unsafe {
        let length = GetWindowTextW(window, text.as_mut_ptr(), text.len() as i32);
        let context = BeginPaint(window, &raw mut paint);
        GetClientRect(window, &raw mut area);
        let brush = CreateSolidBrush(BAR_COLOUR);
        FillRect(context, &raw const area, brush);
        DeleteObject(brush);
        let font = CreateFontW(
            -(area.bottom * 4 / 9),
            0,
            0,
            0,
            FW_SEMIBOLD as i32,
            0,
            0,
            0,
            u32::from(DEFAULT_CHARSET),
            0,
            0,
            0,
            0,
            font_name.as_ptr(),
        );
        let before = SelectObject(context, font);
        SetBkMode(context, TRANSPARENT as i32);
        SetTextColor(context, 0x00ff_ffff);
        let how = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
        DrawTextW(context, text.as_ptr(), length, &raw mut area, how);
        SelectObject(context, before);
        DeleteObject(font);
        EndPaint(window, &raw const paint);
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// A bar at the top of the main screen that clicks go through and pictures do not show.
fn open_bar(label: &str) -> HWND {
    let class = wide("KarkhanaDesktopBar");
    // SAFETY: the strings outlive the calls, and the window belongs to this thread.
    unsafe {
        let program = GetModuleHandleW(null());
        let mut about: WNDCLASSW = zeroed();
        about.lpfnWndProc = Some(bar_events);
        about.hInstance = program;
        about.lpszClassName = class.as_ptr();
        // Fails if an earlier bar made it already, which is fine.
        RegisterClassW(&raw const about);
        let unit = GetDpiForSystem() as i32;
        let (width, height) = (520 * unit / 96, 32 * unit / 96);
        let window = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            class.as_ptr(),
            wide(label).as_ptr(),
            WS_POPUP,
            (GetSystemMetrics(SM_CXSCREEN) - width) / 2,
            0,
            width,
            height,
            null_mut(),
            null_mut(),
            program,
            null(),
        );
        if !window.is_null() {
            let round = height / 2;
            // Windows owns the region afterwards.
            let shape = CreateRoundRectRgn(0, -round, width + 1, height + 1, round, round);
            SetWindowRgn(window, shape, 0);
            SetLayeredWindowAttributes(window, 0, 235, LWA_ALPHA);
            SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE);
            ShowWindow(window, SW_SHOWNOACTIVATE);
        }
        window
    }
}

/// While it exists, a bar on the screen says that a program uses the PC, and `on_input` is
/// called whenever the user moves the mouse or presses a key.
pub struct Watch {
    thread_id: u32,
    label: Arc<Mutex<String>>,
    thread: Option<JoinHandle<()>>,
}

impl Watch {
    pub fn start(label: &str, on_input: impl Fn() + Send + 'static) -> io::Result<Self> {
        let shown = Arc::new(Mutex::new(label.to_owned()));
        let label = shown.clone();
        let (ready, started) = mpsc::channel();
        let thread = std::thread::Builder::new().name("desktop-watch".into()).spawn(move || {
            watch(&label, &ready, &on_input);
        })?;
        match started.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(thread_id)) => Ok(Self { thread_id, label: shown, thread: Some(thread) }),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(io::Error::other("the user's input cannot be noticed")),
        }
    }

    pub fn set_label(&self, label: &str) {
        label.clone_into(&mut self.label.lock().unwrap_or_else(PoisonError::into_inner));
        // SAFETY: posts a message without pointers.
        unsafe { PostThreadMessageW(self.thread_id, NEW_LABEL, 0, 0) };
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // SAFETY: posts a message without pointers.
        unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn watch(label: &Mutex<String>, ready: &mpsc::Sender<io::Result<u32>>, on_input: &dyn Fn()) {
    let text = || label.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let _real = RealPixels::new();
    // SAFETY: an all-zero value is valid for this plain C struct.
    let mut message: MSG = unsafe { zeroed() };
    // SAFETY: the hook functions have the required form and stay for the whole program. Both
    // hooks and the window are removed below, on the thread that made them.
    unsafe {
        // This makes the thread's message queue, which others post to.
        PeekMessageW(&raw mut message, null_mut(), 0, 0, PM_NOREMOVE);
        let program = GetModuleHandleW(null());
        let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), program, 0);
        let keys = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), program, 0);
        if mouse.is_null() || keys.is_null() {
            let _ = ready.send(Err(io::Error::last_os_error()));
        } else {
            let bar = open_bar(&text());
            let _ = ready.send(Ok(GetCurrentThreadId()));
            while GetMessageW(&raw mut message, null_mut(), 0, 0) > 0 {
                match message.message {
                    USER_INPUT if message.hwnd.is_null() => on_input(),
                    NEW_LABEL if message.hwnd.is_null() => {
                        SetWindowTextW(bar, wide(&text()).as_ptr());
                        InvalidateRect(bar, null(), 0);
                    }
                    _ => {
                        TranslateMessage(&raw const message);
                        DispatchMessageW(&raw const message);
                    }
                }
            }
            DestroyWindow(bar);
        }
        UnhookWindowsHookEx(mouse);
        UnhookWindowsHookEx(keys);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_key_names() {
        let codes = |text: &str| Keys::parse(text).map(|keys| keys.0);
        assert_eq!(codes("ctrl+shift+esc"), Some(vec![VK_CONTROL, VK_SHIFT, VK_ESCAPE]));
        assert_eq!(codes("Ctrl + F5"), Some(vec![VK_CONTROL, VK_F1 + 4]));
        assert_eq!(codes("a"), Some(vec![0x41]));
        assert_eq!(codes("A+A"), codes("a"));
        assert!(codes("ctrl+nonsense").is_none());
        assert!(codes("").is_none());
        assert!(codes("f25").is_none());
    }

    #[test]
    fn sees_the_main_screen() {
        // A PC without a screen, such as a build server, has none to see.
        let Some(main) = screens().first().copied() else { return };
        let Ok(picture) = capture(main, 640) else { return };
        assert!(picture.width <= 640 && picture.height <= 640);
        assert_eq!(picture.rgb.len(), (picture.width * picture.height * 3) as usize);
        assert!(capture(Area::default(), 640).is_err());
    }

    /// Moves the real mouse for a moment, so it only runs when asked for.
    #[test]
    #[ignore = "moves the mouse"]
    fn the_pointer_goes_where_it_should() {
        let _real = RealPixels::new();
        let place = || {
            let mut now = POINT { x: 0, y: 0 };
            // SAFETY: `now` is writable.
            unsafe { GetCursorPos(&raw mut now) };
            (now.x, now.y)
        };
        let before = place();
        let main = screens()[0];
        let wanted = [(3, 5), (main.width / 2, 7), (main.width - 4, main.height - 6)];
        let reached: Vec<_> = wanted
            .iter()
            .map(|(x, y)| {
                move_pointer(*x, *y).unwrap();
                place()
            })
            .collect();
        move_pointer(before.0, before.1).unwrap();
        assert_eq!(reached, wanted);
        assert_eq!(place(), before);
    }
}
