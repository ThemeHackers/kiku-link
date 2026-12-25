//! The captured vendor-codec frames a stream sends in place of the encoder's
//! (developer replay). le-audio's `replay` reads the capture files and says
//! what the replay is for.

use std::sync::{Arc, Mutex};

/// Frames per channel, aligned: frame k of every channel is the same SDU
/// interval
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorReplay {
    /// Per channel (the files in order: left, then right), every frame
    /// the same length
    pub channels: Vec<Vec<Vec<u8>>>,
}

impl VendorReplay {
    /// The channel's quietest frame, for the silence the stream sends before
    /// audio and on an underrun: zeros are no game codec frame (BNC500
    /// restarted on them). The game codec: blocks of 36 bytes (one channel) or
    /// 41 bytes (joint stereo), each with 4-bit scale factors from byte 2;
    /// the frame with the smallest sum over bytes 2-5.
    pub fn quietest(&self, channel: usize) -> &[u8] {
        let ch = &self.channels[channel.min(self.channels.len() - 1)];
        let loudness = |f: &Vec<u8>| -> u32 {
            let block = if f.len().is_multiple_of(41) && !f.len().is_multiple_of(36) { 41 } else { 36 };
            f.chunks(block)
                .map(|b| b.iter().skip(2).take(4).map(|&x| u32::from(x >> 4) + u32::from(x & 15)).sum::<u32>())
                .sum()
        };
        ch.iter().min_by_key(|f| loudness(f)).map_or(&[], |f| f.as_slice())
    }
}

static REPLAY: Mutex<Option<Arc<VendorReplay>>> = Mutex::new(None);

/// Sets the replay for the next vendor-codec streams (None: none)
pub fn set(replay: Option<VendorReplay>) {
    *REPLAY.lock().unwrap_or_else(|e| e.into_inner()) = replay.map(Arc::new);
}

/// The replay set with [`set`]
pub fn get() -> Option<Arc<VendorReplay>> {
    REPLAY.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// A stream's position in the replay
pub struct ReplayCursor {
    replay: Arc<VendorReplay>,
    pos: usize,
}

impl ReplayCursor {
    pub fn new(replay: Arc<VendorReplay>) -> ReplayCursor {
        ReplayCursor { replay, pos: 0 }
    }

    /// The current frame of a channel (a channel past the files: the last
    /// file's)
    pub fn frame(&self, channel: usize) -> &[u8] {
        let chans = &self.replay.channels;
        let ch = &chans[channel.min(chans.len() - 1)];
        &ch[self.pos % ch.len()]
    }

    pub fn advance(&mut self) {
        self.pos += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quietest_frame_has_the_smallest_scale_factors() {
        let frame = |sf: u8| {
            let mut f = vec![0xEEu8; 108];
            for b in f.chunks_mut(36) {
                b[2..6].fill(sf);
            }
            f
        };
        let rep = VendorReplay { channels: vec![vec![frame(0x77), frame(0x21), frame(0x99)]] };
        assert_eq!(rep.quietest(0), frame(0x21).as_slice());
        assert_eq!(rep.quietest(5), frame(0x21).as_slice());
    }
}
