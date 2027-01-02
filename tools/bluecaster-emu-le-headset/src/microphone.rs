//! The microphone: a tone of 1 kHz at half of full scale, as LC3 frames of
//! 10 ms.

use bluecaster_emu_host::Host;

use crate::ascs::Frames;

/// SDUs in the controller at a time. Each is replaced once it was sent, so
/// the controller keeps the pace
const QUEUE: u16 = 2;

/// Sampling frequencies as LC3's configuration has them
pub const HZ_16000: u8 = 3;
pub const HZ_32000: u8 = 6;

// Frames as the encoder of liblc3 makes them once the tone goes on: each one
// is like the one before it, for 10 ms are 10 whole periods. The ignored test
// mic_frames of crates/codecs/codec-lc3 prints them
const TONE_16_KHZ: [u8; 40] = [
    0x39, 0x5f, 0x18, 0xe5, 0xd0, 0x44, 0x9e, 0xa3, 0x9f, 0x27, 0x48, 0xf6, 0xc7, 0x23, 0x43, 0x6a, 0x4c, 0xbb, 0xfc,
    0x45, 0x02, 0x40, 0xf2, 0x16, 0x6e, 0xf5, 0xaf, 0xe2, 0x1a, 0x10, 0x03, 0xf8, 0x6a, 0x1d, 0x62, 0x15, 0x49, 0xf5,
    0x64, 0x29,
];
const TONE_32_KHZ: [u8; 80] = [
    0x38, 0x67, 0xb6, 0x03, 0x24, 0x63, 0xf1, 0xd1, 0xd8, 0x99, 0x61, 0x11, 0x32, 0xe9, 0xe9, 0x98, 0x25, 0x4b, 0xad,
    0xc0, 0x54, 0xc0, 0x3e, 0xd8, 0xeb, 0xc6, 0x18, 0x9f, 0x0c, 0x2e, 0x36, 0x00, 0x8e, 0xa8, 0xad, 0xe3, 0x2f, 0x8e,
    0xae, 0x72, 0xff, 0x00, 0x10, 0xc5, 0x81, 0x04, 0x91, 0x54, 0x55, 0xa6, 0x13, 0xa3, 0x23, 0xdc, 0x34, 0xfc, 0xf4,
    0x02, 0x35, 0x2c, 0xb1, 0x84, 0xce, 0x3a, 0xf1, 0x21, 0xa4, 0xd4, 0x64, 0xa7, 0x8f, 0x83, 0x51, 0x02, 0xaa, 0xe6,
    0x4b, 0xed, 0x11, 0xbb,
];

/// Audio on its way to the client
pub struct Microphone {
    stream: u16,
    frame: &'static [u8],
    sent: u16,
}

impl Microphone {
    /// None: there is no tone for this configuration
    pub fn start(host: &mut Host, stream: u16, frames: Frames) -> Option<Microphone> {
        let frame: &[u8] = match (frames.frequency, usize::from(frames.length)) {
            (HZ_16000, 40) => &TONE_16_KHZ,
            (HZ_32000, 80) => &TONE_32_KHZ,
            _ => return None,
        };
        let mut microphone = Microphone { stream, frame, sent: 0 };
        microphone.send(host, QUEUE);
        Some(microphone)
    }

    pub fn stream(&self) -> u16 {
        self.stream
    }

    /// How many SDUs it has sent
    pub fn sent(&self) -> u16 {
        self.sent
    }

    /// The controller has room for this many SDUs
    pub fn send(&mut self, host: &mut Host, count: u16) {
        for _ in 0..count {
            host.send_iso(self.stream, self.sent, self.frame);
            self.sent = self.sent.wrapping_add(1);
        }
    }
}
