//! The speakers of interleaved audio channels by their channel mask
//! (WAVEFORMATEXTENSIBLE `dwChannelMask`), and the stereo downmix by them.
//!
//! Shared by the encode threads (crate pipeline) and the PC audio link
//! (crate lan-audio), so that both read a source's channels the same way.
//! The stages of the processing chain (crate chain-api) say which channels
//! they take and give as a [`ChannelLayout`].
//! No dependencies and no allocation.

#![forbid(unsafe_code)]

/// WAVEFORMATEXTENSIBLE dwChannelMask speaker bits
pub mod speaker {
    pub const FRONT_LEFT: u32 = 0x1;
    pub const FRONT_RIGHT: u32 = 0x2;
    pub const FRONT_CENTER: u32 = 0x4;
    pub const LOW_FREQUENCY: u32 = 0x8;
    pub const BACK_LEFT: u32 = 0x10;
    pub const BACK_RIGHT: u32 = 0x20;
    pub const FRONT_LEFT_OF_CENTER: u32 = 0x40;
    pub const FRONT_RIGHT_OF_CENTER: u32 = 0x80;
    pub const BACK_CENTER: u32 = 0x100;
    pub const SIDE_LEFT: u32 = 0x200;
    pub const SIDE_RIGHT: u32 = 0x400;
}

/// -3 dB (v1: 0.707107f)
pub const MINUS_3DB: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// Input channels read (more are ignored)
pub const MAX_INPUT: usize = 8;

/// Lanes an encode thread fills per input frame for LE Audio and the matrix
/// mixer: front left and right (the stereo downmix, or the front speakers),
/// rear left and right (or a 2.1 subwoofer's left and right), the centre and
/// the subwoofer (mono)
pub const LANES: usize = 6;
/// The centre's lane (3.1, 5.1)
pub const CENTER_LANE: usize = 4;
/// A mono subwoofer's lane (2.1 mono, 3.1, 5.1)
pub const SUB_LANE: usize = 5;

/// The usual mask of a channel count (WASAPI's channel order FL FR FC LFE
/// BL BR SL SR), for a source that states none or one that does not match
/// its channels
pub fn default_mask(channels: usize) -> u32 {
    match channels {
        1 => 0x4,
        2 => 0x3,
        3 => 0x7,
        4 => 0x33,
        5 => 0x37,
        6 => 0x3F,
        7 => 0x13F,
        _ => 0x63F,
    }
}

/// The speaker of each interleaved input channel: the mask's bits in
/// ascending order (WAVEFORMATEXTENSIBLE), 0 for a channel it does not name.
/// A mask with fewer bits than channels (0 too) is the usual one of the
/// count.
pub fn speakers(channels: usize, mask: u32) -> [u32; MAX_INPUT] {
    let mask = if mask.count_ones() as usize >= channels.min(MAX_INPUT) { mask } else { default_mask(channels) };
    let mut out = [0; MAX_INPUT];
    let bits = (0..32).map(|b| 1u32 << b).filter(|b| mask & b != 0);
    for (o, bit) in out.iter_mut().take(channels).zip(bits) {
        *o = bit;
    }
    out
}

/// The channels of interleaved audio, in order: the speaker of each
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelLayout {
    speakers: [u32; MAX_INPUT],
    channels: usize,
}

impl ChannelLayout {
    /// One channel for every speaker, as WASAPI names it
    pub const MONO: ChannelLayout = ChannelLayout::of(&[speaker::FRONT_CENTER]);
    pub const STEREO: ChannelLayout = ChannelLayout::of(&[speaker::FRONT_LEFT, speaker::FRONT_RIGHT]);

    /// Channels in an order of their own: the speaker bit of each, 0 for
    /// one that plays on none (more than [`MAX_INPUT`] are ignored)
    pub const fn of(speakers: &[u32]) -> ChannelLayout {
        let mut l = ChannelLayout { speakers: [0; MAX_INPUT], channels: 0 };
        while l.channels < speakers.len() && l.channels < MAX_INPUT {
            l.speakers[l.channels] = speakers[l.channels];
            l.channels += 1;
        }
        l
    }

    /// A source's `channels` with the speakers of `mask`, read as
    /// [`speakers`] does
    pub fn from_mask(channels: usize, mask: u32) -> ChannelLayout {
        ChannelLayout { speakers: speakers(channels, mask), channels: channels.min(MAX_INPUT) }
    }

    /// Samples of a frame
    pub const fn channels(&self) -> usize {
        self.channels
    }

    /// The speaker bit of each channel (0: none)
    pub fn speakers(&self) -> &[u32] {
        &self.speakers[..self.channels]
    }
}

/// Gains of each interleaved input channel into the left and right of a
/// stereo downmix, for a source of `channels` with the speakers of `mask`.
///
/// The coefficients are the stereo downmix of the LE Audio encode thread
/// (ITU-R BS.775, as v1): front left / right as they are (also left and
/// right of centre), the centre into both at -3 dB, the LFE into both at
/// -6 dB (0.5), back and side left into the left at -3 dB each (right
/// likewise), the back centre into both at -6 dB (-3 dB into each back
/// side, folded at -3 dB). Here each channel is placed by its speaker, not
/// by its position. One channel plays on both sides; two are left as they
/// are, whatever their mask says. Speakers without a place (the top ones)
/// are left out.
pub fn stereo_gains(channels: usize, mask: u32) -> [[f32; MAX_INPUT]; 2] {
    use speaker::*;
    let mut g = [[0.0f32; MAX_INPUT]; 2];
    match channels {
        0 => return g,
        1 => {
            (g[0][0], g[1][0]) = (1.0, 1.0);
            return g;
        }
        2 => {
            (g[0][0], g[1][1]) = (1.0, 1.0);
            return g;
        }
        _ => {}
    }
    let sp = speakers(channels, mask);
    for (i, &bit) in sp.iter().enumerate().take(channels) {
        let (l, r) = match bit {
            FRONT_LEFT | FRONT_LEFT_OF_CENTER => (1.0, 0.0),
            FRONT_RIGHT | FRONT_RIGHT_OF_CENTER => (0.0, 1.0),
            FRONT_CENTER => (MINUS_3DB, MINUS_3DB),
            LOW_FREQUENCY => (0.5, 0.5),
            BACK_LEFT | SIDE_LEFT => (MINUS_3DB, 0.0),
            BACK_RIGHT | SIDE_RIGHT => (0.0, MINUS_3DB),
            BACK_CENTER => (MINUS_3DB * MINUS_3DB, MINUS_3DB * MINUS_3DB),
            _ => (0.0, 0.0),
        };
        (g[0][i], g[1][i]) = (l, r);
    }
    g
}

/// One frame's channels (at most [`MAX_INPUT`] used) through
/// [`stereo_gains`]
pub fn apply(gains: &[[f32; MAX_INPUT]; 2], ch: &[f32]) -> (f32, f32) {
    let n = ch.len().min(MAX_INPUT);
    let mut out = (0.0f32, 0.0f32);
    for (i, &v) in ch[..n].iter().enumerate() {
        out.0 += gains[0][i] * v;
        out.1 += gains[1][i] * v;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speakers_follow_the_mask_or_the_usual_order() {
        assert_eq!(speakers(6, 0x60F)[..6], [0x1, 0x2, 0x4, 0x8, 0x200, 0x400]);
        // Too few bits: the usual mask of six
        assert_eq!(speakers(6, 0x3)[..6], [0x1, 0x2, 0x4, 0x8, 0x10, 0x20]);
        assert_eq!(speakers(2, 0)[..2], [0x1, 0x2]);
        assert_eq!(speakers(8, 0)[6..], [0x200, 0x400]);
    }

    #[test]
    fn a_layout_is_the_speakers_in_order() {
        assert_eq!(ChannelLayout::from_mask(2, 0), ChannelLayout::STEREO);
        assert_eq!(ChannelLayout::from_mask(1, 0), ChannelLayout::MONO);
        assert_eq!(ChannelLayout::from_mask(6, 0x60F).speakers(), [0x1, 0x2, 0x4, 0x8, 0x200, 0x400]);
        // Not in the mask's order, one channel without a speaker
        let own = ChannelLayout::of(&[0x10, 0, 0x1]);
        assert_eq!((own.channels(), own.speakers()), (3, &[0x10, 0, 0x1][..]));
        assert_eq!(ChannelLayout::of(&[1; 9]).channels(), MAX_INPUT);
        assert_eq!(ChannelLayout::from_mask(10, 0).channels(), MAX_INPUT);
    }

    #[test]
    fn mono_and_stereo() {
        let g = stereo_gains(1, 0);
        assert_eq!(apply(&g, &[0.25]), (0.25, 0.25));
        // A stereo mask that names other speakers changes nothing
        for mask in [0, 0x3, 0x30, 0x600] {
            let g = stereo_gains(2, mask);
            assert_eq!(apply(&g, &[0.5, -0.25]), (0.5, -0.25));
        }
        assert_eq!(stereo_gains(0, 0), [[0.0; MAX_INPUT]; 2]);
    }

    #[test]
    fn surround_is_folded_by_speaker() {
        // 5.1 with side speakers (0x60F) and with back ones (0x3F): the same
        let side = stereo_gains(6, 0x60F);
        let back = stereo_gains(6, 0x3F);
        assert_eq!(side, back);
        let (l, r) = apply(&side, &[0.1, 0.2, 0.3, 0.4, 0.05, 0.06]);
        assert!((l - (0.1 + MINUS_3DB * 0.3 + 0.5 * 0.4 + MINUS_3DB * 0.05)).abs() < 1e-6);
        assert!((r - (0.2 + MINUS_3DB * 0.3 + 0.5 * 0.4 + MINUS_3DB * 0.06)).abs() < 1e-6);
        // Quad (FL FR BL BR): no centre, the backs into their sides
        let (l, r) = apply(&stereo_gains(4, 0x33), &[0.0, 0.0, 1.0, 0.5]);
        assert!((l - MINUS_3DB).abs() < 1e-6 && (r - 0.5 * MINUS_3DB).abs() < 1e-6);
        // 6.1: the back centre into both at -6 dB
        let (l, r) = apply(&stereo_gains(7, 0x13F), &[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
        assert!((l - 0.5).abs() < 1e-6 && (r - 0.5).abs() < 1e-6);
        // A speaker without a place (top front left, 0x1000) is left out
        let g = stereo_gains(3, 0x1003);
        assert_eq!((g[0][2], g[1][2]), (0.0, 0.0));
    }
}
