//! The codecs: what the receiver offers for each, and what the configuration
//! the other side chose says.

use Codec::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Codec {
    Ldac,
    AptxHd,
    AptxLl,
    Aptx,
    Opus,
    Aac,
    /// SBC in dual channel mode, on SBC's endpoint
    SbcXq,
    Sbc,
    FastStream,
}

/// SBC XQ is offered from this highest bitpool on: BlueCaster uses it only
/// then, with bitpool 43 at 48 kHz
pub const SBC_XQ_LEAST_BITPOOL: u8 = 43;
/// LDAC encoders refuse a shorter L2CAP MTU
pub const LDAC_LEAST_MTU: u16 = 679;
/// The only sampling rate of Opus over A2DP
pub const OPUS_RATE: u32 = 48000;

const NON_A2DP: u8 = 0xFF;

fn vendor(company: u32, codec: u16, value: &[u8]) -> Vec<u8> {
    [&company.to_le_bytes()[..], &codec.to_le_bytes(), value].concat()
}

impl Codec {
    /// In the order they are offered
    pub const ALL: [Codec; 9] = [Ldac, AptxHd, AptxLl, Aptx, Opus, Aac, SbcXq, Sbc, FastStream];

    /// On the command line
    pub fn id(self) -> &'static str {
        match self {
            Ldac => "ldac",
            AptxHd => "aptxhd",
            AptxLl => "aptxll",
            Aptx => "aptx",
            Opus => "opus",
            Aac => "aac",
            SbcXq => "sbcxq",
            Sbc => "sbc",
            FastStream => "faststream",
        }
    }

    /// In the statistics. BlueCaster takes it for the codec's id once it is
    /// in lower case and without spaces
    pub fn name(self) -> &'static str {
        match self {
            Ldac => "LDAC",
            AptxHd => "aptX HD",
            AptxLl => "aptX LL",
            Aptx => "aptX",
            Opus => "Opus",
            Aac => "AAC",
            SbcXq => "SBC XQ",
            Sbc => "SBC",
            FastStream => "FastStream",
        }
    }

    /// By name or id, in any case
    pub fn named(text: &str) -> Option<Codec> {
        let is = |c: &Codec| text.eq_ignore_ascii_case(c.id()) || text.eq_ignore_ascii_case(c.name());
        Codec::ALL.into_iter().find(is)
    }

    /// The media codec capability of its endpoint: all that a good headset
    /// can do. Dual channel is SBC XQ, so SBC has it only with that.
    pub fn capability(self, sbc_max_bitpool: u8, sbc_xq: bool) -> Vec<u8> {
        /// 44.1 and 48 kHz, stereo
        const APTX: u8 = 0x32;
        let (kind, information) = match self {
            // Every rate, block length, subband count and allocation
            Sbc | SbcXq => (0, vec![if sbc_xq { 0xFF } else { 0xFB }, 0xFF, 2, sbc_max_bitpool]),
            // AAC LC, 44.1 and 48 kHz, one or two channels, VBR, 320 kbps
            Aac => (2, vec![0xC0, 0x01, 0x8C, 0x84, 0xE2, 0x00]),
            Aptx => (NON_A2DP, vendor(0x4F, 0x0001, &[APTX])),
            AptxHd => (NON_A2DP, vendor(0xD7, 0x0024, &[APTX, 0, 0, 0, 0])),
            AptxLl => (NON_A2DP, vendor(0x0A, 0x0002, &[APTX, 0])),
            // 44.1 to 96 kHz, mono, dual channel, stereo
            Ldac => (NON_A2DP, vendor(0x012D, 0x00AA, &[0x3C, 0x07])),
            // 48 kHz, frames of 10 and 20 ms, mono, stereo
            Opus => (NON_A2DP, vendor(0xE0, 0x0001, &[0x9B])),
            // Music only, 44.1 and 48 kHz
            FastStream => (NON_A2DP, vendor(0x0A, 0x0001, &[0x01, 0x03])),
        };
        const AUDIO: u8 = 0;
        [&[AUDIO, kind][..], &information].concat()
    }

    /// Whether libsbc decodes its frames
    pub fn has_sbc_frames(self) -> bool {
        matches!(self, Sbc | SbcXq | FastStream)
    }

    pub fn is_aptx(self) -> bool {
        matches!(self, Aptx | AptxHd | AptxLl)
    }
}

/// Those of `codecs` that can be offered, each once
pub fn offered(codecs: &[Codec], sbc_max_bitpool: u8) -> Vec<Codec> {
    let mut offered = Vec::new();
    for &codec in codecs {
        if !offered.contains(&codec) && (codec != SbcXq || sbc_max_bitpool >= SBC_XQ_LEAST_BITPOOL) {
            offered.push(codec);
        }
    }
    offered
}

/// Those that get an endpoint: SBC XQ shares SBC's
pub fn endpoints(codecs: &[Codec]) -> Vec<Codec> {
    let mut own: Vec<Codec> = codecs.iter().copied().filter(|c| *c != SbcXq).collect();
    if codecs.contains(&SbcXq) && !own.contains(&Sbc) {
        own.push(Sbc);
    }
    own
}

/// The place of the one bit that is set, counted from the lowest
fn only_bit(value: u16) -> Option<usize> {
    value.is_power_of_two().then(|| value.trailing_zeros() as usize)
}

/// A configuration the other side chose
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Configuration {
    /// SBC in dual channel mode is SBC XQ here
    pub codec: Codec,
    /// 0: not known
    pub sample_rate: u32,
    pub channels: u32,
    /// In words
    pub description: String,
    /// What the header of each LDAC frame must say
    pub ldac_rate: Option<u8>,
    pub ldac_mode: Option<u8>,
    pub opus_frame_ms: u32,
}

impl Configuration {
    /// `information`: the codec's own part of the media codec service
    pub fn new(codec: Codec, information: &[u8]) -> Configuration {
        let mut c = Configuration {
            codec,
            sample_rate: 0,
            channels: 0,
            description: String::new(),
            ldac_rate: None,
            ldac_mode: None,
            opus_frame_ms: 0,
        };
        match (codec, information) {
            (Sbc | SbcXq, [first, second, least, most, ..]) => c.sbc(*first, *second, *least, *most),
            (Aac, [object, rates, more, a, b, d, ..]) => c.aac(*object, [*rates, *more], [*a, *b, *d]),
            (Aptx | AptxHd | AptxLl, [_, _, _, _, _, _, value, ..]) => {
                c.sample_rate = match value & 0xF0 {
                    0x20 => 44100,
                    0x10 => 48000,
                    0x40 => 32000,
                    0x80 => 16000,
                    _ => 0,
                };
                c.channels = if matches!(value & 0x0F, 1 | 2) { u32::from(value & 0x0F) } else { 0 };
                c.description = format!("{} {} Hz, {} ch", codec.name(), c.sample_rate, c.channels);
            }
            (Ldac, [_, _, _, _, _, _, rate, mode, ..]) => c.ldac(*rate, *mode),
            (Opus, [_, _, _, _, _, _, value, ..]) => c.opus(*value),
            (FastStream, [_, _, _, _, _, _, directions, rate, ..]) => {
                c.sample_rate = match rate & 0x0F {
                    0x02 => 44100,
                    0x01 => 48000,
                    _ => 0,
                };
                c.channels = 2;
                let directions = match directions {
                    1 => "music".to_string(),
                    2 => "voice".to_string(),
                    3 => "music + voice".to_string(),
                    other => format!("0x{other:02X}"),
                };
                c.description = format!("FastStream {} Hz, {directions}", c.sample_rate);
            }
            _ => {
                let hex: String = information.iter().map(|b| format!("{b:02x}")).collect();
                c.description = format!("{} (unparsed configuration {hex})", codec.name());
            }
        }
        c
    }

    fn sbc(&mut self, first: u8, second: u8, least: u8, most: u8) {
        let of = |bits: u8, values: [u32; 4]| only_bit(bits.into()).map_or(0, |i| values[i]);
        self.sample_rate = of(first >> 4, [48000, 44100, 32000, 16000]);
        let mode = only_bit((first & 0x0F).into());
        self.channels = if mode == Some(3) { 1 } else { 2 };
        if mode == Some(2) {
            self.codec = SbcXq;
        }
        let mode = mode.map_or("?", |i| ["joint stereo", "stereo", "dual channel", "mono"][i]);
        let blocks = of(second >> 4, [16, 12, 8, 4]);
        let subbands = of(second >> 2 & 3, [8, 4, 0, 0]);
        let allocation = only_bit((second & 3).into()).map_or("?", |i| ["loudness", "SNR"][i]);
        self.description = format!(
            "{} {} Hz, {mode}, {blocks} blocks, {subbands} subbands, {allocation}, bitpool {least}-{most}",
            self.codec.name(),
            self.sample_rate
        );
    }

    fn aac(&mut self, object: u8, [rates, more]: [u8; 2], [a, b, d]: [u8; 3]) {
        const BY_BIT: [u32; 12] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000];
        let rate = only_bit(u16::from(rates) << 4 | u16::from(more >> 4));
        self.sample_rate = rate.map_or(0, |i| BY_BIT[i]);
        self.channels = if more & 0x08 != 0 { 1 } else { 2 };
        let bitrate = u32::from_be_bytes([0, a & 0x7F, b, d]);
        let kind = if a & 0x80 != 0 { "VBR" } else { "CBR" };
        self.description = format!(
            "AAC object type 0x{object:02X}, {} Hz, {} ch, {kind}, bitrate {bitrate}",
            self.sample_rate, self.channels
        );
    }

    fn ldac(&mut self, rate: u8, mode: u8) {
        const RATES: [(u8, u32); 6] =
            [(0x20, 44100), (0x10, 48000), (0x08, 88200), (0x04, 96000), (0x02, 176_400), (0x01, 192_000)];
        if let Some(i) = RATES.iter().position(|(bit, _)| *bit == rate) {
            (self.ldac_rate, self.sample_rate) = (Some(i as u8), RATES[i].1);
        }
        self.ldac_mode = [0x04, 0x02, 0x01].iter().position(|bit| *bit == mode).map(|i| i as u8);
        self.channels = if self.ldac_mode == Some(0) { 1 } else { 2 };
        let mode = self.ldac_mode.map_or("?", |i| ["mono", "dual channel", "stereo"][usize::from(i)]);
        self.description = format!("LDAC {} Hz, {mode}", self.sample_rate);
    }

    fn opus(&mut self, value: u8) {
        self.sample_rate = if value & 0x80 != 0 { OPUS_RATE } else { 0 };
        let (channels, mode) = match value & 0x07 {
            1 => (1, "mono"),
            2 => (2, "stereo"),
            4 => (2, "dual mono"),
            _ => (0, "?"),
        };
        self.channels = channels;
        self.opus_frame_ms = match value & 0x18 {
            0x08 => 10,
            0x10 => 20,
            _ => 0,
        };
        let frame = if self.opus_frame_ms == 0 { "?".to_string() } else { self.opus_frame_ms.to_string() };
        self.description = format!("Opus {} Hz, {mode}, {frame} ms frames", self.sample_rate);
    }

    /// aptX, aptX LL and FastStream come without an RTP header
    pub fn has_rtp(&self) -> bool {
        !matches!(self.codec, Aptx | AptxLl | FastStream)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sbc_xq_shares_the_endpoint_of_sbc() {
        assert_eq!(endpoints(&[Ldac, SbcXq, Sbc]), [Ldac, Sbc]);
        assert_eq!(endpoints(&[SbcXq]), [Sbc]);
        assert_eq!(endpoints(&[Sbc]), [Sbc]);
    }

    #[test]
    fn dual_channel_comes_with_sbc_xq_only() {
        assert_eq!(Sbc.capability(53, true), [0, 0, 0xFF, 0xFF, 2, 53]);
        let without = Sbc.capability(53, false)[2];
        assert_eq!((without & 0x04, without & 0x0B), (0, 0x0B));
    }

    #[test]
    fn sbc_xq_needs_its_bitpool() {
        assert!(offered(&Codec::ALL, 53).contains(&SbcXq));
        assert!(offered(&Codec::ALL, 43).contains(&SbcXq));
        assert!(!offered(&Codec::ALL, 42).contains(&SbcXq));
        assert_eq!(offered(&[Sbc, Aac, Sbc], 53), [Sbc, Aac]);
    }

    #[test]
    fn vendor_codecs_are_listed_as_bluecaster_reads_them() {
        assert_eq!(Opus.capability(53, true), [0, 0xFF, 0xE0, 0, 0, 0, 1, 0, 0x80 | 0x18 | 0x03]);
        assert_eq!(FastStream.capability(53, true), [0, 0xFF, 0x0A, 0, 0, 0, 1, 0, 1, 3]);
    }

    #[test]
    fn names_are_ids_with_capitals_and_spaces() {
        for codec in Codec::ALL {
            assert_eq!(codec.name().to_lowercase().replace(' ', ""), codec.id());
            assert_eq!((Codec::named(codec.id()), Codec::named(codec.name())), (Some(codec), Some(codec)));
        }
        assert_eq!(Codec::named("lc3"), None);
    }

    #[test]
    fn dual_channel_sbc_is_sbc_xq() {
        let c = Configuration::new(Sbc, &[0x14, 0x15, 2, 43]);
        assert_eq!((c.codec, c.sample_rate, c.channels, c.has_rtp()), (SbcXq, 48000, 2, true));
        assert_eq!(c.description, "SBC XQ 48000 Hz, dual channel, 16 blocks, 8 subbands, loudness, bitpool 2-43");
        assert_eq!(Configuration::new(Sbc, &[0x21, 0x15, 2, 53]).codec, Sbc);
    }

    #[test]
    fn faststream_is_read() {
        let c = Configuration::new(FastStream, &vendor(0x0A, 1, &[1, 2]));
        assert_eq!((c.sample_rate, c.channels, c.has_rtp()), (44100, 2, false));
        assert_eq!(c.description, "FastStream 44100 Hz, music");
        assert_eq!(Configuration::new(FastStream, &vendor(0x0A, 1, &[1, 1])).sample_rate, 48000);
    }

    #[test]
    fn opus_is_read() {
        let c = Configuration::new(Opus, &vendor(0xE0, 1, &[0x92]));
        assert_eq!((c.sample_rate, c.channels, c.opus_frame_ms, c.has_rtp()), (48000, 2, 20, true));
        assert_eq!(c.description, "Opus 48000 Hz, stereo, 20 ms frames");
        let mono = Configuration::new(Opus, &vendor(0xE0, 1, &[0x89]));
        assert_eq!((mono.channels, mono.opus_frame_ms), (1, 10));
    }

    #[test]
    fn what_is_cut_short_is_told() {
        let c = Configuration::new(Aac, &[0x80, 1]);
        assert_eq!((c.sample_rate, c.description.as_str()), (0, "AAC (unparsed configuration 8001)"));
    }
}
