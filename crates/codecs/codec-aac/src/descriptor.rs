//! AAC's descriptor: its negotiation and its encoder, for crate codec's
//! registry

use a2dp_caps::caps::{ConfigError, ConfigRequest, LocalEndpoint};
#[cfg(feature = "encoder")]
use a2dp_caps::dev::AAC_KBPS;
use a2dp_caps::ui::{UiCard, UiQuality};
use codec_api::{Accept, Asks, CodecKind, Listed, Negotiate, Offer, Quality, Setup, SinkFormat, StreamAsk};

use crate::a2dp;
#[cfg(feature = "encoder")]
use codec_api::{BudgetLevel, Codec, Encoder, EncoderConfig, EncoderError, PeerInputs, PeerParams, RateSteps};

#[cfg(feature = "encoder")]
use crate::AacEncoder;

#[derive(Debug)]
pub struct AacCodec;

pub static AAC: AacCodec = AacCodec;

/// AAC's part of the encoder setup (`codec_api::PeerParams`)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AacPeer {
    /// The largest bit rate configured, or a further headphone's budget
    /// (more headphones), in bps (0 = no limit)
    pub max_bitrate: u32,
}

/// AAC's card: High at 256 kbps (at most the device's largest), the ABR
/// switch as variable bit rate
pub static AAC_UI: [UiCard; 1] =
    [UiCard { qualities: &[UiQuality::new("hq", "256")], vbr: true, ..UiCard::bars(3, 2, 4) }];

impl Negotiate for AacCodec {
    fn kind(&self) -> CodecKind {
        CodecKind::Aac
    }

    fn ui(&self) -> &'static [UiCard] {
        &AAC_UI
    }

    fn local_endpoint(&self) -> Option<LocalEndpoint> {
        Some(a2dp::local_endpoint())
    }

    fn sink_endpoint(&self) -> Option<LocalEndpoint> {
        Some(a2dp::sink_endpoint())
    }

    fn sink_format(&self, info: &[u8]) -> Result<SinkFormat, String> {
        Ok(a2dp::sink_format(info))
    }

    fn accept(&self, offer: &Offer) -> Accept {
        a2dp::log_taken(offer);
        Accept::Taken
    }

    fn prefer(&self, held: &Offer, new: &Offer) -> bool {
        a2dp::prefer(held, new)
    }

    fn usable(&self, offer: &Offer) -> bool {
        a2dp::usable_offer(offer)
    }

    fn widen(&self, offer: &mut Offer) {
        a2dp::widen(offer);
    }

    /// The SEP with its capabilities not known
    fn forced(&self, _listed: Option<&Offer>) -> Option<Vec<u8>> {
        Some(Vec::new())
    }

    fn listed(&self, offer: &Offer) -> Listed {
        a2dp::listed(offer)
    }

    /// 44.1 or 48 kHz as the sink lists them
    fn pick_rate(&self, offer: &Offer, preferred: u32, _quality: Quality) -> u32 {
        a2dp::pick_rate(offer, preferred)
    }

    /// Variable bit rate: asked for by name with ABR on, where the sink
    /// lists it
    fn asks(&self, ask: &StreamAsk, offer: &Offer) -> Asks {
        Asks { vbr: ask.wanted.vbr && ask.named && a2dp::vbr(offer), ..Asks::default() }
    }

    fn configure(&self, offer: &Offer, setup: &Setup) -> Result<ConfigRequest, ConfigError> {
        a2dp::configure(offer, setup)
    }
}

#[cfg(feature = "encoder")]
impl Codec for AacCodec {
    fn create(&self, config: &EncoderConfig) -> Result<Box<dyn Encoder>, EncoderError> {
        Ok(Box::new(AacEncoder::new(config)?))
    }

    /// The largest bit rate of the configuration
    fn peer(&self, inputs: &PeerInputs<'_>, peer: &mut PeerParams) -> Vec<String> {
        peer.set(AacPeer { max_bitrate: a2dp::max_bitrate(inputs.offer) });
        Vec::new()
    }

    fn fits_radio_packet(&self) -> bool {
        true
    }

    /// ABR is the variable bit rate the configuration has
    fn stream_abr(&self, ask: &StreamAsk, asks: Asks) -> bool {
        ask.abr && asks.vbr
    }

    fn sink_max_listed(&self, peer: &PeerParams) -> bool {
        peer.get::<AacPeer>().max_bitrate != 0
    }

    fn ignore_sink_max(&self, peer: &mut PeerParams) {
        peer.family_mut::<AacPeer>().max_bitrate = 0;
    }

    /// 192 kbps at most, 128 kbps when low (or the sink's maximum if lower)
    fn apply_budget(&self, level: BudgetLevel, config: &mut EncoderConfig) {
        let budget = match level {
            BudgetLevel::Modest => 192_000,
            BudgetLevel::Low => 128_000,
        };
        let max = &mut config.peer.family_mut::<AacPeer>().max_bitrate;
        *max = if *max == 0 { budget } else { (*max).min(budget) };
    }

    /// A set bit rate: the encoder caps it at what one packet carries and
    /// at the configuration's maximum
    fn rate_steps(&self, c: &EncoderConfig) -> Option<RateSteps> {
        let payload = (u64::from(c.mtu) * 8 * u64::from(c.sample_rate) / 1024 / 1000) as u32;
        let mut hi = (*AAC_KBPS.end()).min(payload);
        let max = c.peer.get::<AacPeer>().max_bitrate;
        if max > 0 {
            hi = hi.min(max / 1000);
        }
        let lo = *AAC_KBPS.start();
        Some(RateSteps::Kbps { range: lo..=hi.max(lo), marks: &[128, 192, 256, 320] })
    }
}
