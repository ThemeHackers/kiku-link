//! Through the ALSA library of the system, which is loaded when it is needed.
//! What it opens may lead on to PipeWire or PulseAudio.
#![allow(unsafe_code)]

use std::ffi::{CStr, CString, c_char, c_int, c_long, c_uint, c_ulong, c_void};
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use libloading::Library;

use crate::log::warn;
use crate::player::RATE;

/// The functions of `alsa/pcm.h`, `control.h` and `error.h` used here
struct Alsa {
    open: unsafe extern "C" fn(*mut *mut c_void, *const c_char, c_int, c_int) -> c_int,
    close: unsafe extern "C" fn(*mut c_void) -> c_int,
    set_parameters: unsafe extern "C" fn(*mut c_void, c_int, c_int, c_uint, c_uint, c_int, c_uint) -> c_int,
    write: unsafe extern "C" fn(*mut c_void, *const c_void, c_ulong) -> c_long,
    recover: unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int,
    names: unsafe extern "C" fn(c_int, *const c_char, *mut *mut *mut c_void) -> c_int,
    name: unsafe extern "C" fn(*const c_void, *const c_char) -> *mut c_char,
    free_names: unsafe extern "C" fn(*mut *mut c_void) -> c_int,
    error: unsafe extern "C" fn(c_int) -> *const c_char,
    /// Of the C library: for what `name` returns
    free: unsafe extern "C" fn(*mut c_void),
    _library: Library,
}

impl Alsa {
    fn load() -> Result<Alsa, String> {
        let missing = |e| format!("Playback requires the ALSA library (libasound2): {e}");
        // SAFETY: the system's own library, whose start does nothing special;
        // the types are those of its headers. The functions go with it
        unsafe {
            let library = Library::new("libasound.so.2").map_err(missing)?;
            Ok(Alsa {
                open: *library.get(b"snd_pcm_open\0").map_err(missing)?,
                close: *library.get(b"snd_pcm_close\0").map_err(missing)?,
                set_parameters: *library.get(b"snd_pcm_set_params\0").map_err(missing)?,
                write: *library.get(b"snd_pcm_writei\0").map_err(missing)?,
                recover: *library.get(b"snd_pcm_recover\0").map_err(missing)?,
                names: *library.get(b"snd_device_name_hint\0").map_err(missing)?,
                name: *library.get(b"snd_device_name_get_hint\0").map_err(missing)?,
                free_names: *library.get(b"snd_device_name_free_hint\0").map_err(missing)?,
                error: *library.get(b"snd_strerror\0").map_err(missing)?,
                // Found through the libraries it needs itself
                free: *library.get(b"free\0").map_err(missing)?,
                _library: library,
            })
        }
    }

    fn check(&self, result: c_int) -> Result<(), String> {
        if result >= 0 {
            return Ok(());
        }
        // SAFETY: it returns a text for any number, which stays
        Err(unsafe { CStr::from_ptr((self.error)(result)) }.to_string_lossy().into_owned())
    }

    fn outputs(&self) -> Result<Vec<String>, String> {
        let mut hints: *mut *mut c_void = null_mut();
        // SAFETY: -1 is all cards; `hints` is written once
        self.check(unsafe { (self.names)(-1, c"pcm".as_ptr(), &raw mut hints) })?;
        let mut names = Vec::new();
        let mut hint = hints;
        // SAFETY: a list that ends with a null pointer, valid until it is
        // freed below
        unsafe {
            while !(*hint).is_null() {
                // No direction: both
                if self.told(*hint, c"IOID").is_none_or(|direction| direction == "Output") {
                    names.extend(self.told(*hint, c"NAME"));
                }
                hint = hint.add(1);
            }
            (self.free_names)(hints);
        }
        Ok(names)
    }

    /// # Safety
    /// `hint` must be of a list that is not freed yet
    unsafe fn told(&self, hint: *const c_void, what: &CStr) -> Option<String> {
        // SAFETY: it returns a new text, or null
        unsafe {
            let text = (self.name)(hint, what.as_ptr());
            if text.is_null() {
                return None;
            }
            let copy = CStr::from_ptr(text).to_string_lossy().into_owned();
            (self.free)(text.cast());
            Some(copy)
        }
    }
}

pub fn list() -> Result<Vec<String>, String> {
    Alsa::load()?.outputs()
}

struct Stream {
    alsa: Alsa,
    handle: *mut c_void,
}

// SAFETY: ALSA does not mind which thread uses a stream, if only one does
unsafe impl Send for Stream {}

impl Stream {
    fn open(alsa: Alsa, name: &str) -> Result<Stream, String> {
        const PLAYBACK: c_int = 0;
        const FLOAT: c_int = if cfg!(target_endian = "little") { 14 } else { 15 };
        const INTERLEAVED: c_int = 3;
        const LATENCY_US: c_uint = 40_000;
        let text = CString::new(name).map_err(|e| e.to_string())?;
        let mut handle = null_mut();
        // SAFETY: `handle` is written once, if this succeeds
        alsa.check(unsafe { (alsa.open)(&raw mut handle, text.as_ptr(), PLAYBACK, 0) })?;
        let stream = Stream { alsa, handle };
        // SAFETY: an open stream. Two channels; 1: ALSA may resample
        let set = unsafe { (stream.alsa.set_parameters)(stream.handle, FLOAT, INTERLEAVED, 2, RATE, 1, LATENCY_US) };
        stream.alsa.check(set)?;
        Ok(stream)
    }

    /// Waits until there is room
    fn write(&mut self, samples: &[f32]) -> Result<(), String> {
        let mut left = samples;
        while !left.is_empty() {
            // SAFETY: an open stream; `left` has that many frames of two
            // samples
            let written = unsafe { (self.alsa.write)(self.handle, left.as_ptr().cast(), left.len() as c_ulong / 2) };
            if written < 0 {
                // SAFETY: an open stream. It ran dry, or the PC slept
                self.alsa.check(unsafe { (self.alsa.recover)(self.handle, written as c_int, 1) })?;
            } else {
                left = &left[(written as usize * 2).min(left.len())..];
            }
        }
        Ok(())
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: open, and not used after this
        unsafe { (self.alsa.close)(self.handle) };
    }
}

pub struct Output {
    name: String,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Output {
    /// `fill` gets left and right in turn. It must not wait
    pub fn start(wanted: &str, mut fill: impl FnMut(&mut [f32]) + Send + 'static) -> Result<Output, String> {
        let alsa = Alsa::load()?;
        let mut names = alsa.outputs()?;
        let name = names.swap_remove(super::choose(&names, wanted)?);
        let mut stream = Stream::open(alsa, &name).map_err(|e| format!("{name}: {e}"))?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            // 10 ms
            let mut samples = [0.0; RATE as usize / 100 * 2];
            while !stopped.load(Ordering::Relaxed) {
                fill(&mut samples);
                if let Err(e) = stream.write(&samples) {
                    return warn(&format!("play: {e}"));
                }
            }
        });
        Ok(Output { name, stop, thread: Some(thread) })
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
