//! A2DP codecs for BlueCaster: the registry.
//!
//! - [`descriptor`]: the [`Codec`] descriptor of a [`CodecKind`] (its
//!   negotiation and its encoder), and [`negotiation`], its negotiation
//!   alone: the one place that lists the codec family crates. A codec whose
//!   feature is off is not built in: it has no descriptor, and [`create`]
//!   answers [`EncoderError::NotAvailable`]. Its negotiation is built in
//!   all the same, so its offers are read as before.
//! - [`create`]: builds the encoder for a [`CodecKind`].
//! - [`Encoder`] and its types: crate codec-api, re-exported.
//! - [`sbc`]: the SBC encoder, ported from Bluedroid to Rust (bit-exact),
//!   always built in; [`g722`] for ASHA, always built in too.
//! - LDAC, aptX family, AAC, LHDC V5, Opus (Android's and PipeWire's Opus
//!   05), SSC: safe wrappers of the C encoders
//!   (crates `*-sys`), behind cargo features.
//! - [`aptx_adaptive`]: aptX Adaptive, a pure-Rust encoder (crate
//!   `aptx-adaptive`), behind a cargo feature too.
//! - [`caps`]: what a device offers ([`caps::RemoteCaps`], each offer read
//!   by its codec family), the local stream endpoints in their slot order,
//!   and the codec choice (Auto).
//!
//! Each codec family is its own crate (codec-sbc, codec-aac, ...) and is
//! re-exported here at its old path (`codec::aac`, ...). No encoder code may
//! be added here, and no rule of one codec: a codec goes into its own crate
//! with its encoder, its packet rules ([`PacketRules`], which its encoder
//! hands out with [`Encoder::packet_rules`]), its descriptor and its
//! negotiation (how it reads its codec information), its part of the
//! encoder setup ([`FamilyPeer`], re-exported in [`peer`]) and its options
//! ([`Negotiate::options`], which profiles, the UI and stream requests carry
//! by key) and its card for the UI ([`Negotiate::ui`]), gets a row in
//! a2dp-caps's codec table, a feature here, a line in [`descriptor`] and in
//! [`negotiation`], and its place in caps's endpoint lists.
//! The packetizer in crate pipeline follows those rules and knows no codec.

#![forbid(unsafe_code)]

pub use codec_g722 as g722;
pub use codec_sbc as sbc;

#[cfg(feature = "aac")]
pub use codec_aac as aac;
#[cfg(feature = "aptx")]
pub use codec_aptx as aptx;
#[cfg(feature = "aptx-adaptive")]
pub use codec_aptx_adaptive as aptx_adaptive;
#[cfg(feature = "lc3")]
pub use codec_lc3 as lc3;
#[cfg(feature = "ldac")]
pub use codec_ldac as ldac;
#[cfg(feature = "lhdcv5")]
pub use codec_lhdcv5 as lhdcv5;
#[cfg(feature = "opus")]
pub use codec_opus as opus;
#[cfg(feature = "ssc")]
pub use codec_ssc as ssc;

pub mod caps;

/// Each codec family's part of [`PeerParams`], built in whether the
/// family's encoder is or not
pub mod peer {
    pub use codec_aac::AacPeer;
    pub use codec_aptx_adaptive::AptxAdaptivePeer;
    pub use codec_lhdcv5::LhdcV5Peer;
    pub use codec_opus::OpusPeer;
    pub use codec_sbc::SbcPeer;
    pub use codec_ssc::SscPeer;
}

pub use a2dp_caps::{AutoOrder, CodecKind, Quality, UiCard, UiQuality, dev};
pub use codec_api::{
    Accept, BudgetLevel, Codec, Encoded, Encoder, EncoderConfig, EncoderDetails, EncoderError, FamilyPeer, Listed,
    Negotiate, Offer, PacketLayout, PacketRules, PacketState, PayloadLimits, Pcm, PcmFormat, PeerInputs, PeerParams,
    RadioLoad, RateSteps, Refusal, Retry, Setup, SinkFormat, StreamAsk, abr, packet,
};
pub use codec_api::{CodecOptions, OptionDef, OptionKind, OptionValue};

/// Every codec's options ([`Negotiate::options`]), codec by codec in
/// [`CodecKind::ALL`]'s order, whether the codec is built in or not: a
/// profile keeps them either way
pub fn options() -> impl Iterator<Item = &'static OptionDef> {
    CodecKind::ALL.into_iter().flat_map(|k| negotiation(k).options())
}

/// Every codec's cards on the UI's Codecs screen ([`Negotiate::ui`]) in
/// their default order, whether the codec is built in or not: Auto's order
/// ([`CodecKind::AUTO_PRIORITY`]), then the codecs Auto never takes, except
/// a card that goes right after another ([`UiCard::after`])
pub fn ui_cards() -> Vec<(CodecKind, &'static UiCard)> {
    let auto = CodecKind::AUTO_PRIORITY.into_iter();
    let others = CodecKind::ALL.into_iter().filter(|k| !CodecKind::AUTO_PRIORITY.contains(k));
    let mut cards: Vec<(CodecKind, &'static UiCard)> = Vec::new();
    for kind in auto.chain(others) {
        for card in negotiation(kind).ui() {
            let before = card.after.and_then(|key| cards.iter().position(|(k, c)| c.key(*k) == key));
            cards.insert(before.map_or(cards.len(), |i| i + 1), (kind, card));
        }
    }
    cards
}

/// How `kind` negotiates, whether its encoder is built in or not: an offer
/// of a codec that is not built in is still read. For the setup of a
/// stream, not per packet.
pub fn negotiation(kind: CodecKind) -> &'static dyn Negotiate {
    match kind {
        CodecKind::Sbc => &sbc::SBC,
        CodecKind::SbcXq => &sbc::SBC_XQ,
        CodecKind::FastStream => &sbc::FASTSTREAM,
        CodecKind::Aac => &codec_aac::AAC,
        CodecKind::Aptx => &codec_aptx::APTX,
        CodecKind::AptxHd => &codec_aptx::APTX_HD,
        CodecKind::AptxLl => &codec_aptx::APTX_LL,
        CodecKind::Ldac => &codec_ldac::LDAC,
        CodecKind::LhdcV5 => &codec_lhdcv5::LHDCV5,
        CodecKind::Opus => &codec_opus::OPUS,
        CodecKind::Opus05 => &codec_opus::OPUS05,
        CodecKind::AptxAdaptive => &codec_aptx_adaptive::APTX_ADAPTIVE,
        CodecKind::Ssc => &codec_ssc::SSC,
    }
}

/// The descriptor of `kind`: how it negotiates and builds its encoder. None
/// when it is not built in (its feature is off). For the setup of a stream,
/// not per packet.
pub fn descriptor(kind: CodecKind) -> Option<&'static dyn Codec> {
    match kind {
        CodecKind::Sbc => Some(&sbc::SBC),
        CodecKind::SbcXq => Some(&sbc::SBC_XQ),
        CodecKind::FastStream => Some(&sbc::FASTSTREAM),
        #[cfg(feature = "aac")]
        CodecKind::Aac => Some(&aac::AAC),
        #[cfg(feature = "aptx")]
        CodecKind::Aptx => Some(&aptx::APTX),
        #[cfg(feature = "aptx")]
        CodecKind::AptxHd => Some(&aptx::APTX_HD),
        #[cfg(feature = "aptx")]
        CodecKind::AptxLl => Some(&aptx::APTX_LL),
        #[cfg(feature = "ldac")]
        CodecKind::Ldac => Some(&ldac::LDAC),
        #[cfg(feature = "lhdcv5")]
        CodecKind::LhdcV5 => Some(&lhdcv5::LHDCV5),
        #[cfg(feature = "opus")]
        CodecKind::Opus => Some(&opus::OPUS),
        #[cfg(feature = "opus")]
        CodecKind::Opus05 => Some(&opus::OPUS05),
        #[cfg(feature = "aptx-adaptive")]
        CodecKind::AptxAdaptive => Some(&aptx_adaptive::APTX_ADAPTIVE),
        #[cfg(feature = "ssc")]
        CodecKind::Ssc => Some(&ssc::SSC),
        #[allow(unreachable_patterns)]
        _ => None,
    }
}

/// Creates the encoder for `kind`
pub fn create(kind: CodecKind, config: &EncoderConfig) -> Result<Box<dyn Encoder>, EncoderError> {
    let Some(codec) = descriptor(kind) else {
        return Err(EncoderError::NotAvailable(kind));
    };
    tracing::debug!("codec: creating {kind} encoder: {config:?}");
    let encoder = codec.create(config);
    match &encoder {
        Ok(e) => tracing::debug!(
            "codec: {kind} encoder ready: {:?} input, {} frames per encode, {} per codec frame, up to {} bytes per \
             encode, {} kbps, abr {}, bit rate capped {}, {:?}",
            e.pcm_format(),
            e.pcm_frames_per_encode(),
            e.pcm_frames_per_codec_frame(),
            e.max_output_bytes(),
            e.bitrate_kbps(),
            e.abr_active(),
            e.bitrate_capped(),
            e.details()
        ),
        Err(e) => tracing::debug!("codec: creating the {kind} encoder failed: {e}"),
    }
    encoder
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each option key belongs to one codec and has its codec's prefix
    #[test]
    fn option_keys_are_unique_and_prefixed() {
        let mut seen = std::collections::BTreeSet::new();
        for kind in CodecKind::ALL {
            for def in negotiation(kind).options() {
                assert!(seen.insert(def.key), "{} twice", def.key);
                assert!(def.key.starts_with(&format!("{}_", kind.key())), "{kind}: {}", def.key);
            }
        }
        assert_eq!(seen.len(), 10);
    }

    /// Every codec has its own card, each card once and in the order the
    /// Codecs screen shows; a card of a mode of its own names its codec's
    #[test]
    fn every_codec_has_its_card_in_the_default_order() {
        let keys: Vec<_> = ui_cards().into_iter().map(|(k, c)| c.key(k)).collect();
        assert_eq!(
            keys,
            [
                "lhdcv5",
                "ldac",
                "aptxad",
                "aptxadll",
                "opus",
                "opus05",
                "aptxhd",
                "aptx",
                "aptxll",
                "aac",
                "sbcxq",
                "sbc",
                "ssc",
                "faststream"
            ]
        );
        for kind in CodecKind::ALL {
            let cards = negotiation(kind).ui();
            assert_eq!(cards.first().map(|c| c.key(kind)), Some(kind.key()), "{kind}");
            for card in cards {
                assert!(card.after.is_none_or(|a| keys.contains(&a)), "{kind}: after {:?}", card.after);
                assert_eq!(card.rates.first(), Some(&0), "{kind}: Auto first");
                assert_eq!(card.depths.first(), Some(&0), "{kind}: Auto first");
                assert_eq!(card.qualities.is_empty(), card.fixed_kbps.is_some(), "{kind}: one bit rate or qualities");
            }
            assert_eq!(cards[0].rates.iter().max(), Some(&kind.max_sample_rate()), "{kind}");
        }
    }

    /// Every codec built in has its descriptor, of its own kind, and none
    /// other has one; every codec has its negotiation
    #[test]
    fn a_descriptor_for_each_codec_built_in() {
        for kind in CodecKind::ALL {
            assert_eq!(negotiation(kind).kind(), kind);
            let d = descriptor(kind);
            assert_eq!(d.is_some(), kind.available(), "{kind}");
            if let Some(d) = d {
                assert_eq!(d.kind(), kind);
                assert_eq!(d.max_sample_rate(), kind.max_sample_rate(), "{kind}");
                assert_eq!(d.developer_only(), kind.developer_only(), "{kind}");
                assert_eq!(d.shares_endpoint_of(), caps::endpoint_kind(kind), "{kind}");
            }
        }
    }
}
