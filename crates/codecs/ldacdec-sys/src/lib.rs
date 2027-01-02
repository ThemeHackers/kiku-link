//! libldacdec, the reverse-engineered LDAC decoder
//! (https://github.com/hegdi/libldacdec, MIT), built from the git submodule
//! extern/libldacdec.
//!
//! [`Decoder`] owns the C decoder through an opaque handle and checks what
//! the C code cannot (frame bounds, output buffer size), so callers need no
//! `unsafe`. The C library decodes one LDAC frame per call to 16-bit
//! interleaved PCM: 128 samples per channel at 44.1 / 48 kHz, 256 at 88.2 /
//! 96 kHz; mono or stereo (dual channel is rejected).

use std::ffi::{c_int, c_void};
use std::fmt;
use std::ptr::NonNull;
use std::sync::Mutex;

/// Largest frame libldacdec decodes: 256 samples per channel (88.2 / 96 kHz)
pub const MAX_FRAME_SAMPLES: usize = 256;
/// Most channels a frame carries (mono or stereo)
pub const MAX_CHANNELS: usize = 2;
/// Samples of interleaved PCM one frame can fill
pub const MAX_PCM: usize = MAX_FRAME_SAMPLES * MAX_CHANNELS;

/// ldacdecInit writes process-global Huffman and MDCT tables and ldacDecode
/// reads them, so calls into the C library are serialized like LHDC V5's.
static DECODER_LOCK: Mutex<()> = Mutex::new(());

unsafe extern "C" {
    fn br_ldacdec_create() -> *mut c_void;
    fn br_ldacdec_destroy(handle: *mut c_void);
    fn br_ldacdec_decode(
        handle: *mut c_void,
        data: *const u8,
        len: c_int,
        pcm: *mut i16,
        pcm_cap: c_int,
        bytes_used: *mut c_int,
        samples: *mut c_int,
        channels: *mut c_int,
        rate: *mut c_int,
    ) -> c_int;
}

/// Why the decoder refused a frame
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The C decoder handle could not be created
    Alloc,
    /// No frame or a frame shorter than its 3-byte header
    BadFrame,
    /// The frame does not start with 0xAA
    NoSync,
    /// The frame header's length runs past the buffer
    Truncated,
    /// A sample rate or channel configuration libldacdec does not know
    BadHeader,
    /// Dual channel (two mono blocks), which libldacdec does not decode
    DualChannel,
    /// The PCM buffer is smaller than [`MAX_PCM`]
    BufferTooSmall,
    /// The C decoder failed on the frame
    Decode,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Error::Alloc => "the LDAC decoder did not open",
            Error::BadFrame => "not an LDAC frame",
            Error::NoSync => "no LDAC frame sync (0xAA)",
            Error::Truncated => "LDAC frame runs past the end of the packet",
            Error::BadHeader => "bad LDAC frame header",
            Error::DualChannel => "LDAC dual channel is not decoded",
            Error::BufferTooSmall => "PCM buffer too small for an LDAC frame",
            Error::Decode => "LDAC decoding error",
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
    /// Sample rate of the stream
    pub rate: u32,
}

/// One LDAC decoder (`ldacdec_t` behind an opaque C handle)
pub struct Decoder {
    handle: NonNull<c_void>,
}

// SAFETY: the handle is plain heap memory owned by this value, with no
// thread affinity in libldacdec; moving it to another thread is fine. It is
// not Sync: &mut self keeps calls on one thread at a time.
unsafe impl Send for Decoder {}

impl Decoder {
    /// Creates and initializes a decoder (`ldacdecInit`)
    pub fn new() -> Result<Decoder, Error> {
        let _guard = DECODER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: no arguments; returns an owned handle or NULL
        let raw = unsafe { br_ldacdec_create() };
        NonNull::new(raw).map(|handle| Decoder { handle }).ok_or(Error::Alloc)
    }

    /// Decodes one LDAC frame at the start of `frame` into `pcm` (interleaved
    /// 16-bit; `pcm` must hold at least [`MAX_PCM`] samples)
    pub fn decode(&mut self, frame: &[u8], pcm: &mut [i16]) -> Result<Decoded, Error> {
        if frame.len() > c_int::MAX as usize || pcm.len() > c_int::MAX as usize {
            return Err(Error::BadFrame);
        }
        let (mut bytes_used, mut samples, mut channels, mut rate): (c_int, c_int, c_int, c_int) = (0, 0, 0, 0);
        let _guard = DECODER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: the handle is valid (owned by self); frame and pcm are
        // valid for the lengths passed; the four out parameters point to
        // locals. The C shim checks the frame length against `frame.len()`
        // and the output capacity against `pcm.len()` before decoding.
        let ret = unsafe {
            br_ldacdec_decode(
                self.handle.as_ptr(),
                frame.as_ptr(),
                frame.len() as c_int,
                pcm.as_mut_ptr(),
                pcm.len() as c_int,
                &mut bytes_used,
                &mut samples,
                &mut channels,
                &mut rate,
            )
        };
        match ret {
            0 => Ok(Decoded {
                bytes_used: bytes_used.max(0) as usize,
                samples: samples.max(0) as usize,
                channels: channels.max(0) as usize,
                rate: rate.max(0) as u32,
            }),
            -1 => Err(Error::BadFrame),
            -2 => Err(Error::NoSync),
            -3 => Err(Error::Truncated),
            -4 => Err(Error::BadHeader),
            -5 => Err(Error::DualChannel),
            -6 => Err(Error::BufferTooSmall),
            _ => Err(Error::Decode),
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: the handle was returned by br_ldacdec_create and is freed once
        unsafe { br_ldacdec_destroy(self.handle.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_frames_are_bounded() {
        let mut d = Decoder::new().unwrap();
        let mut pcm = [0i16; MAX_PCM];
        // Short frame at the end of the packet, out-of-range band count and
        // gradient end unit, and a truncated header: none may read or write
        // past the packet or the decoder's arrays.
        let frames: &[&[u8]] = &[
            &[0xAA, 0x30, 0x00, 0x00],
            &[0xAA, 0x30, 0x1C, 0xF0, 0, 0, 0, 0, 0, 0, 0],
            &[0xAA, 0x30, 0x1C, 0xE0, 0x03, 0xF0, 0, 0, 0, 0, 0],
            &[0xAA, 0x30, 0x1C],
        ];
        for frame in frames {
            if let Ok(decoded) = d.decode(frame, &mut pcm) {
                assert!(decoded.bytes_used <= frame.len());
                assert!(decoded.samples * decoded.channels <= MAX_PCM);
            }
        }
    }
}
