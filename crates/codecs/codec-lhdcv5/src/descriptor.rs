//! LHDC V5's descriptor: its negotiation and its encoder, for crate codec's
//! registry

use a2dp_caps::caps::{ConfigError, ConfigRequest, LocalEndpoint};
use a2dp_caps::ui::{HI_RES_DEPTHS, UiCard, UiQuality};
use codec_api::{Accept, Asks, CodecKind, Listed, Negotiate, Offer, OptionDef, OptionKind, Quality, Setup, StreamAsk};

use crate::a2dp;
#[cfg(feature = "encoder")]
use codec_api::{Codec, Encoder, EncoderConfig, EncoderError, PeerInputs, PeerParams, RateSteps};

#[cfg(feature = "encoder")]
use crate::{LhdcV5Encoder, set_kbps_frames_per_packet, set_kbps_range};

#[derive(Debug)]
pub struct LhdcV5Codec;

pub static LHDCV5: LhdcV5Codec = LhdcV5Codec;

/// LHDC V5's options in a profile: low latency asked for (issue #543)
pub static LHDCV5_OPTIONS: [OptionDef; 1] = [OptionDef { key: "lhdcv5_low_latency", kind: OptionKind::Bool }];

/// LHDC V5's part of the encoder setup (`codec_api::PeerParams`)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LhdcV5Peer {
    /// The sink's bit rate limits (codec info byte 7, bits 7..4)
    pub bitrate_limits: u8,
    /// Low latency is in the configuration (asked for and listed by the
    /// sink): the encoder runs every 10 ms instead of 20
    pub low_latency: bool,
}

/// LHDC V5's card: Android's four fixed levels (the sink may cap the
/// maximum; Medium-High was left out in issue #86 and is back since issue
/// #203, Medium 480 kbps at 44.1 kHz), ABR, 16 / 24-bit. No 88.2 kHz: the
/// device lists 44.1, 48, 96 and 192 kHz only (issue #86).
pub static LHDCV5_UI: [UiCard; 1] = [UiCard {
    qualities: &[
        UiQuality::new("hq", "1000"),
        UiQuality::new("mhq", "900"),
        UiQuality::new("sq", "500").at_44k("480"),
        UiQuality::new("mq", "400"),
    ],
    abr: true,
    rates: &[0, 44100, 48000, 96000, 192000],
    depths: HI_RES_DEPTHS,
    ..UiCard::bars(5, 2, 2)
}];

impl Negotiate for LhdcV5Codec {
    fn kind(&self) -> CodecKind {
        CodecKind::LhdcV5
    }

    fn ui(&self) -> &'static [UiCard] {
        &LHDCV5_UI
    }

    fn options(&self) -> &'static [OptionDef] {
        &LHDCV5_OPTIONS
    }

    fn local_endpoint(&self) -> Option<LocalEndpoint> {
        Some(a2dp::local_endpoint())
    }

    fn accept(&self, offer: &Offer) -> Accept {
        a2dp::accept(offer)
    }

    fn widen(&self, offer: &mut Offer) {
        a2dp::widen(offer);
    }

    fn listed(&self, offer: &Offer) -> Listed {
        a2dp::listed(offer)
    }

    /// 44.1 / 48 / 96 / 192 kHz as the sink lists them, preferring the rate
    /// asked for
    fn pick_rate(&self, offer: &Offer, preferred: u32, _quality: Quality) -> u32 {
        a2dp::pick_rate(offer, preferred)
    }

    /// 24-bit when the sink lists it, unless 16-bit is wanted
    fn bits(&self, offer: &Offer, _sample_rate: u32, want_16: bool) -> u8 {
        if !want_16 && a2dp::lists_24bit(offer) { 24 } else { 16 }
    }

    fn configure(&self, offer: &Offer, setup: &Setup) -> Result<ConfigRequest, ConfigError> {
        a2dp::configure(offer, setup)
    }

    fn abr_capable(&self) -> bool {
        true
    }

    /// Low latency (P9[6]), the card's setting (issue #543)
    fn asks(&self, ask: &StreamAsk, _offer: &Offer) -> Asks {
        Asks { lhdcv5_low_latency: ask.wanted.lhdcv5_low_latency, ..Asks::default() }
    }
}

#[cfg(feature = "encoder")]
impl Codec for LhdcV5Codec {
    fn create(&self, config: &EncoderConfig) -> Result<Box<dyn Encoder>, EncoderError> {
        Ok(Box::new(LhdcV5Encoder::new(config)?))
    }

    /// The sink's bit rate limits, and low latency when asked for and
    /// listed, as the SET_CONFIGURATION took it
    fn peer(&self, inputs: &PeerInputs<'_>, peer: &mut PeerParams) -> Vec<String> {
        peer.set(LhdcV5Peer {
            bitrate_limits: a2dp::bitrate_limits(inputs.offer),
            low_latency: a2dp::low_latency(inputs.offer, inputs.asks),
        });
        Vec::new()
    }

    /// The sink lists a largest bit rate (P7[5:4])
    fn sink_max_listed(&self, peer: &PeerParams) -> bool {
        peer.get::<LhdcV5Peer>().bitrate_limits & 0x30 != 0
    }

    fn ignore_sink_max(&self, peer: &mut PeerParams) {
        peer.family_mut::<LhdcV5Peer>().bitrate_limits &= !0x30;
    }

    fn low_latency(&self, peer: &PeerParams) -> Option<&'static str> {
        peer.get::<LhdcV5Peer>().low_latency.then_some("LHDC V5 low latency")
    }

    /// A set bit rate; the plan steps both sides of the frames-per-packet
    /// boundaries and Android's top ABR rate
    fn rate_steps(&self, c: &EncoderConfig) -> Option<RateSteps> {
        Some(RateSteps::Kbps { range: set_kbps_range(c), marks: &[400] })
    }

    fn frames_per_packet_at(&self, c: &EncoderConfig, kbps: u32) -> Option<u32> {
        Some(set_kbps_frames_per_packet(c, kbps) as u32)
    }
}
