//! The speech model, held in memory and asked again and again. This loads `parakeet.dll` of
//! whisper.cpp at run time, so Karkhana runs without it. The layouts follow `parakeet.h` of
//! release b5907; another release needs them checked again.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
};

#[repr(C)]
#[derive(Clone, Copy)]
struct ContextParams {
    use_gpu: bool,
    gpu_device: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FullParams {
    strategy: c_int,
    n_threads: c_int,
    offset_ms: c_int,
    duration_ms: c_int,
    no_context: bool,
    audio_ctx: c_int,
    /// Five callbacks, each with its user data. All stay as the library set them.
    callbacks: [*mut c_void; 10],
}

type LoadBackends = unsafe extern "C" fn(*const c_char);
type ContextDefaults = unsafe extern "C" fn() -> *mut ContextParams;
type FullDefaults = unsafe extern "C" fn(c_int) -> *mut FullParams;
type Init = unsafe extern "C" fn(*const c_char, ContextParams) -> *mut c_void;
type Full = unsafe extern "C" fn(*mut c_void, FullParams, *const f32, c_int) -> c_int;
type Count = unsafe extern "C" fn(*mut c_void) -> c_int;
type Text = unsafe extern "C" fn(*mut c_void, c_int) -> *const c_char;
type Free = unsafe extern "C" fn(*mut c_void);

/// Far more than a phrase has.
const MAX_SEGMENTS: c_int = 500;

/// A loaded model. It is used from one thread and freed when dropped.
pub struct Parakeet {
    context: *mut c_void,
    params: FullParams,
    full: Full,
    count: Count,
    text: Text,
    free: Free,
}

fn library(path: &Path) -> io::Result<HMODULE> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the path ends in zero. The flag makes its folder the one dependencies come from.
    let module =
        unsafe { LoadLibraryExW(wide.as_ptr(), null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
    if module.is_null() { Err(io::Error::last_os_error()) } else { Ok(module) }
}

/// # Safety
/// `T` must be the function pointer type the named export really has.
unsafe fn export<T: Copy>(module: HMODULE, name: &CStr) -> io::Result<T> {
    // SAFETY: the module is loaded and never unloaded, and the name ends in zero.
    let found = unsafe { GetProcAddress(module, name.as_ptr().cast()) }
        .ok_or_else(io::Error::last_os_error)?;
    // SAFETY: the caller promises the type; all function pointers are of one size.
    Ok(unsafe { std::mem::transmute_copy(&found) })
}

fn c_path(path: &Path) -> io::Result<CString> {
    let text = path.to_str().ok_or(io::ErrorKind::InvalidInput)?;
    CString::new(text).map_err(|_| io::ErrorKind::InvalidInput.into())
}

impl Parakeet {
    /// `folder` holds `parakeet.dll` and the `ggml` libraries it needs.
    pub fn load(folder: &Path, model: &Path, threads: usize) -> io::Result<Self> {
        let ggml = library(&folder.join("ggml.dll"))?;
        let parakeet = library(&folder.join("parakeet.dll"))?;
        let (folder, model) = (c_path(folder)?, c_path(model)?);
        // SAFETY: each type is the declaration in `ggml-backend.h` or `parakeet.h`. The
        // defaults are pointers the library allocated; they are copied, and left to live as
        // long as this short-lived process.
        unsafe {
            let backends: LoadBackends = export(ggml, c"ggml_backend_load_all_from_path")?;
            backends(folder.as_ptr());
            let context_defaults: ContextDefaults =
                export(parakeet, c"parakeet_context_default_params_by_ref")?;
            let full_defaults: FullDefaults =
                export(parakeet, c"parakeet_full_default_params_by_ref")?;
            let init: Init = export(parakeet, c"parakeet_init_from_file_with_params")?;
            let mut context_params =
                *context_defaults().as_ref().ok_or(io::ErrorKind::OutOfMemory)?;
            context_params.use_gpu = false;
            let mut params = *full_defaults(0).as_ref().ok_or(io::ErrorKind::OutOfMemory)?;
            params.n_threads = c_int::try_from(threads).unwrap_or(4);
            // Every call gets the whole phrase so far, so nothing is carried over.
            params.no_context = true;
            let full = export(parakeet, c"parakeet_full")?;
            let count = export(parakeet, c"parakeet_full_n_segments")?;
            let text = export(parakeet, c"parakeet_full_get_segment_text")?;
            let free = export(parakeet, c"parakeet_free")?;
            let context = init(model.as_ptr(), context_params);
            if context.is_null() {
                return Err(io::Error::other("the speech model could not be loaded"));
            }
            Ok(Self { context, params, full, count, text, free })
        }
    }

    /// Writes down sound of 16,000 samples a second.
    pub fn write_down(&mut self, samples: &[f32]) -> io::Result<String> {
        let length = c_int::try_from(samples.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
        // SAFETY: the context is live and used by this thread only, and the samples outlive
        // the call. Segment texts are read before the next call changes them.
        unsafe {
            let status = (self.full)(self.context, self.params, samples.as_ptr(), length);
            if status != 0 {
                return Err(io::Error::other(format!("the speech model failed ({status})")));
            }
            let mut said = String::new();
            for at in 0..(self.count)(self.context).min(MAX_SEGMENTS) {
                let segment = (self.text)(self.context, at);
                if !segment.is_null() {
                    said.push_str(&CStr::from_ptr(segment).to_string_lossy());
                }
            }
            Ok(said)
        }
    }
}

impl Drop for Parakeet {
    fn drop(&mut self) {
        // SAFETY: the context came from `init` and is freed once.
        unsafe { (self.free)(self.context) }
    }
}
