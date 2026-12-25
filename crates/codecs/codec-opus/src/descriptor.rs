//! The descriptors of Opus and Opus 05: their negotiation and their
//! encoders, for crate codec's registry

use a2dp_caps::caps::{ConfigError, ConfigRequest, LocalEndpoint};
#[cfg(feature = "encoder")]
use a2dp_caps::dev::OPUS_KBPS;
use a2dp_caps::ui::{UiCard, UiQuality};
use codec_api::{Accept, CodecKind, Listed, Negotiate, Offer, Quality, Setup, SinkFormat};
#[cfg(feature = "encoder")]
use codec_api::{Codec, Encoder, EncoderConfig, EncoderError, PeerInputs, PeerParams, RateSteps};

use crate::a2dp;

#[cfg(feature = "encoder")]
use crate::OpusEncoder;

/// Android's Opus or PipeWire's Opus 05
#[derive(Debug)]
pub struct OpusFamily(CodecKind);

/// Opus's and Opus 05's part of the encoder setup (`codec_api::PeerParams`)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OpusPeer {
    /// The frame duration configured, 10 or 20 ms (0 = 20)
    pub frame_ms: u8,
    /// The channels configured on the wire, 1 or 2 (0 = as the input);
    /// mono input is duplicated for a stereo stream
    pub channels: u8,
    /// Opus 05: the largest bit rate configured, in bps (0 = no limit)
    pub max_bitrate: u32,
}

pub static OPUS: OpusFamily = OpusFamily(CodecKind::Opus);
pub static OPUS05: OpusFamily = OpusFamily(CodecKind::Opus05);

/// Opus's card: Android's A2DP Opus, 256 kbps stereo (mono: half), 48
/// kHz, 20 ms frames
pub static OPUS_UI: [UiCard; 1] =
    [UiCard { qualities: &[UiQuality::new("hq", "256")], rates: &[0, 48000], ..UiCard::bars(4, 3, 4) }];
/// Opus 05's card (PipeWire's own Opus; never picked by Auto), beside
/// Opus's: Android Opus' levels, stereo, 48 kHz, 10 ms frames when offered
pub static OPUS05_UI: [UiCard; 1] = [UiCard {
    after: Some("opus"),
    qualities: &[UiQuality::new("hq", "256")],
    rates: &[0, 48000],
    ..UiCard::bars(4, 3, 3)
}];

impl Negotiate for OpusFamily {
    fn kind(&self) -> CodecKind {
        self.0
    }

    fn ui(&self) -> &'static [UiCard] {
        match self.0 {
            CodecKind::Opus05 => &OPUS05_UI,
            _ => &OPUS_UI,
        }
    }

    fn local_endpoint(&self) -> Option<LocalEndpoint> {
        Some(a2dp::local_endpoint(self.0))
    }

    fn sink_endpoint(&self) -> Option<LocalEndpoint> {
        Some(a2dp::sink_endpoint(self.0))
    }

    fn sink_format(&self, info: &[u8]) -> Result<SinkFormat, String> {
        match self.0 {
            CodecKind::Opus05 => a2dp::opus05_sink_format(info),
            _ => Ok(a2dp::opus_sink_format(info)),
        }
    }

    fn accept(&self, offer: &Offer) -> Accept {
        a2dp::accept(self.0, offer)
    }

    fn prefer(&self, held: &Offer, new: &Offer) -> bool {
        a2dp::prefer(self.0, held, new)
    }

    fn widen(&self, offer: &mut Offer) {
        a2dp::widen(self.0, offer);
    }

    fn listed(&self, _offer: &Offer) -> Listed {
        a2dp::listed()
    }

    /// 48 kHz only
    fn pick_rate(&self, _offer: &Offer, _preferred: u32, _quality: Quality) -> u32 {
        48000
    }

    fn configure(&self, offer: &Offer, setup: &Setup) -> Result<ConfigRequest, ConfigError> {
        a2dp::configure(self.0, offer, setup)
    }
}

#[cfg(feature = "encoder")]
impl Codec for OpusFamily {
    fn create(&self, config: &EncoderConfig) -> Result<Box<dyn Encoder>, EncoderError> {
        Ok(Box::new(OpusEncoder::new(self.0, config)?))
    }

    /// The frame duration, the channels on the wire and (Opus 05) the bit
    /// rate limit, as configured
    fn peer(&self, inputs: &PeerInputs<'_>, peer: &mut PeerParams) -> Vec<String> {
        let (frame_ms, channels, max_bitrate) = a2dp::params(self.0, inputs.offer, inputs.channels);
        peer.set(OpusPeer { frame_ms, channels, max_bitrate });
        Vec::new()
    }

    /// Opus 05: the sink's bit rate limit
    fn sink_max_listed(&self, peer: &PeerParams) -> bool {
        self.0 == CodecKind::Opus05 && peer.get::<OpusPeer>().max_bitrate != 0
    }

    fn ignore_sink_max(&self, peer: &mut PeerParams) {
        peer.family_mut::<OpusPeer>().max_bitrate = 0;
    }

    /// A set bit rate: one frame per packet, so the payload caps it (and
    /// Opus 05's configured limit)
    fn rate_steps(&self, c: &EncoderConfig) -> Option<RateSteps> {
        let p: OpusPeer = c.peer.get();
        let frame_ms = if p.frame_ms == 0 { 20 } else { u32::from(p.frame_ms) };
        let payload = u32::from(c.mtu).saturating_sub(1) * 8 / frame_ms;
        let mut hi = (*OPUS_KBPS.end()).min(payload);
        if self.0 == CodecKind::Opus05 && p.max_bitrate > 0 {
            hi = hi.min(p.max_bitrate / 1000);
        }
        let lo = *OPUS_KBPS.start();
        Some(RateSteps::Kbps { range: lo..=hi.max(lo), marks: &[96, 128, 192, 256, 320] })
    }
}
