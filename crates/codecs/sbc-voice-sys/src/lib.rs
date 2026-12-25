//! The codecs BTstack ships, used as plain codecs: the Bluedroid SBC
//! decoder for A2DP frames ([`sbc_decoder`]), the HFP voice codecs
//! ([`voice`]: mSBC encoder and decoder, CVSD packet loss concealment) and,
//! behind feature `sbc-reference`, the Bluedroid SBC encoder as the
//! reference of the Rust SBC encoder's bit-exactness test
//! ([`sbc_reference`]).
//!
//! The C code is BTstack's (extern/btstack) and keeps BTstack's licences.
//! It is built here, and only here: crate btstack-sys does not compile
//! these files. None of it touches BTstack's run loop or HCI, so the
//! codecs work on any thread and without a running stack, and the crates
//! that use them (voice-link, a2dp-sink, codec's tests) do not depend on
//! the stack.
//!
//! Never add anything here that needs a running Bluetooth stack: no HCI, no
//! run loop, no BTstack state. This crate is only codecs.

pub mod sbc_decoder;
pub mod voice;

unsafe extern "C" {
    fn bluecaster_codec_btstack_linked() -> core::ffi::c_int;
}

/// Whether the program links BTstack (crate btstack-sys), whose logging
/// and failed-check handling the codecs then use; without it they use
/// quiet defaults (csrc/voice_codecs.c, "Without BTstack"). For tests.
#[doc(hidden)]
pub fn btstack_linked() -> bool {
    // SAFETY: no arguments, compares two function addresses
    unsafe { bluecaster_codec_btstack_linked() != 0 }
}

#[cfg(feature = "sbc-reference")]
pub mod sbc_reference {
    //! The Bluedroid SBC encoder (C), for comparing the Rust port against it

    unsafe extern "C" {
        fn bluecaster_sbc_ref_new(
            sample_rate: u16,
            channel_mode: core::ffi::c_int,
            blocks: core::ffi::c_int,
            subbands: core::ffi::c_int,
            allocation: core::ffi::c_int,
            bitpool: core::ffi::c_int,
        ) -> *mut core::ffi::c_void;
        fn bluecaster_sbc_ref_encode(
            state: *mut core::ffi::c_void,
            pcm: *const i16,
            out: *mut u8,
            out_cap: core::ffi::c_int,
        ) -> core::ffi::c_int;
        fn bluecaster_sbc_ref_free(state: *mut core::ffi::c_void);
    }

    pub struct Encoder {
        state: *mut core::ffi::c_void,
        /// Samples the encoder reads for one frame, all channels
        pcm_samples: usize,
    }

    impl Encoder {
        /// channel_mode / allocation: Bluedroid's values (SBC_MONO 0 ..
        /// SBC_JOINT_STEREO 3; SBC_LOUDNESS 0, SBC_SNR 1)
        pub fn new(
            sample_rate: u16,
            channel_mode: i32,
            blocks: i32,
            subbands: i32,
            allocation: i32,
            bitpool: i32,
        ) -> Encoder {
            assert!(matches!(blocks, 4 | 8 | 12 | 16) && matches!(subbands, 4 | 8) && (0..=3).contains(&channel_mode));
            // SAFETY: plain values; returns an owned, heap-allocated state.
            let p = unsafe { bluecaster_sbc_ref_new(sample_rate, channel_mode, blocks, subbands, allocation, bitpool) };
            assert!(!p.is_null());
            let channels = if channel_mode == 0 { 1 } else { 2 };
            Encoder { state: p, pcm_samples: (blocks * subbands) as usize * channels }
        }

        /// One frame from `pcm` (blocks * subbands samples per channel,
        /// interleaved; panics on another length)
        pub fn encode(&mut self, pcm: &[i16]) -> Vec<u8> {
            assert_eq!(pcm.len(), self.pcm_samples);
            let mut out = vec![0u8; 1024];
            // SAFETY: self.state is live; the encoder reads blocks *
            // subbands * channels samples, the length checked above; out
            // has out.len() bytes.
            let n = unsafe { bluecaster_sbc_ref_encode(self.state, pcm.as_ptr(), out.as_mut_ptr(), out.len() as i32) };
            assert!(n >= 0);
            out.truncate(n as usize);
            out
        }
    }

    impl Drop for Encoder {
        fn drop(&mut self) {
            // SAFETY: allocated by bluecaster_sbc_ref_new, freed once.
            unsafe { bluecaster_sbc_ref_free(self.state) };
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn without_btstack_the_codecs_use_their_defaults() {
        assert!(!super::btstack_linked());
    }
}
