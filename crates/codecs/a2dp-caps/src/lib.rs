//! A2DP codec identities and the types of the capability negotiation,
//! without encoders.
//!
//! - [`CodecKind`]: the A2DP codecs BlueCaster can stream, generated from
//!   one identity table (key, name, codec type, vendor IDs, feature), and
//!   the order Auto picks them in ([`AutoOrder`]); [`Quality`].
//! - [`caps`]: codec facts and the types of the negotiation: codec IDs and
//!   types, SBC's and AAC's capability layouts, the local endpoint, the
//!   configuration sent with SET_CONFIGURATION, why a codec is not used.
//!   What a device offers and the codec choice are in crate codec
//!   (`codec::caps`).
//! - [`negotiate`]: [`Negotiate`], the negotiation half of a codec's
//!   descriptor, which each codec family implements.
//! - [`sbc`]: the SBC setup the negotiation and the encoder share.
//! - [`options`]: a codec's options, as profiles keep them and a stream
//!   request carries them ([`CodecOptions`]).
//! - [`dev`]: the developer-mode overrides (one global for the program).
//! - [`ui`]: how a codec shows on the UI's codec cards ([`ui::UiCard`]),
//!   without any text to translate.
//!
//! The codec families and the encoders' registry (crate codec) build on
//! this crate, and the Bluetooth stack (bt-host) reads the developer
//! overrides from it. So no encoder, no C library and no stack may be added
//! here: only codec facts and the negotiation's types. Which encoders the
//! program has comes in through the cargo features of the same names as
//! codec's ([`CodecKind::available`]). A new codec gets a row in the table
//! here and a line in codec's registry.

#![forbid(unsafe_code)]

pub mod caps;
pub mod dev;
pub mod negotiate;
pub mod options;
pub mod sbc;
pub mod ui;

pub use negotiate::{Accept, Listed, Negotiate, Offer, Refusal, Retry, Setup, SinkFormat, StreamAsk};
pub use options::{CodecOptions, OptionDef, OptionKind, OptionValue};
pub use ui::{UiBars, UiCard, UiQuality};

use std::fmt;

/// Generates [`CodecKind`] and its identity methods from one table: a row
/// per codec, in the order of [`CodecKind::ALL`]. A row has the key
/// (profiles.json, IPC, command line), the display name, the AVDTP media
/// codec type, the vendor and codec IDs it is recognised by (every alias),
/// the codec whose remote SEP and local endpoint it shares (SBC XQ: SBC's),
/// the highest capture rate, whether it is a codec of developer mode, and
/// the cargo feature that builds its encoder in (`always`: built in).
macro_rules! codecs {
    (
        $(#[$enum_meta:meta])*
        pub enum CodecKind {
            $(
                $(#[$meta:meta])*
                $variant:ident {
                    key: $key:literal,
                    name: $name:literal,
                    codec_type: $codec_type:path,
                    ids: [$(($vendor_id:path, $codec_id:path)),* $(,)?],
                    $(shares: $shares:ident,)?
                    max_rate: $max_rate:literal,
                    developer: $developer:literal,
                    feature: $feature:tt $(,)?
                }
            ),* $(,)?
        }
    ) => {
        $(#[$enum_meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum CodecKind {
            $($(#[$meta])* $variant,)*
        }

        impl CodecKind {
            /// Every codec, in the table's order: the order of persisted and
            /// IPC codec key lists
            pub const ALL: [CodecKind; codecs!(@count $($variant)*)] = [$(CodecKind::$variant,)*];

            /// Display name (as v1 shows it)
            pub fn name(self) -> &'static str {
                match self {
                    $(CodecKind::$variant => $name,)*
                }
            }

            /// Key in profiles.json and on the command line
            pub fn key(self) -> &'static str {
                match self {
                    $(CodecKind::$variant => $key,)*
                }
            }

            /// AVDTP media codec type ([`caps::CODEC_TYPE_SBC`], ...)
            pub fn codec_type(self) -> u8 {
                match self {
                    $(CodecKind::$variant => $codec_type,)*
                }
            }

            /// The (vendor ID, codec ID) pairs a vendor codec is listed
            /// under, every alias; empty for SBC, SBC XQ and AAC
            pub fn vendor_ids(self) -> &'static [(u32, u16)] {
                match self {
                    $(CodecKind::$variant => &[$(($vendor_id, $codec_id)),*],)*
                }
            }

            /// The codec whose remote SEP and local endpoint this one
            /// streams on: SBC XQ shares SBC's (it offers all channel modes
            /// and a bitpool up to 53), every other codec has its own
            pub fn shares_endpoint_of(self) -> CodecKind {
                match self {
                    $(CodecKind::$variant => codecs!(@shares $variant $($shares)?),)*
                }
            }

            /// Highest capture sample rate the codec takes
            pub fn max_sample_rate(self) -> u32 {
                match self {
                    $(CodecKind::$variant => $max_rate,)*
                }
            }

            /// Only in developer mode (issue #86): PipeWire's Opus 05, which
            /// only PipeWire implements and which is not verified with one.
            /// Otherwise the app neither shows it nor uses it: a device's is
            /// left out as if it did not offer it
            /// (`codec::caps::RemoteCaps::without_developer_codecs`).
            pub fn developer_only(self) -> bool {
                match self {
                    $(CodecKind::$variant => $developer,)*
                }
            }

            /// The cargo feature that builds the codec's encoder in; None:
            /// always built in
            pub fn feature(self) -> Option<&'static str> {
                match self {
                    $(CodecKind::$variant => codecs!(@feature_name $feature),)*
                }
            }

            /// Whether the encoder for this codec is built in
            pub fn available(self) -> bool {
                match self {
                    $(CodecKind::$variant => codecs!(@available $feature),)*
                }
            }
        }
    };
    (@count) => { 0 };
    (@count $head:ident $($tail:ident)*) => { 1 + codecs!(@count $($tail)*) };
    (@shares $variant:ident) => { CodecKind::$variant };
    (@shares $variant:ident $shares:ident) => { CodecKind::$shares };
    (@feature_name always) => { None };
    (@feature_name $feature:literal) => { Some($feature) };
    (@available always) => { true };
    (@available $feature:literal) => { cfg!(feature = $feature) };
}

codecs! {
    /// The A2DP codecs BlueCaster can stream. A codec that is not built in
    /// ([`CodecKind::available`]) is still recognised by its kind.
    pub enum CodecKind {
        Ldac {
            key: "ldac",
            name: "LDAC",
            codec_type: caps::CODEC_TYPE_VENDOR,
            ids: [(caps::LDAC_VENDOR_ID, caps::LDAC_CODEC_ID)],
            max_rate: 96000,
            developer: false,
            feature: "ldac",
        },
        AptxHd {
            key: "aptxhd",
            name: "aptX HD",
            codec_type: caps::CODEC_TYPE_VENDOR,
            ids: [(caps::APTXHD_VENDOR_ID, caps::APTXHD_CODEC_ID)],
            max_rate: 48000,
            developer: false,
            feature: "aptx",
        },
        AptxLl {
            key: "aptxll",
            name: "aptX Low Latency",
            codec_type: caps::CODEC_TYPE_VENDOR,
            ids: [(caps::APTXLL_VENDOR_ID, caps::APTXLL_CODEC_ID), (caps::APTXLL_VENDOR_ID2, caps::APTXLL_CODEC_ID)],
            max_rate: 48000,
            developer: false,
            feature: "aptx",
        },
        Aptx {
            key: "aptx",
            name: "aptX",
            codec_type: caps::CODEC_TYPE_VENDOR,
            ids: [(caps::APTX_VENDOR_ID, caps::APTX_CODEC_ID)],
            max_rate: 48000,
            developer: false,
            feature: "aptx",
        },
        /// High-bitrate SBC as PipeWire / Android custom ROMs call it: dual
        /// channel, 16 blocks, 8 subbands, loudness, a high bitpool
        SbcXq {
            key: "sbcxq",
            name: "SBC XQ",
            codec_type: caps::CODEC_TYPE_SBC,
            ids: [],
            shares: Sbc,
            max_rate: 48000,
            developer: false,
            feature: always,
        },
        Sbc {
            key: "sbc",
            name: "SBC",
            codec_type: caps::CODEC_TYPE_SBC,
            ids: [],
            max_rate: 48000,
            developer: false,
            feature: always,
        },
        Aac {
            key: "aac",
            name: "AAC",
            codec_type: caps::CODEC_TYPE_AAC,
            ids: [],
            max_rate: 48000,
            developer: false,
            feature: "aac",
        },
        LhdcV5 {
            key: "lhdcv5",
            name: "LHDC V5",
            codec_type: caps::CODEC_TYPE_VENDOR,
            ids: [(caps::LHDCV5_VENDOR_ID, caps::LHDCV5_CODEC_ID)],
            max_rate: 192000,
            developer: false,
            feature: "lhdcv5",
        },
        Opus {
            key: "opus",
            name: "Opus",
            codec_type: caps::CODEC_TYPE_VENDOR,
            ids: [(caps::OPUS_VENDOR_ID, caps::OPUS_CODEC_ID)],
            max_rate: 48000,
            developer: false,
            feature: "opus",
        },
        /// PipeWire's own A2DP Opus ("Opus 05", vendor 0x000005F1 / codec
        /// 0x1005), stereo music direction only; never Auto's choice
        Opus05 {
            key: "opus05",
            name: "Opus 05",
            codec_type: caps::CODEC_TYPE_VENDOR,
            ids: [(caps::OPUS05_VENDOR_ID, caps::OPUS05_CODEC_ID)],
            max_rate: 48000,
            developer: true,
            feature: "opus",
        },
        /// CSR FastStream: SBC frames (joint stereo, bitpool 29) with neither a
        /// media payload header nor an RTP header; music direction only
        FastStream {
            key: "faststream",
            name: "FastStream",
            codec_type: caps::CODEC_TYPE_VENDOR,
            ids: [(caps::FASTSTREAM_VENDOR_ID, caps::FASTSTREAM_CODEC_ID)],
            max_rate: 48000,
            developer: false,
            feature: always,
        },
        /// aptX Adaptive (vendor 0x000000D7 / codec 0x00AD), 48 / 96 kHz
        /// stereo, HQ or low latency ([`Quality::LowLatency`]); Auto's choice
        /// after LHDC V5 and LDAC (issue #86, confirmed on an EarFun Air Pro 4+)
        AptxAdaptive {
            key: "aptxad",
            name: "aptX Adaptive",
            codec_type: caps::CODEC_TYPE_VENDOR,
            ids: [(caps::APTXAD_VENDOR_ID, caps::APTXAD_CODEC_ID)],
            max_rate: 96000,
            developer: false,
            feature: "aptx-adaptive",
        },
        /// Samsung Scalable Codec, in its 24-bit modes the Samsung Seamless
        /// Codec (vendor 0x00000075 / codec 0x0103): Galaxy Buds. 44.1 / 48 kHz
        /// 16-bit, 48 kHz 24-bit, 96 kHz 24-bit, stereo. Only in developer mode
        /// and never Auto's choice: not verified with Galaxy Buds (issue #700)
        Ssc {
            key: "ssc",
            name: "SSC",
            codec_type: caps::CODEC_TYPE_VENDOR,
            ids: [(caps::SSC_VENDOR_ID, caps::SSC_CODEC_ID)],
            max_rate: 96000,
            developer: false,
            feature: "ssc",
        },
    }
}

/// A device's codec order (its profile's `codec_order`, issue #86 round 8):
/// the codecs of [`CodecKind::AUTO_PRIORITY`] in the order the user dragged
/// the device's cards into on the Codecs screen (with Auto-select off); the
/// default is that list, highest sound quality first. Auto takes the first
/// one the device offers, and so does a chosen codec the device does not
/// offer (the fallback).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoOrder([CodecKind; 10]);

impl Default for AutoOrder {
    fn default() -> Self {
        AutoOrder(CodecKind::AUTO_PRIORITY)
    }
}

impl AutoOrder {
    /// From codec keys: those of AUTO_PRIORITY in the order given (others
    /// and repeats left out), then any missing in their default order. An
    /// empty list is the default order.
    pub fn from_keys<S: AsRef<str>>(keys: &[S]) -> AutoOrder {
        let mut order = Vec::with_capacity(CodecKind::AUTO_PRIORITY.len());
        let given = keys.iter().filter_map(|k| CodecKind::from_key(k.as_ref()));
        for k in given.chain(CodecKind::AUTO_PRIORITY) {
            if CodecKind::AUTO_PRIORITY.contains(&k) && !order.contains(&k) {
                order.push(k);
            }
        }
        AutoOrder(order.try_into().unwrap_or(CodecKind::AUTO_PRIORITY))
    }

    pub fn codecs(&self) -> [CodecKind; 10] {
        self.0
    }

    pub fn is_default(&self) -> bool {
        self.0 == CodecKind::AUTO_PRIORITY
    }

    /// Where the codec stands (0 = first). Opus 05 stands with Opus,
    /// FastStream and SSC after the last.
    pub fn rank(&self, kind: CodecKind) -> usize {
        let at = |k: CodecKind| self.0.iter().position(|&c| c == k).unwrap_or(0);
        match kind {
            CodecKind::Opus05 => at(CodecKind::Opus),
            CodecKind::FastStream | CodecKind::Ssc => self.0.len(),
            k => at(k),
        }
    }

    /// The codec names in order, for the log
    pub fn names(&self) -> String {
        self.0.iter().map(|k| k.name()).collect::<Vec<_>>().join(" > ")
    }
}

impl CodecKind {
    /// The choice of "Auto", highest sound quality first (issue #86): LHDC
    /// V5, LDAC, aptX Adaptive, Opus (Android's A2DP Opus, 256 kbps stereo),
    /// aptX HD, aptX, then aptX Low Latency (aptX's bit rate, for latency),
    /// AAC, SBC XQ and SBC. SBC XQ stays below AAC: it carries more bits,
    /// but AAC sounds better per bit and SBC XQ has trouble with some
    /// frequencies. A chosen codec the device does not offer falls back
    /// to the first one here the device offers (`codec::caps::choose`). FastStream is not here: it sounds
    /// worse than SBC, so it is used only when chosen. Neither is Opus 05:
    /// only PipeWire implements it (as a sink too), it is not verified with
    /// one, and a PipeWire sink offers Android's Opus as well from PipeWire
    /// 1.2 on. Nor SSC: not verified with Galaxy Buds (issue #700).
    pub const AUTO_PRIORITY: [CodecKind; 10] = [
        CodecKind::LhdcV5,
        CodecKind::Ldac,
        CodecKind::AptxAdaptive,
        CodecKind::Opus,
        CodecKind::AptxHd,
        CodecKind::Aptx,
        CodecKind::AptxLl,
        CodecKind::Aac,
        CodecKind::SbcXq,
        CodecKind::Sbc,
    ];

    /// Where the codec stands in [`CodecKind::AUTO_PRIORITY`] (0 = best).
    /// Opus 05 stands with Opus, FastStream and SSC below SBC, so a fallback from
    /// them still goes down the list.
    pub fn quality_rank(self) -> usize {
        AutoOrder::default().rank(self)
    }

    pub fn from_key(key: &str) -> Option<CodecKind> {
        CodecKind::ALL.into_iter().find(|c| c.key().eq_ignore_ascii_case(key))
    }

    /// Android's Opus or PipeWire's Opus 05: the same libopus encoder and
    /// packets (one frame per packet behind a 1-byte frame count)
    pub fn is_opus(self) -> bool {
        matches!(self, CodecKind::Opus | CodecKind::Opus05)
    }

    /// The codec a vendor codec capability with these IDs is, by
    /// [`CodecKind::vendor_ids`]
    pub fn from_vendor_ids(vendor_id: u32, codec_id: u16) -> Option<CodecKind> {
        CodecKind::ALL.into_iter().find(|k| k.vendor_ids().contains(&(vendor_id, codec_id)))
    }
}

impl fmt::Display for CodecKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Quality mode (codec-specific meaning, as in v1). Since issue #86 each
/// codec offers only some ([`Quality::for_codec`]); the encoders still map
/// every one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Quality {
    /// LDAC 990 kbps, SBC bitpool 53, SBC XQ ~552 kbps, AAC 256 kbps,
    /// LHDC V5 1000 kbps, Opus 256 kbps, SSC 192 kbps (96 kHz: 584 kbps)
    #[default]
    High,
    /// LDAC 660 kbps, SBC bitpool 35, SBC XQ ~505 kbps, AAC 192 kbps, Opus
    /// 192 kbps
    Standard,
    /// LDAC 330 kbps, SBC bitpool 19, SBC XQ ~385 kbps, AAC 128 kbps, Opus
    /// 128 kbps
    Mobile,
    /// LHDC V5 only (900 kbps); other codecs treat it as High
    MediumHigh,
    /// aptX Adaptive only: its low latency mode (~265 kbps); other codecs
    /// treat it as High
    LowLatency,
}

impl Quality {
    /// "hq" / "sq" / "mq" / "mhq" / "ll" (profiles.json)
    pub fn from_key(key: &str) -> Quality {
        match key {
            "sq" => Quality::Standard,
            "mq" => Quality::Mobile,
            "mhq" => Quality::MediumHigh,
            "ll" => Quality::LowLatency,
            _ => Quality::High,
        }
    }

    /// The quality a `kind` stream runs with (issue #86): LDAC and LHDC V5
    /// offer High, Medium (Standard) and Low (Mobile), LHDC V5 also
    /// Medium-High (900 kbps, as Android; issue #203), aptX Adaptive High
    /// and Low Latency, every other codec High only (its highest bit rate
    /// the device takes; ABR / VBR does the rest). A quality the codec no
    /// longer offers (a profile saved before, the CLI's -q) is High.
    pub fn for_codec(self, kind: CodecKind) -> Quality {
        match (kind, self) {
            (CodecKind::Ldac | CodecKind::LhdcV5, Quality::Standard | Quality::Mobile) => self,
            (CodecKind::LhdcV5, Quality::MediumHigh) => self,
            (CodecKind::AptxAdaptive, Quality::LowLatency) => self,
            _ => Quality::High,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Quality::High => "hq",
            Quality::Standard => "sq",
            Quality::Mobile => "mq",
            Quality::MediumHigh => "mhq",
            Quality::LowLatency => "ll",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qualities_each_codec_offers() {
        use Quality::*;
        for q in [Standard, Mobile] {
            assert_eq!(q.for_codec(CodecKind::Ldac), q);
            assert_eq!(q.for_codec(CodecKind::LhdcV5), q);
        }
        // LHDC V5's Medium-High is back (issue #203); LDAC has none
        assert_eq!(MediumHigh.for_codec(CodecKind::LhdcV5), MediumHigh);
        assert_eq!(MediumHigh.for_codec(CodecKind::Ldac), High);
        assert_eq!(LowLatency.for_codec(CodecKind::AptxAdaptive), LowLatency);
        for q in [Standard, Mobile, MediumHigh] {
            assert_eq!(q.for_codec(CodecKind::AptxAdaptive), High, "{q:?}");
        }
        for kind in
            [CodecKind::Aac, CodecKind::Sbc, CodecKind::SbcXq, CodecKind::Opus, CodecKind::Opus05, CodecKind::Ssc]
        {
            for q in [Standard, Mobile, MediumHigh, LowLatency] {
                assert_eq!(q.for_codec(kind), High, "{kind:?} {q:?}");
            }
        }
    }
}
