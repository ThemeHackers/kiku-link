//! The descriptors of SBC, SBC XQ and FastStream: their negotiation and
//! their encoders, for crate codec's registry

use a2dp_caps::caps::{ConfigError, ConfigRequest, LocalEndpoint};
use a2dp_caps::ui::{UiCard, UiQuality};
use codec_api::{
    Accept, Asks, BudgetLevel, Codec, CodecKind, Encoder, EncoderConfig, EncoderError, Listed, Negotiate, Offer,
    OptionDef, OptionKind, PeerInputs, PeerParams, Quality, RateSteps, Refusal, Retry, Setup, SinkFormat, StreamAsk,
};

use crate::a2dp;
use crate::{FastStreamEncoder, SbcEncoder, SbcParams, max_bitpool};

/// One of the codecs on the SBC frame encoder
#[derive(Debug)]
pub struct SbcFamily(CodecKind);

/// SBC's and SBC XQ's part of the encoder setup (`codec_api::PeerParams`)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SbcPeer {
    /// The sink's SBC bitpool range (0 = not known); the encoder keeps its
    /// bitpool within it
    pub min_bitpool: u8,
    pub max_bitpool: u8,
    /// The bitpool the profile (or a further headphone's budget, more
    /// headphones) asks for (0 = by quality), still within the sink's range
    pub bitpool: u8,
    /// Blocks, subbands, allocation and channel mode, those of the
    /// SET_CONFIGURATION (`codec::caps::RemoteCaps::sbc_params`)
    pub params: SbcParams,
    /// Settings not held to the sink's list: SBC XQ's bitpool up to SBC's
    /// 53 instead of [`crate::xq_max_bitpool`] (issue #86)
    pub unlisted: bool,
}

/// SBC's options in a profile: its bitpool, its lowest bitpool and the
/// frame setup SBC XQ takes too (developer mode only)
pub static SBC_OPTIONS: [OptionDef; 6] = [
    OptionDef { key: "sbc_bitpool", kind: OptionKind::Int },
    OptionDef { key: "sbc_min_bitpool", kind: OptionKind::Int },
    OptionDef { key: "sbc_blocks", kind: OptionKind::Int },
    OptionDef { key: "sbc_subbands", kind: OptionKind::Int },
    OptionDef { key: "sbc_allocation", kind: OptionKind::Text },
    OptionDef { key: "sbc_channel_mode", kind: OptionKind::Text },
];

/// SBC XQ's options in a profile: its own bitpool and lowest bitpool
pub static SBC_XQ_OPTIONS: [OptionDef; 2] = [
    OptionDef { key: "sbcxq_bitpool", kind: OptionKind::Int },
    OptionDef { key: "sbcxq_min_bitpool", kind: OptionKind::Int },
];

pub static SBC: SbcFamily = SbcFamily(CodecKind::Sbc);
pub static SBC_XQ: SbcFamily = SbcFamily(CodecKind::SbcXq);
pub static FASTSTREAM: SbcFamily = SbcFamily(CodecKind::FastStream);

/// SBC's card: High, the highest bitpool the device takes (or the one
/// set), and the adaptive bitpool, down to Mobile's (core: SBC ABR only
/// when the profile asks for SBC / SBC XQ itself)
pub static SBC_UI: [UiCard; 1] =
    [UiCard { qualities: &[UiQuality::new("hq", "~345")], abr: true, bitpool: true, ..UiCard::bars(2, 3, 5) }];
/// SBC XQ's card: dual channel, high bitpool (PipeWire's SBC-XQ); only on
/// sinks whose SBC allows it
pub static SBC_XQ_UI: [UiCard; 1] =
    [UiCard { qualities: &[UiQuality::new("hq", "~552")], abr: true, bitpool: true, ..UiCard::bars(3, 3, 3) }];
/// FastStream's card: CSR's fixed SBC (bitpool 29, ~200 kbps), music only;
/// never picked by Auto
pub static FASTSTREAM_UI: [UiCard; 1] = [UiCard { fixed_kbps: Some([198, 216]), ..UiCard::bars(1, 4, 4) }];

impl Negotiate for SbcFamily {
    fn kind(&self) -> CodecKind {
        self.0
    }

    fn ui(&self) -> &'static [UiCard] {
        match self.0 {
            CodecKind::SbcXq => &SBC_XQ_UI,
            CodecKind::FastStream => &FASTSTREAM_UI,
            _ => &SBC_UI,
        }
    }

    fn options(&self) -> &'static [OptionDef] {
        match self.0 {
            CodecKind::Sbc => &SBC_OPTIONS,
            CodecKind::SbcXq => &SBC_XQ_OPTIONS,
            _ => &[],
        }
    }

    fn local_endpoint(&self) -> Option<LocalEndpoint> {
        match self.0 {
            CodecKind::FastStream => Some(a2dp::faststream_endpoint()),
            CodecKind::Sbc => Some(a2dp::sbc_endpoint()),
            _ => None,
        }
    }

    fn sink_endpoint(&self) -> Option<LocalEndpoint> {
        match self.0 {
            CodecKind::FastStream => Some(a2dp::faststream_sink_endpoint()),
            CodecKind::Sbc => Some(a2dp::sbc_sink_endpoint()),
            _ => None,
        }
    }

    fn sink_format(&self, info: &[u8]) -> Result<SinkFormat, String> {
        Ok(match self.0 {
            CodecKind::FastStream => a2dp::faststream_sink_format(info),
            _ => a2dp::sbc_sink_format(info),
        })
    }

    fn accept(&self, offer: &Offer) -> Accept {
        match self.0 {
            CodecKind::FastStream => a2dp::faststream_accept(offer),
            _ => {
                a2dp::sbc_log_taken(offer);
                Accept::Taken
            }
        }
    }

    /// SBC (SBC XQ reads its offer): the first SEP that allows SBC XQ, else
    /// the last. FastStream: the first.
    fn prefer(&self, held: &Offer, new: &Offer) -> bool {
        self.is_sbc() && a2dp::sbc_prefer(held, new)
    }

    fn usable(&self, offer: &Offer) -> bool {
        a2dp::sbc_usable(self.0, offer)
    }

    fn widen(&self, offer: &mut Offer) {
        match self.0 {
            CodecKind::FastStream => a2dp::faststream_widen(offer),
            _ => a2dp::sbc_widen(offer),
        }
    }

    fn forced(&self, listed: Option<&Offer>) -> Option<Vec<u8>> {
        match self.0 {
            CodecKind::FastStream => self.local_endpoint().map(|ep| ep.caps),
            kind => Some(a2dp::sbc_forced(kind, listed)),
        }
    }

    fn listed(&self, offer: &Offer) -> Listed {
        match self.0 {
            CodecKind::FastStream => a2dp::faststream_listed(offer),
            _ => a2dp::sbc_listed(offer),
        }
    }

    /// SBC and SBC XQ: 44.1 kHz when preferred, else 48 kHz. FastStream:
    /// 44.1 or 48 kHz as the sink lists them.
    fn pick_rate(&self, offer: &Offer, preferred: u32, _quality: Quality) -> u32 {
        match self.0 {
            CodecKind::FastStream => a2dp::faststream_pick_rate(offer, preferred),
            _ if preferred != 44100 => 48000,
            _ => preferred,
        }
    }

    fn configure(&self, offer: &Offer, setup: &Setup) -> Result<ConfigRequest, ConfigError> {
        match self.0 {
            CodecKind::FastStream => a2dp::faststream_configure(offer, setup),
            kind => a2dp::sbc_configure(kind, offer, setup),
        }
    }

    /// SBC XQ refused (by a device that lists dual channel but does not
    /// take it): plain SBC, with the same rates, channels and bits
    fn on_refusal(&self, _refusal: Refusal, _asks: Asks) -> Retry {
        match self.0 {
            CodecKind::SbcXq => Retry::FallBackTo(CodecKind::Sbc),
            _ => Retry::No,
        }
    }
}

impl SbcFamily {
    fn is_sbc(&self) -> bool {
        self.0 != CodecKind::FastStream
    }
}

impl Codec for SbcFamily {
    fn create(&self, config: &EncoderConfig) -> Result<Box<dyn Encoder>, EncoderError> {
        Ok(match self.0 {
            CodecKind::SbcXq => Box::new(SbcEncoder::new_xq(config)?),
            CodecKind::FastStream => Box::new(FastStreamEncoder::new(config)?),
            _ => Box::new(SbcEncoder::new(config)?),
        })
    }

    /// SBC and SBC XQ: the frame setup of the SET_CONFIGURATION (what the
    /// sink does not list falls back to the default, said in the notes) and
    /// the bitpool the profile asks for
    fn peer(&self, inputs: &PeerInputs<'_>, peer: &mut PeerParams) -> Vec<String> {
        let (offer, ask) = (inputs.offer, inputs.ask);
        if !self.is_sbc() {
            return Vec::new();
        }
        let (params, notes) = a2dp::params(self.0, offer, ask.sbc);
        peer.set(SbcPeer {
            min_bitpool: a2dp::min_bitpool_listed(offer),
            max_bitpool: a2dp::max_bitpool_listed(offer),
            bitpool: if self.0 == CodecKind::SbcXq { ask.sbcxq_bitpool } else { ask.sbc_bitpool },
            params,
            unlisted: inputs.unlisted,
        });
        notes
    }

    /// SBC and SBC XQ's adaptive bitpool: only when the profile asks for
    /// that codec itself with ABR on. A profile's ABR was LDAC's and LHDC
    /// V5's: Auto, or a fallback from LDAC, landing on SBC keeps the fixed
    /// bitpool. FastStream has none.
    fn stream_abr(&self, ask: &StreamAsk, _asks: Asks) -> bool {
        self.is_sbc() && ask.abr && ask.named
    }

    fn sink_max_listed(&self, peer: &PeerParams) -> bool {
        self.is_sbc() && peer.get::<SbcPeer>().max_bitpool >= 2
    }

    /// Above every codec's cap; the sink's minimum still applies
    fn ignore_sink_max(&self, peer: &mut PeerParams) {
        if self.is_sbc() {
            let max = &mut peer.family_mut::<SbcPeer>().max_bitpool;
            if *max >= 2 {
                *max = u8::MAX;
            }
        }
    }

    /// SBC: bitpool 35 (229 / 249 kbps), 29 when low (196 / 213 kbps),
    /// joint stereo; the sink's range still applies
    fn apply_budget(&self, level: BudgetLevel, config: &mut EncoderConfig) {
        if self.0 == CodecKind::Sbc {
            config.peer.family_mut::<SbcPeer>().bitpool = match level {
                BudgetLevel::Modest => 35,
                BudgetLevel::Low => 29,
            };
        }
    }

    /// SBC and SBC XQ: the bitpool, from the sink's smallest up to the
    /// codec's largest within the sink's
    fn rate_steps(&self, c: &EncoderConfig) -> Option<RateSteps> {
        if !self.is_sbc() {
            return None;
        }
        let p: SbcPeer = c.peer.get();
        let cap = max_bitpool(self.0, c.sample_rate, p.unlisted);
        let hi = match p.max_bitpool {
            0 => cap,
            m => m.min(cap),
        };
        let lo = p.min_bitpool.max(2).min(hi);
        Some(RateSteps::Bitpool(lo..=hi))
    }
}
