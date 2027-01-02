//! The decoder libraries of the system, loaded while the program runs. None
//! is needed: without one, its codecs are measured by their headers alone.
//!
//! Each library is loaded once and stays loaded. The functions are declared
//! as in the libraries' own headers, whose interfaces the numbers in the file
//! names stand for (`libsbc.so.1`).

use std::ffi::{c_int, c_uint, c_ulong, c_void};
use std::ptr::{NonNull, null_mut};
use std::sync::OnceLock;

use libloading::Library;

use crate::codecs::{Codec, Configuration, OPUS_RATE};

/// Whether audio of this codec can be decoded on this system
pub fn is_available(codec: Codec) -> bool {
    match codec {
        Codec::Ldac => false,
        Codec::Aac => aac_library().is_some(),
        Codec::Opus => opus_library().is_some(),
        _ if codec.is_aptx() => aptx_library().is_some(),
        _ => sbc_library().is_some(),
    }
}

/// The decoder of one stream
pub enum Decoder {
    Sbc(SbcDecoder),
    Aptx(AptxDecoder),
    Aac(AacDecoder),
    Opus(OpusDecoder),
}

impl Decoder {
    /// None: there is none for this codec here. An error: it did not start
    pub fn new(configuration: &Configuration) -> Result<Option<Decoder>, String> {
        let codec = configuration.codec;
        Ok(match codec {
            Codec::Opus if configuration.channels == 0 => None,
            Codec::Opus => {
                let new = |l| OpusDecoder::new(l, configuration.channels).map(Decoder::Opus);
                opus_library().map(new).transpose()?
            }
            Codec::Aac => aac_library().map(|l| AacDecoder::new(l).map(Decoder::Aac)).transpose()?,
            Codec::Ldac => None,
            _ if codec.is_aptx() => {
                let new = |l| AptxDecoder::new(l, codec == Codec::AptxHd).map(Decoder::Aptx);
                aptx_library().map(new).transpose()?
            }
            _ => sbc_library().map(|l| SbcDecoder::new(l).map(Decoder::Sbc)).transpose()?,
        })
    }
}

fn library(names: &[&str]) -> Option<Library> {
    names.iter().find_map(|name| {
        // SAFETY: these are the well-known decoder libraries, whose start-up
        // code only sets up their own data.
        unsafe { Library::new(name) }.ok()
    })
}

/// A table of a library's functions, with a function that loads it once
macro_rules! functions {
    ($load:ident, $table:ident, [$($file:literal),+], { $($name:ident = $symbol:literal: fn($($argument:ty),*) $(-> $result:ty)?,)+ }) => {
        struct $table {
            $($name: unsafe extern "C" fn($($argument),*) $(-> $result)?,)+
        }

        fn $load() -> Option<&'static $table> {
            static LOADED: OnceLock<Option<$table>> = OnceLock::new();
            LOADED.get_or_init(|| {
                let library = library(&[$($file),+])?;
                // SAFETY: the types are those of the library's header.
                let table = unsafe {
                    $table { $($name: *library.get($symbol).ok()?,)+ }
                };
                // Stays loaded: the functions are used until the program ends
                std::mem::forget(library);
                Some(table)
            }).as_ref()
        }
    };
}

// --- SBC

/// struct sbc_struct of sbc/sbc.h
#[repr(C)]
struct SbcState {
    flags: c_ulong,
    frequency: u8,
    blocks: u8,
    subbands: u8,
    mode: u8,
    allocation: u8,
    bitpool: u8,
    endian: u8,
    private: *mut c_void,
    private_base: *mut c_void,
}

functions!(sbc_library, SbcFunctions, ["libsbc.so.1", "libsbc.so"], {
    init = b"sbc_init\0": fn(*mut SbcState, c_ulong) -> c_int,
    decode = b"sbc_decode\0": fn(*mut SbcState, *const u8, usize, *mut u8, usize, *mut usize) -> isize,
    finish = b"sbc_finish\0": fn(*mut SbcState),
});

pub struct SbcDecoder {
    library: &'static SbcFunctions,
    state: Box<SbcState>,
    out: Vec<u8>,
}

// SAFETY: the library keeps nothing outside the state, which only this holds.
unsafe impl Send for SbcDecoder {}

impl SbcDecoder {
    fn new(library: &'static SbcFunctions) -> Result<SbcDecoder, String> {
        let mut state = Box::new(SbcState {
            flags: 0,
            frequency: 0,
            blocks: 0,
            subbands: 0,
            mode: 0,
            allocation: 0,
            bitpool: 0,
            endian: 0,
            private: null_mut(),
            private_base: null_mut(),
        });
        // SAFETY: the state is there during the call, which fills it in.
        let result = unsafe { (library.init)(&raw mut *state, 0) };
        // The longest frame has 128 samples of 2 bytes for 2 channels
        if result < 0 { Err("sbc_init failed".into()) } else { Ok(SbcDecoder { library, state, out: vec![0; 4096] }) }
    }

    /// The audio of one frame, 16 bits; None: an error
    pub fn decode(&mut self, frame: &[u8]) -> Option<&[u8]> {
        let mut written = 0;
        // SAFETY: the state was set up by sbc_init, and both buffers are
        // there with the lengths given.
        let used = unsafe {
            (self.library.decode)(
                &raw mut *self.state,
                frame.as_ptr(),
                frame.len(),
                self.out.as_mut_ptr(),
                self.out.len(),
                &raw mut written,
            )
        };
        if used <= 0 { None } else { self.out.get(..written) }
    }
}

impl Drop for SbcDecoder {
    fn drop(&mut self) {
        // SAFETY: set up by sbc_init, and not used again.
        unsafe { (self.library.finish)(&raw mut *self.state) }
    }
}

// --- aptX

functions!(aptx_library, AptxFunctions, ["libfreeaptx.so.0", "libopenaptx.so.0", "libfreeaptx.so"], {
    init = b"aptx_init\0": fn(c_int) -> *mut c_void,
    decode_sync = b"aptx_decode_sync\0": fn(*mut c_void, *const u8, usize, *mut u8, usize, *mut usize, *mut c_int, *mut usize) -> usize,
    finish = b"aptx_finish\0": fn(*mut c_void),
});

pub struct AptxDecoder {
    library: &'static AptxFunctions,
    context: NonNull<c_void>,
    out: Vec<u8>,
}

// SAFETY: the library keeps nothing outside the context, which only this holds.
unsafe impl Send for AptxDecoder {}

/// What a packet of aptX gave
pub struct AptxAudio<'a> {
    /// 24 bits, two channels
    pub pcm: &'a [u8],
    pub synced: bool,
    /// Bytes left out to find the start of a frame
    pub dropped: usize,
}

impl AptxDecoder {
    fn new(library: &'static AptxFunctions, hd: bool) -> Result<AptxDecoder, String> {
        // SAFETY: takes no pointer.
        let context = NonNull::new(unsafe { (library.init)(hd.into()) });
        Ok(AptxDecoder { library, context: context.ok_or("aptx_init failed")?, out: Vec::new() })
    }

    pub fn decode(&mut self, data: &[u8]) -> AptxAudio<'_> {
        // Four bytes give four samples of 3 bytes for 2 channels. What was
        // left of the packet before may come with them
        let room = (data.len() / 4 + 2) * 24;
        self.out.resize(self.out.len().max(room), 0);
        let (mut written, mut synced, mut dropped) = (0, 0, 0);
        // SAFETY: the context is one of aptx_init, and both buffers are there
        // with the lengths given.
        unsafe {
            (self.library.decode_sync)(
                self.context.as_ptr(),
                data.as_ptr(),
                data.len(),
                self.out.as_mut_ptr(),
                self.out.len(),
                &raw mut written,
                &raw mut synced,
                &raw mut dropped,
            );
        }
        AptxAudio { pcm: self.out.get(..written).unwrap_or_default(), synced: synced != 0, dropped }
    }
}

impl Drop for AptxDecoder {
    fn drop(&mut self) {
        // SAFETY: a context of aptx_init, not used again.
        unsafe { (self.library.finish)(self.context.as_ptr()) }
    }
}

// --- AAC

/// The first fields of CStreamInfo of fdk-aac/aacdecoder_lib.h
#[repr(C)]
struct AacStream {
    rate: c_int,
    frame_size: c_int,
    channels: c_int,
}

functions!(aac_library, AacFunctions, ["libfdk-aac.so.2", "libfdk-aac.so.1", "libfdk-aac.so"], {
    open = b"aacDecoder_Open\0": fn(c_int, c_uint) -> *mut c_void,
    fill = b"aacDecoder_Fill\0": fn(*mut c_void, *mut *const u8, *const c_uint, *mut c_uint) -> c_int,
    decode_frame = b"aacDecoder_DecodeFrame\0": fn(*mut c_void, *mut i16, c_int, c_uint) -> c_int,
    stream_info = b"aacDecoder_GetStreamInfo\0": fn(*mut c_void) -> *const AacStream,
    close = b"aacDecoder_Close\0": fn(*mut c_void),
});

pub struct AacDecoder {
    library: &'static AacFunctions,
    handle: NonNull<c_void>,
    pcm: Vec<i16>,
}

// SAFETY: the library keeps nothing outside the handle's memory but constant
// tables, and only this holds the handle.
unsafe impl Send for AacDecoder {}

pub struct AacFrame {
    /// 16 bits
    pub pcm: Vec<u8>,
    pub rate: u32,
    pub channels: u16,
    /// Samples of each channel
    pub samples: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AacError {
    Fill,
    Decode(c_int),
}

impl AacDecoder {
    fn new(library: &'static AacFunctions) -> Result<AacDecoder, String> {
        /// TT_MP4_LATM_MCP1: LATM with its configuration in the stream
        const LATM: c_int = 6;
        // SAFETY: takes no pointer.
        let handle = NonNull::new(unsafe { (library.open)(LATM, 1) });
        Ok(AacDecoder { library, handle: handle.ok_or("aacDecoder_Open failed")?, pcm: vec![0; 8 * 2048] })
    }

    /// The frames of a packet, and the error that ended them
    pub fn decode(&mut self, data: &[u8]) -> (Vec<AacFrame>, Option<AacError>) {
        const NOT_ENOUGH_BITS: c_int = 0x1002;
        let handle = self.handle.as_ptr();
        let (mut start, length) = (data.as_ptr(), data.len() as c_uint);
        let mut left = length;
        // SAFETY: the handle is open; one buffer with its length, and how much
        // of it is new. The library copies the data and writes to `left` only.
        let filled = unsafe { (self.library.fill)(handle, &raw mut start, &raw const length, &raw mut left) };
        let mut frames = Vec::new();
        if filled != 0 {
            return (frames, Some(AacError::Fill));
        }
        loop {
            // SAFETY: the buffer is there with the length given, in samples.
            let result =
                unsafe { (self.library.decode_frame)(handle, self.pcm.as_mut_ptr(), self.pcm.len() as c_int, 0) };
            match result {
                0 => {}
                NOT_ENOUGH_BITS => return (frames, None),
                error => return (frames, Some(AacError::Decode(error))),
            }
            // SAFETY: never null for an open handle, and valid until its next
            // call.
            let AacStream { rate, frame_size, channels } = unsafe { (self.library.stream_info)(handle).read() };
            let samples = self.pcm.get(..(frame_size * channels) as usize).unwrap_or_default();
            frames.push(AacFrame {
                pcm: samples.iter().flat_map(|s| s.to_le_bytes()).collect(),
                rate: rate as u32,
                channels: channels as u16,
                samples: frame_size as u64,
            });
        }
    }
}

impl Drop for AacDecoder {
    fn drop(&mut self) {
        // SAFETY: an open handle, not used again.
        unsafe { (self.library.close)(self.handle.as_ptr()) }
    }
}

// --- Opus

functions!(opus_library, OpusFunctions, ["libopus.so.0", "libopus.so"], {
    create = b"opus_decoder_create\0": fn(i32, c_int, *mut c_int) -> *mut c_void,
    decode = b"opus_decode\0": fn(*mut c_void, *const u8, i32, *mut i16, c_int, c_int) -> c_int,
    destroy = b"opus_decoder_destroy\0": fn(*mut c_void),
});

pub struct OpusDecoder {
    library: &'static OpusFunctions,
    decoder: NonNull<c_void>,
    pub channels: u16,
    pcm: Vec<i16>,
}

// SAFETY: the library keeps nothing outside the decoder, which only this holds.
unsafe impl Send for OpusDecoder {}

impl OpusDecoder {
    /// Samples of each channel in the longest packet: 120 ms
    const LONGEST: usize = 5760;

    fn new(library: &'static OpusFunctions, channels: u32) -> Result<OpusDecoder, String> {
        let mut error = 0;
        // SAFETY: the error is written during the call only.
        let decoder = unsafe { (library.create)(OPUS_RATE as i32, channels as c_int, &raw mut error) };
        let decoder = NonNull::new(decoder).ok_or_else(|| format!("opus_decoder_create failed ({error})"))?;
        Ok(OpusDecoder { library, decoder, channels: channels as u16, pcm: vec![0; Self::LONGEST * channels as usize] })
    }

    /// The audio of a packet, 16 bits, and its samples for each channel; or
    /// the library's error
    pub fn decode(&mut self, packet: &[u8]) -> Result<(Vec<u8>, u64), c_int> {
        // SAFETY: the packet is there with its length, and the output has
        // room for LONGEST samples of every channel.
        let samples = unsafe {
            (self.library.decode)(
                self.decoder.as_ptr(),
                packet.as_ptr(),
                packet.len() as i32,
                self.pcm.as_mut_ptr(),
                Self::LONGEST as c_int,
                0,
            )
        };
        let count = usize::try_from(samples).map_err(|_| samples)?;
        let pcm = &self.pcm[..count * usize::from(self.channels)];
        Ok((pcm.iter().flat_map(|s| s.to_le_bytes()).collect(), count as u64))
    }
}

impl Drop for OpusDecoder {
    fn drop(&mut self) {
        // SAFETY: a decoder of opus_decoder_create, not used again.
        unsafe { (self.library.destroy)(self.decoder.as_ptr()) }
    }
}
