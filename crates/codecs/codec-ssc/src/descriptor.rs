//! SSC's descriptor: its negotiation and its encoder, for crate codec's
//! registry

use a2dp_caps::caps::{ConfigError, ConfigRequest, LocalEndpoint};
use a2dp_caps::ui::{HI_RES_DEPTHS, UiCard, UiQuality};
use codec_api::{Accept, CodecKind, Listed, Negotiate, Offer, Quality, Setup, SinkFormat};
#[cfg(feature = "encoder")]
use codec_api::{Codec, Encoder, EncoderConfig, EncoderError, PeerInputs, PeerParams};

use crate::a2dp;

#[cfg(feature = "encoder")]
use crate::SscEncoder;

#[derive(Debug)]
pub struct SscCodec;

/// SSC's part of the encoder setup (`codec_api::PeerParams`)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SscPeer {
    /// The configuration has the unlimited-bit-rate flag (the sink lists
    /// it): up to 192 kbps at 44.1 / 48 kHz instead of 128
    pub unlimited: bool,
}

pub static SSC: SscCodec = SscCodec;

/// Samsung Scalable / Seamless Codec's card (issue #700; never picked by
/// Auto): 192 kbps at 44.1 / 48 kHz, 584 kbps at 96 kHz; ABR steps down as
/// a Galaxy phone does. 16-bit at 44.1 kHz, 24-bit at 96 kHz, either at 48
/// kHz. After SBC's card.
pub static SSC_UI: [UiCard; 1] = [UiCard {
    after: Some("sbc"),
    qualities: &[UiQuality::new("hq", "192").at_96k("584")],
    abr: true,
    rates: &[0, 44100, 48000, 96000],
    depths: HI_RES_DEPTHS,
    ..UiCard::bars(4, 3, 4)
}];

impl Negotiate for SscCodec {
    fn kind(&self) -> CodecKind {
        CodecKind::Ssc
    }

    fn ui(&self) -> &'static [UiCard] {
        &SSC_UI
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
        a2dp::accept(offer)
    }

    fn widen(&self, offer: &mut Offer) {
        a2dp::widen(offer);
    }

    fn listed(&self, offer: &Offer) -> Listed {
        a2dp::listed(offer)
    }

    /// The rate when the sink lists a mode at it, else 48, 44.1 or 96 kHz
    fn pick_rate(&self, offer: &Offer, preferred: u32, _quality: Quality) -> u32 {
        a2dp::pick_rate(offer, preferred)
    }

    /// By the mode: 24-bit at 96 kHz, 16-bit at 44.1 kHz, at 48 kHz 24-bit
    /// (HiFi) where listed unless 16-bit is wanted and listed too
    fn bits(&self, offer: &Offer, sample_rate: u32, want_16: bool) -> u8 {
        a2dp::bits(offer, sample_rate, want_16)
    }

    fn configure(&self, offer: &Offer, setup: &Setup) -> Result<ConfigRequest, ConfigError> {
        a2dp::configure(offer, setup)
    }

    fn abr_capable(&self) -> bool {
        true
    }
}

#[cfg(feature = "encoder")]
impl Codec for SscCodec {
    fn create(&self, config: &EncoderConfig) -> Result<Box<dyn Encoder>, EncoderError> {
        Ok(Box::new(SscEncoder::new(config)?))
    }

    /// The unlimited-bit-rate flag, as the configuration has it
    fn peer(&self, inputs: &PeerInputs<'_>, peer: &mut PeerParams) -> Vec<String> {
        peer.set(SscPeer { unlimited: a2dp::unlimited(inputs.offer) });
        Vec::new()
    }
}
