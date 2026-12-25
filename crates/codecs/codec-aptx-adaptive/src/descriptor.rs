//! aptX Adaptive's descriptor: its negotiation and its encoder, for crate
//! codec's registry

use a2dp_caps::caps::{ConfigError, ConfigRequest, LocalEndpoint};
use a2dp_caps::ui::{UiCard, UiQuality};
use codec_api::{
    Accept, Asks, CodecKind, Listed, Negotiate, Offer, OptionDef, OptionKind, Quality, Refusal, Retry, Setup, StreamAsk,
};

use crate::a2dp;
#[cfg(feature = "encoder")]
use codec_api::{BudgetLevel, Codec, Encoder, EncoderConfig, EncoderError, PeerInputs, PeerParams};

#[cfg(feature = "encoder")]
use crate::AptxAdaptiveEncoder;

#[derive(Debug)]
pub struct AptxAdaptiveCodec;

pub static APTX_ADAPTIVE: AptxAdaptiveCodec = AptxAdaptiveCodec;

/// aptX Adaptive's options in a profile: source-timed asked for
pub static APTX_ADAPTIVE_OPTIONS: [OptionDef; 1] = [OptionDef { key: "aptxad_source_timed", kind: OptionKind::Bool }];

/// aptX Adaptive's part of the encoder setup (`codec_api::PeerParams`; the
/// piconet clock reading is the shared `link_clock`)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AptxAdaptivePeer {
    /// The sink is R2 (its codec information has the capability
    /// extension), which changes the bitstream and the tables
    pub r2: bool,
    /// Configured source-timed (the RTP timestamp is a time to play on the
    /// piconet clock, SSRC `SSRC_SOURCE_TIMED`)
    pub source_timed: bool,
}

/// aptX Adaptive's cards. Its own: High with an R1 sink (an R2 sink: 427
/// -> 340), 48 kHz; ABR steps down from High. 96 kHz when chosen, to a
/// device that lists it (an R2 one), 646 kbps. Always 24-bit. Its low
/// latency mode ("ll") is a card of its own beside it (issue #86): 48 kHz,
/// 24-bit, one bit rate, no ABR.
pub static APTX_ADAPTIVE_UI: [UiCard; 2] = [
    UiCard {
        qualities: &[UiQuality::new("hq", "427").at_96k("646"), UiQuality::new("ll", "265")],
        abr: true,
        rates: &[0, 48000, 96000],
        bits: Some(24),
        ..UiCard::bars(4, 3, 4)
    },
    UiCard {
        card: Some(("aptxadll", "aptX Adaptive LL")),
        after: Some("aptxad"),
        fixed_kbps: Some([265, 265]),
        rates: &[0, 48000],
        bits: Some(24),
        ..UiCard::bars(3, 5, 3)
    },
];

impl Negotiate for AptxAdaptiveCodec {
    fn kind(&self) -> CodecKind {
        CodecKind::AptxAdaptive
    }

    fn ui(&self) -> &'static [UiCard] {
        &APTX_ADAPTIVE_UI
    }

    /// 48 kHz; 96 kHz when asked for in high quality and an R2 sink lists
    /// it
    fn pick_rate(&self, offer: &Offer, preferred: u32, quality: Quality) -> u32 {
        a2dp::pick_rate(offer, preferred, quality.for_codec(CodecKind::AptxAdaptive))
    }

    fn options(&self) -> &'static [OptionDef] {
        &APTX_ADAPTIVE_OPTIONS
    }

    fn local_endpoint(&self) -> Option<LocalEndpoint> {
        Some(a2dp::local_endpoint())
    }

    fn accept(&self, offer: &Offer) -> Accept {
        a2dp::accept(offer)
    }

    fn listed(&self, offer: &Offer) -> Listed {
        a2dp::listed(offer)
    }

    fn configure(&self, offer: &Offer, setup: &Setup) -> Result<ConfigRequest, ConfigError> {
        a2dp::configure(offer, setup)
    }

    /// Always 24-bit
    fn bits(&self, _offer: &Offer, _sample_rate: u32, _want_16: bool) -> u8 {
        24
    }

    fn abr_capable(&self) -> bool {
        true
    }

    /// Source-timed streams start from a piconet clock reading
    fn wants_link_clock(&self) -> bool {
        true
    }

    /// Source-timed, the card's setting (the Bose QC Ultra, Sennheiser's
    /// MOMENTUM True Wireless 5); everyone's since issue #671
    fn asks(&self, ask: &StreamAsk, _offer: &Offer) -> Asks {
        Asks { aptxad_source_timed: ask.wanted.aptxad_source_timed, ..Asks::default() }
    }

    /// Source-timed and refused: the Bose QC Ultra refuses it now and then
    /// (AVDTP error 0x81) and takes the same configuration on the next
    /// connection
    fn on_refusal(&self, refusal: Refusal, asks: Asks) -> Retry {
        if refusal == Refusal::Refused && asks.aptxad_source_timed {
            Retry::SameAgain { what: "the source-timed configuration" }
        } else {
            Retry::No
        }
    }
}

#[cfg(feature = "encoder")]
impl Codec for AptxAdaptiveCodec {
    fn create(&self, config: &EncoderConfig) -> Result<Box<dyn Encoder>, EncoderError> {
        Ok(Box::new(AptxAdaptiveEncoder::new(config)?))
    }

    /// R2 or R1, and source-timed as the SET_CONFIGURATION asked for it
    /// (the link clock reading is the stream's)
    fn peer(&self, inputs: &PeerInputs<'_>, peer: &mut PeerParams) -> Vec<String> {
        peer.set(AptxAdaptivePeer { r2: a2dp::r2(inputs.offer), source_timed: inputs.asks.aptxad_source_timed });
        Vec::new()
    }

    fn timed_by_link_clock(&self, peer: &PeerParams) -> bool {
        peer.get::<AptxAdaptivePeer>().source_timed
    }

    /// Starts at its middle level and steps down from there under ABR
    fn apply_budget(&self, _level: BudgetLevel, config: &mut EncoderConfig) {
        config.quality = Quality::Standard;
    }
}
