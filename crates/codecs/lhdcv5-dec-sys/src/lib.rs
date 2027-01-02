//! The LHDC V5 decoder (https://github.com/WillyBilly06/LHDC-V5-Decoder,
//! Apache-2.0), built from the copy in decoder/ (SOURCE.txt).
//!
//! [`Decoder`] owns the C decoder and its workspace through an opaque handle
//! and checks what the C code cannot (configuration, frame and output
//! bounds), so callers need no `unsafe`. The decoder decodes one LHDC V5
//! frame per call: 5 ms of interleaved PCM at 44.1 / 48 / 96 / 192 kHz,
//! 240 / 240 / 480 / 960 samples per channel, mono or stereo. A stream is
//! configured with its rate, bit depth (16, 24 or 32) and channels; 24 and
//! 32-bit output is reduced to 16-bit PCM here.

use std::ffi::{c_int, c_void};
use std::fmt;
use std::ptr::NonNull;
use std::sync::Mutex;

/// Most samples per channel one 5 ms frame produces (192 kHz)
pub const MAX_FRAME_SAMPLES: usize = 960;
/// Most channels a stream carries
pub const MAX_CHANNELS: usize = 2;
/// Samples of interleaved PCM one frame can fill
pub const MAX_PCM: usize = MAX_FRAME_SAMPLES * MAX_CHANNELS;

/// The C decoder keeps its IMDCT tables and FAC models in process-wide
/// globals that every decoder shares and reinitializes per frame (even
/// freeing another rate's tables). Calls into the C library are serialized
/// so two decoders (or two streams at different rates) cannot race on them.
static DECODER_LOCK: Mutex<()> = Mutex::new(());

unsafe extern "C" {
    fn br_lhdcv5_dec_create(sample_rate: u32, bit_depth: u8, channels: u8) -> *mut c_void;
    fn br_lhdcv5_dec_destroy(handle: *mut c_void);
    fn br_lhdcv5_dec_decode(
        handle: *mut c_void,
        data: *const u8,
        len: usize,
        pcm: *mut i16,
        pcm_cap: u32,
        bytes_used: *mut usize,
        samples: *mut u32,
        channels: *mut u8,
    ) -> c_int;
}

/// Why the decoder refused a frame
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The C decoder handle could not be created
    Alloc,
    /// A sample rate, bit depth or channel count the decoder does not take
    BadConfig,
    /// No frame, or a frame shorter than its 2-byte header
    BadFrame,
    /// A frame's payload runs past the end of the packet
    Truncated,
    /// The PCM buffer is too small for a frame
    BufferTooSmall,
    /// The bitstream is not an LHDC V5 frame
    Bitstream,
    /// The C decoder failed on the frame
    Decode,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Error::Alloc => "the LHDC V5 decoder did not open",
            Error::BadConfig => "unsupported LHDC V5 rate, bit depth or channel count",
            Error::BadFrame => "not an LHDC V5 frame",
            Error::Truncated => "LHDC V5 frame runs past the end of the packet",
            Error::BufferTooSmall => "PCM buffer too small for an LHDC V5 frame",
            Error::Bitstream => "LHDC V5 bitstream error",
            Error::Decode => "LHDC V5 decoding error",
        })
    }
}

impl std::error::Error for Error {}

/// What one decoded frame produced
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decoded {
    /// Bytes the frame took from the input
    pub bytes_used: usize,
    /// Samples per channel
    pub samples: usize,
    /// Channels in the interleaved PCM (1 or 2)
    pub channels: usize,
}

/// One LHDC V5 decoder (`lhdc_decoder_t` behind an opaque C handle)
pub struct Decoder {
    handle: NonNull<c_void>,
}

// SAFETY: the handle is plain heap memory owned by this value, with no
// thread affinity in the decoder; moving it to another thread is fine. It is
// not Sync: &mut self keeps calls on one thread at a time.
unsafe impl Send for Decoder {}

impl Decoder {
    /// Creates and configures a decoder for a stream at `sample_rate` Hz,
    /// `bit_depth` bits (16, 24 or 32) and `channels` (1 or 2)
    pub fn new(sample_rate: u32, bit_depth: u8, channels: u8) -> Result<Decoder, Error> {
        if !matches!(sample_rate, 44_100 | 48_000 | 96_000 | 192_000)
            || !matches!(bit_depth, 16 | 24 | 32)
            || !(1..=2).contains(&channels)
        {
            return Err(Error::BadConfig);
        }
        let _guard = DECODER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: plain arguments; returns an owned handle or NULL
        let raw = unsafe { br_lhdcv5_dec_create(sample_rate, bit_depth, channels) };
        NonNull::new(raw).map(|handle| Decoder { handle }).ok_or(Error::Alloc)
    }

    /// Decodes one LHDC V5 frame (`[u16 LE header][payload]`) at the start of
    /// `frame` into `pcm` (interleaved 16-bit)
    pub fn decode(&mut self, frame: &[u8], pcm: &mut [i16]) -> Result<Decoded, Error> {
        if frame.len() < 4 {
            return Err(Error::Truncated);
        }
        if pcm.is_empty() {
            return Err(Error::BufferTooSmall);
        }
        let _guard = DECODER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (mut bytes_used, mut samples, mut channels): (usize, u32, u8) = (0, 0, 0);
        // SAFETY: the handle is valid (owned by self); frame and pcm are
        // valid for the lengths passed; the three out parameters point to
        // locals. The C shim checks the frame length and clamps the output
        // capacity against the PCM buffer and its scratch before decoding.
        let ret = unsafe {
            br_lhdcv5_dec_decode(
                self.handle.as_ptr(),
                frame.as_ptr(),
                frame.len(),
                pcm.as_mut_ptr(),
                pcm.len().min(u32::MAX as usize) as u32,
                &mut bytes_used,
                &mut samples,
                &mut channels,
            )
        };
        match ret {
            0 => Ok(Decoded { bytes_used, samples: samples as usize, channels: usize::from(channels) }),
            -2 => Err(Error::BadFrame),
            -5 => Err(Error::BufferTooSmall),
            -6 | -7 => Err(Error::Bitstream),
            -8 | -9 => Err(Error::BadConfig),
            -10 => Err(Error::Truncated),
            _ => Err(Error::Decode),
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: the handle is valid and owned by self; destroy frees it once
        unsafe { br_lhdcv5_dec_destroy(self.handle.as_ptr()) };
    }
}
