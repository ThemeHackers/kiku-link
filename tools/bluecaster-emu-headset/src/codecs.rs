//! What the headphones list for each codec (A2DP 1.3, 4.3 to 4.7, and the
//! makers' own codecs).

use serde::{Deserialize, Serialize};

use crate::description::Description;

/// In the order in which they are listed
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    Sbc,
    Aac,
    Aptx,
    AptxHd,
    AptxLl,
    Ldac,
    LhdcV5,
    FastStream,
    Opus,
    /// PipeWire's
    Opus05,
    AptxAd,
    Ssc,
}

impl Codec {
    pub const ALL: [Codec; 12] = [
        Codec::Sbc,
        Codec::Aac,
        Codec::Aptx,
        Codec::AptxHd,
        Codec::AptxLl,
        Codec::Ldac,
        Codec::LhdcV5,
        Codec::FastStream,
        Codec::Opus,
        Codec::Opus05,
        Codec::AptxAd,
        Codec::Ssc,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Codec::Sbc => "sbc",
            Codec::Aac => "aac",
            Codec::Aptx => "aptx",
            Codec::AptxHd => "aptxhd",
            Codec::AptxLl => "aptxll",
            Codec::Ldac => "ldac",
            Codec::LhdcV5 => "lhdcv5",
            Codec::FastStream => "faststream",
            Codec::Opus => "opus",
            Codec::Opus05 => "opus05",
            Codec::AptxAd => "aptxad",
            Codec::Ssc => "ssc",
        }
    }

    /// Whether its media packets start with an RTP header
    pub fn has_rtp(self) -> bool {
        !matches!(self, Codec::Aptx | Codec::AptxLl | Codec::FastStream)
    }

    /// Company and codec number; None for those of the A2DP specification
    fn vendor(self) -> Option<(u32, u16)> {
        Some(match self {
            Codec::Sbc | Codec::Aac => return None,
            Codec::Aptx => (0x004F, 0x0001),
            Codec::AptxHd => (0x00D7, 0x0024),
            Codec::AptxLl => (0x000A, 0x0002),
            Codec::Ldac => (0x012D, 0x00AA),
            Codec::LhdcV5 => (0x053A, 0x4C35),
            Codec::FastStream => (0x000A, 0x0001),
            Codec::Opus => (0x00E0, 0x0001),
            Codec::Opus05 => (0x05F1, 0x1005),
            Codec::AptxAd => (0x00D7, 0x00AD),
            Codec::Ssc => (0x0075, 0x0103),
        })
    }

    /// The codec of a media codec capability or configuration
    pub fn of(capability: &[u8]) -> Option<Codec> {
        Codec::ALL.into_iter().find(|codec| match codec.vendor() {
            None => capability.get(1) == Some(&if *codec == Codec::Sbc { SBC } else { AAC }),
            Some((company, number)) => capability.starts_with(&vendor(company, number, &[])),
        })
    }
}

const AUDIO: u8 = 0;
const SBC: u8 = 0;
const AAC: u8 = 2;
const VENDOR: u8 = 0xFF;

/// In the first byte of an SBC capability or configuration
pub const SBC_DUAL_CHANNEL: u8 = 0x04;
/// The other channel modes
const SBC_CHANNEL_MODES: u8 = 0x0B;

/// aptX Adaptive as headphones of the first and second generation list it
const APTX_ADAPTIVE: [u8; 34] = [
    0x19, 0x0A, 0x37, 0x6A, 0x00, 0xAF, 0x64, 0x4B, 0x00, 0x00, 0xAA, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0,
];
const APTX_ADAPTIVE_2: [u8; 34] = [
    0x39, 0x0A, 0x37, 0x6A, 0x00, 0xAF, 0x64, 0x4B, 0x00, 0x01, 0x03, 0x00, 0x00, 0x0F, 0x02, 0x03, 0x03, 0x03, 0x00,
    0xAA, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

fn vendor(company: u32, number: u16, value: &[u8]) -> Vec<u8> {
    [&[AUDIO << 4, VENDOR][..], &company.to_le_bytes(), &number.to_le_bytes(), value].concat()
}

/// A codec no source knows
pub fn unknown() -> Vec<u8> {
    vendor(0xFFFE, 0x0001, &[0])
}

/// The media codec capability of a codec. `limited`: LHDC V5 at 48 kHz and
/// 400 kbps at most
pub fn capability(codec: Codec, headphones: &Description, limited: bool) -> Vec<u8> {
    // The aptX family: 44.1 and 48 kHz, stereo
    const APTX: u8 = 0x32;
    let value: &[u8] = match codec {
        Codec::Sbc => {
            let sbc = &headphones.sbc;
            // 44.1 and 48 kHz; then all blocks, subbands and allocations
            let dual = if sbc.dual_channel { SBC_DUAL_CHANNEL } else { 0 };
            return vec![AUDIO << 4, SBC, 0x30 | SBC_CHANNEL_MODES | dual, 0xFF, 2, sbc.max_bitpool];
        }
        // MPEG-2 and MPEG-4 AAC LC, 44.1 and 48 kHz, one or two channels,
        // variable bit rate up to 320 kbps
        Codec::Aac => return vec![AUDIO << 4, AAC, 0xC0, 0x01, 0x8C, 0x84, 0xE2, 0x00],
        Codec::Aptx => &[APTX],
        Codec::AptxHd => &[APTX, 0, 0, 0, 0],
        // Extended: the levels of its buffer
        Codec::AptxLl if headphones.aptx_ll_extended => {
            &[APTX, 0x02, 0x00, 0xB4, 0x00, 0x68, 0x01, 0x32, 0x01, 0xB4, 0x00]
        }
        Codec::AptxLl => &[APTX, 0x00],
        // 44.1 to 96 kHz, every channel mode
        Codec::Ldac => &[0x3C, 0x07],
        Codec::LhdcV5 if limited => &[0x30, 0x16, 0x11, 0x40, 0x00],
        Codec::LhdcV5 => &[0x35, 0x06, 0x11, 0x40, 0x00],
        // Music at 44.1 and 48 kHz, voice at 16 kHz
        Codec::FastStream => &[0x03, 0x23],
        // 48 kHz, 20 ms, stereo
        Codec::Opus => &[0x92],
        // Two channels, one coupled stream, front left and right, every frame
        // length, no return channel
        Codec::Opus05 => &[2, 0, 3, 0, 0, 0, 0x1F, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        Codec::AptxAd => {
            const RATES: u8 = 0xF8;
            let own = &headphones.aptx_adaptive;
            let mut value = if own.second { APTX_ADAPTIVE_2 } else { APTX_ADAPTIVE };
            if let Some(rates) = own.rates {
                value[0] = rates & RATES | value[0] & !RATES;
            }
            &value.clone()
        }
        Codec::Ssc => &[headphones.ssc_flags],
    };
    let (company, number) = codec.vendor().expect("SBC and AAC are done");
    vendor(company, number, value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::description::{AptxAdaptive, Sbc};

    #[test]
    fn capabilities_are_told_apart() {
        let headphones = Description::default();
        for codec in Codec::ALL {
            assert_eq!(Codec::of(&capability(codec, &headphones, false)), Some(codec));
        }
        assert_eq!(Codec::of(&unknown()), None);
        assert_eq!(Codec::of(&[]), None);
    }

    #[test]
    fn the_description_changes_what_is_listed() {
        let headphones = Description {
            sbc: Sbc { dual_channel: false, max_bitpool: 35, ..Sbc::default() },
            aptx_adaptive: AptxAdaptive { second: true, rates: Some(0xD1) },
            ..Description::default()
        };
        assert_eq!(capability(Codec::Sbc, &headphones, false), [0, 0, 0x3B, 0xFF, 2, 35]);
        assert_eq!(capability(Codec::AptxAd, &headphones, false)[8], 0xD1);
        assert_eq!(capability(Codec::AptxAd, &headphones, false).len(), 42);
        let ldac = [0, 0xFF, 0x2D, 1, 0, 0, 0xAA, 0, 0x3C, 7];
        assert_eq!(capability(Codec::Ldac, &headphones, false), ldac);
    }
}
