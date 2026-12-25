//! The Bluedroid SBC decoder for plain A2DP SBC frames (csrc/voice_codecs.c),
//! for the A2DP sink tool: SBC, SBC XQ and FastStream. A plain codec like
//! the voice ones ([`crate::voice`]): no run loop or HCI, any thread.

use std::ffi::{c_int, c_void};
use std::ptr::NonNull;

/// Most PCM samples one SBC frame gives (2 channels, 16 blocks, 8 subbands)
pub const SBC_MAX_FRAME_SAMPLES: usize = 2 * 16 * 8;

unsafe extern "C" {
    fn bluecaster_sbc_decoder_new() -> *mut c_void;
    fn bluecaster_sbc_decode_frame(
        decoder: *mut c_void,
        data: *const u8,
        len: u32,
        pcm: *mut i16,
        pcm_cap: u32,
        samples: *mut u32,
        rate: *mut u32,
        status: *mut c_int,
    ) -> c_int;
    fn bluecaster_sbc_decoder_free(decoder: *mut c_void);
}

/// One decoded SBC frame
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SbcFrame {
    /// Bytes of the input the frame took
    pub bytes: usize,
    /// Samples per channel written to the output
    pub samples: usize,
    pub rate: u32,
}

/// The Bluedroid SBC decoder
pub struct SbcDecoder(NonNull<c_void>);

// SAFETY: the decoder state is a heap block owned by this value; the
// Bluedroid decoder keeps no global state
unsafe impl Send for SbcDecoder {}

impl SbcDecoder {
    pub fn new() -> SbcDecoder {
        // SAFETY: returns an owned heap state or NULL
        let p = unsafe { bluecaster_sbc_decoder_new() };
        SbcDecoder(NonNull::new(p).expect("SBC decoder allocation failed"))
    }

    /// Decodes the frame at the start of `data` into `pcm`: interleaved
    /// stereo, a mono frame on both sides. Err: the decoder's status
    /// (OI_STATUS)
    pub fn decode(&mut self, data: &[u8], pcm: &mut [i16; SBC_MAX_FRAME_SAMPLES]) -> Result<SbcFrame, i32> {
        let (mut samples, mut rate, mut status) = (0u32, 0u32, 0 as c_int);
        // SAFETY: self.0 is a live decoder; `data` has len bytes and `pcm`
        // room for pcm.len() samples, which the decoder does not exceed (it
        // checks the room it is given); the out pointers are valid
        let n = unsafe {
            bluecaster_sbc_decode_frame(
                self.0.as_ptr(),
                data.as_ptr(),
                data.len() as u32,
                pcm.as_mut_ptr(),
                pcm.len() as u32,
                &mut samples,
                &mut rate,
                &mut status,
            )
        };
        if n <= 0 {
            return Err(status);
        }
        Ok(SbcFrame { bytes: n as usize, samples: samples as usize, rate })
    }
}

impl Default for SbcDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for SbcDecoder {
    fn drop(&mut self) {
        // SAFETY: allocated by bluecaster_sbc_decoder_new, freed once
        unsafe { bluecaster_sbc_decoder_free(self.0.as_ptr()) };
    }
}

impl std::fmt::Debug for SbcDecoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SbcDecoder")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CRC-8 of an SBC frame's protected bits (A2DP 12.6.1): the header's
    /// bytes 1 and 2, then `bits` bits from byte 4 on
    fn crc(frame: &[u8], bits: usize) -> u8 {
        let bit = |i: usize| frame[i / 8] >> (7 - i % 8) & 1;
        let mut crc = 0x0Fu8;
        for i in (8..24).chain(32..32 + bits) {
            let top = crc >> 7 ^ bit(i);
            crc = crc << 1 ^ if top != 0 { 0x1D } else { 0 };
        }
        crc
    }

    /// Mode bits of the header's second byte
    const MONO: u8 = 0;
    const DUAL: u8 = 1;
    const STEREO: u8 = 2;
    const JOINT: u8 = 3;

    /// A 48 kHz frame of 16 blocks with a right CRC and length, `fill` in
    /// its scale factors and samples
    fn frame(mode: u8, subbands: usize, bitpool: u8, fill: impl Fn(usize) -> u8) -> Vec<u8> {
        let channels = if mode == MONO { 1 } else { 2 };
        let join = if mode == JOINT { subbands } else { 0 };
        let side = join + 4 * subbands * channels;
        let samples = 16 * usize::from(bitpool) * if mode == DUAL { 2 } else { 1 };
        let mut f: Vec<u8> = (0..4 + (side + samples).div_ceil(8)).map(fill).collect();
        f[0] = 0x9C;
        f[1] = 0xF0 | mode << 2 | u8::from(subbands == 8);
        f[2] = bitpool;
        f[3] = crc(&f, side);
        f
    }

    const PCM: [i16; SBC_MAX_FRAME_SAMPLES] = [0; SBC_MAX_FRAME_SAMPLES];

    /// A bitpool above what the mode can use up (16 bits a subband) sent
    /// the bit allocation past its table, over the rest of the decoder
    #[test]
    fn a_bitpool_above_the_modes_maximum_is_refused() {
        for (mode, subbands, max) in
            [(MONO, 4, 64), (MONO, 8, 128), (DUAL, 4, 64), (DUAL, 8, 128), (STEREO, 4, 128), (JOINT, 4, 128)]
        {
            for bitpool in [max, max + 1, 255] {
                let mut dec = SbcDecoder::new();
                let f = frame(mode, subbands, bitpool, |i| (i * 37) as u8);
                let got = dec.decode(&f, &mut PCM.clone());
                assert_eq!(got.is_ok(), bitpool == max, "mode {mode}, {subbands} subbands, bitpool {bitpool}: {got:?}");
            }
        }
        // Stereo with 8 subbands takes every bitpool
        let f = frame(JOINT, 8, 255, |i| (i * 37) as u8);
        assert_eq!(SbcDecoder::new().decode(&f, &mut PCM.clone()).unwrap().bytes, f.len());
    }

    /// The decoder's bit reader loads bytes ahead of the bits it needs. A
    /// frame at the end of the input decodes from those bytes alone, and to
    /// the same samples whatever follows it
    #[test]
    fn a_frame_at_the_end_of_the_input_decodes_alone() {
        for (mode, subbands) in [(MONO, 4), (MONO, 8), (DUAL, 8), (STEREO, 8), (JOINT, 4), (JOINT, 8)] {
            for bitpool in [2, 19, 35, 53, 64] {
                let f = frame(mode, subbands, bitpool, |i| (i * 29 + 7) as u8).into_boxed_slice();
                let mut alone = PCM;
                let got = SbcDecoder::new().decode(&f, &mut alone).unwrap();
                assert_eq!(got.bytes, f.len());
                let mut more = f.to_vec();
                more.resize(f.len() + 2000, 0xFF);
                let mut followed = PCM;
                assert_eq!(SbcDecoder::new().decode(&more, &mut followed), Ok(got));
                assert_eq!(alone, followed);
            }
        }
    }
}
