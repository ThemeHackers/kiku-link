//! Optional x64 Blood converter. Only the interactive core loads the DLL,
//! from its own directory, before an encoder starts.
use std::ffi::{c_char, c_void};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

type Convert = unsafe extern "C" fn(*const f32, usize, *mut i32, usize) -> i32;

static CONVERT: OnceLock<Convert> = OnceLock::new();
static FAILED: AtomicBool = AtomicBool::new(false);

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryExW(path: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
    fn FreeLibrary(module: *mut c_void) -> i32;
}

// BLOOD_CPU=x86-64-v3. Check before loading even the DLL's startup code.
fn supported() -> bool {
    is_x86_feature_detected!("cmpxchg16b")
        && is_x86_feature_detected!("sse3")
        && is_x86_feature_detected!("ssse3")
        && is_x86_feature_detected!("sse4.1")
        && is_x86_feature_detected!("sse4.2")
        && is_x86_feature_detected!("popcnt")
        && is_x86_feature_detected!("avx")
        && is_x86_feature_detected!("avx2")
        && is_x86_feature_detected!("bmi1")
        && is_x86_feature_detected!("bmi2")
        && is_x86_feature_detected!("f16c")
        && is_x86_feature_detected!("fma")
        && is_x86_feature_detected!("lzcnt")
        && is_x86_feature_detected!("movbe")
}

/// A successful load keeps one module reference for the process lifetime.
pub fn install() -> io::Result<()> {
    if !supported() {
        return Err(io::Error::other("Blood PCM needs x86-64-v3"));
    }
    let dll = std::env::current_exe()?.with_file_name("bluecaster-pcm-v1.dll");
    let path: Vec<u16> = dll.as_os_str().encode_wide().chain([0]).collect();
    const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x800;
    // SAFETY: absolute nul-terminated path, dependencies only from System32.
    let module = unsafe { LoadLibraryExW(path.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    if module.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: module is loaded and the symbol is a nul-terminated C string.
    let address = unsafe { GetProcAddress(module, c"bluecaster_pcm_i32_v1".as_ptr()) };
    let result = if address.is_null() {
        Err(io::Error::last_os_error())
    } else {
        // SAFETY: the versioned export has the signature in Blood's generated header.
        let convert = unsafe { std::mem::transmute::<*mut c_void, Convert>(address) };
        let src = [0.0, -0.5, 0.5, 1.0, -1.0, f32::NAN, 1.25, -2.0, 0.25];
        let mut dst = [0; 9];
        // SAFETY: disjoint arrays of exactly the lengths passed to Blood.
        let ok = unsafe { convert(src.as_ptr(), src.len(), dst.as_mut_ptr(), dst.len()) };
        if ok == 1 && dst == src.map(|x| (x.clamp(-1.0, 1.0) as f64 * 2147483647.0) as i32) {
            if CONVERT.set(convert).is_ok() {
                return Ok(());
            }
            Ok(())
        } else {
            Err(io::Error::other("Blood PCM self-test failed"))
        }
    };
    // SAFETY: releases only this call's unused reference.
    unsafe { FreeLibrary(module) };
    result
}

pub fn bytes(src: &[u8], dst: &mut [i32]) -> bool {
    if src.len() != size_of_val(dst) || !src.as_ptr().cast::<f32>().is_aligned() {
        return false;
    }
    // SAFETY: aligned, initialized little-endian bytes of whole f32s, with
    // every bit pattern valid. The slice cannot outlive the borrowed bytes.
    samples(unsafe { std::slice::from_raw_parts(src.as_ptr().cast(), dst.len()) }, dst)
}

pub fn samples(src: &[f32], dst: &mut [i32]) -> bool {
    let Some(convert) = CONVERT.get() else { return false };
    if src.len() != dst.len() || FAILED.load(Ordering::Relaxed) {
        return false;
    }
    // SAFETY: the module stays loaded. Blood borrows disjoint buffers only
    // for the call. A trap returns zero, so Rust can redo the entire block.
    if unsafe { convert(src.as_ptr(), src.len(), dst.as_mut_ptr(), dst.len()) } == 1 {
        return true;
    }
    FAILED.store(true, Ordering::Relaxed);
    false
}
