//! The encoder contract of BlueCaster's codecs, shared by every codec
//! family crate (codec-sbc, codec-aac, ...) and by crate codec, the
//! registry that builds them.
//!
//! - [`Encoder`]: what the encode thread drives. One call encodes
//!   [`Encoder::pcm_frames_per_encode`] PCM frames.
//! - [`EncoderConfig`] with [`PeerParams`] (each codec family's own part,
//!   [`FamilyPeer`], and what every codec shares), [`Pcm`] /
//!   [`PcmFormat`], [`Encoded`], [`EncoderDetails`] and [`EncoderError`].
//! - [`abr`]: the stall memory that more than one codec's adaptive bit rate
//!   uses.
//! - [`packet`]: [`PacketRules`], how a codec's output goes into A2DP media
//!   packets (each family implements its own; [`Encoder::packet_rules`]).
//! - [`Codec`]: a codec's descriptor, its negotiation ([`Negotiate`]) and
//!   its encoder; each family implements it, crate codec hands them out.
//!
//! Nothing codec-specific may be added here: no encoder, no C library, no
//! unsafe code, no table or rule of one codec, no field of one codec in
//! [`PeerParams`] (it goes into that family's [`FamilyPeer`] struct). A
//! helper that only one codec uses lives in that codec's crate.

#![forbid(unsafe_code)]

pub mod abr;
pub mod packet;

use std::any::Any;

pub use a2dp_caps::caps::Asks;
use a2dp_caps::sbc;
pub use a2dp_caps::{
    Accept, CodecKind, CodecOptions, Listed, Negotiate, Offer, OptionDef, OptionKind, OptionValue, Quality, Refusal,
    Retry, Setup, SinkFormat, StreamAsk, UiBars, UiCard, UiQuality,
};
pub use packet::{PacketLayout, PacketRules, PacketState, PayloadLimits};

/// Sample format an encoder takes (interleaved)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PcmFormat {
    /// 16-bit signed
    I16,
    /// 32-bit signed, MSB-aligned (24-bit codecs use the top 24 bits)
    I32,
}

impl PcmFormat {
    pub fn bytes(self) -> usize {
        match self {
            PcmFormat::I16 => 2,
            PcmFormat::I32 => 4,
        }
    }
}

/// Interleaved PCM handed to [`Encoder::encode`]
#[derive(Debug, Clone, Copy)]
pub enum Pcm<'a> {
    I16(&'a [i16]),
    I32(&'a [i32]),
}

impl Pcm<'_> {
    pub fn samples(&self) -> usize {
        match self {
            Pcm::I16(s) => s.len(),
            Pcm::I32(s) => s.len(),
        }
    }
}

/// One codec family's part of [`PeerParams`]: a plain struct in the
/// family's crate with what the device lists or allows for that codec
/// (`codec_sbc::SbcPeer`, ...). Every `Clone + PartialEq + Default` type
/// is one; the family reads its own at encoder creation, never per packet.
pub trait FamilyPeer: Any + std::fmt::Debug + Send + Sync {
    fn clone_box(&self) -> Box<dyn FamilyPeer>;
    /// The same type with the same values
    fn same_as(&self, other: &dyn FamilyPeer) -> bool;
    /// All of it as when the device says nothing
    fn is_default(&self) -> bool;
}

impl<T: Any + std::fmt::Debug + Clone + PartialEq + Default + Send + Sync> FamilyPeer for T {
    fn clone_box(&self) -> Box<dyn FamilyPeer> {
        Box::new(self.clone())
    }

    fn same_as(&self, other: &dyn FamilyPeer) -> bool {
        (other as &dyn Any).downcast_ref::<T>() == Some(self)
    }

    fn is_default(&self) -> bool {
        *self == T::default()
    }
}

/// The family part of [`PeerParams`], if any. Compared as the one flat
/// struct it replaced was: a part all at its defaults equals none.
#[derive(Default)]
struct FamilySlot(Option<Box<dyn FamilyPeer>>);

impl Clone for FamilySlot {
    fn clone(&self) -> Self {
        FamilySlot(self.0.as_ref().map(|f| f.clone_box()))
    }
}

impl PartialEq for FamilySlot {
    fn eq(&self, other: &Self) -> bool {
        match (self.0.as_deref(), other.0.as_deref()) {
            (None, None) => true,
            (Some(f), None) | (None, Some(f)) => f.is_default(),
            (Some(a), Some(b)) => a.same_as(b) || (a.is_default() && b.is_default()),
        }
    }
}

impl Eq for FamilySlot {}

impl std::fmt::Debug for FamilySlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            Some(p) => p.fmt(f),
            None => f.write_str("none"),
        }
    }
}

/// What the remote's capabilities add to the encoder setup: the stream's
/// codec family's own part ([`FamilyPeer`], filled by [`Codec::peer`]) and
/// what every codec shares. Built when a stream is set up or reconfigured;
/// an encoder reads it in its constructor, never per packet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeerParams {
    family: FamilySlot,
    /// What the sink lists for codecs beyond the stream's own, as one
    /// number to compare (crate codec's `RemoteCaps::listed_key`): a
    /// reconnect sets the encoder up again when it changed, as when one
    /// flat setup held every codec's fields
    pub listed_key: u64,
    /// The most bytes one radio packet of the link takes, L2CAP and RTP
    /// headers included, for a codec that keeps each frame within one
    /// ([`Codec::fits_radio_packet`]; 0: no limit)
    pub radio_packet: u16,
    /// A stream timed by the link's clock ([`Codec::timed_by_link_clock`]):
    /// the piconet clock in µs and when it was read (None: no reading, the
    /// encoder is unavailable)
    pub link_clock: Option<(u32, std::time::Instant)>,
}

impl PeerParams {
    /// A setup with `family`'s part and nothing shared yet
    pub fn with<T: FamilyPeer>(family: T) -> PeerParams {
        let mut p = PeerParams::default();
        p.set(family);
        p
    }

    /// The family part, or its defaults when there is none of type `T`
    pub fn get<T: FamilyPeer + Clone + Default>(&self) -> T {
        self.family::<T>().cloned().unwrap_or_default()
    }

    /// The family part, if it is one of type `T`
    pub fn family<T: FamilyPeer>(&self) -> Option<&T> {
        self.family.0.as_deref().and_then(|f| (f as &dyn Any).downcast_ref::<T>())
    }

    /// The family part of type `T` to change, put in at its defaults when
    /// there is none of that type
    pub fn family_mut<T: FamilyPeer + Default>(&mut self) -> &mut T {
        if self.family::<T>().is_none() {
            self.set(T::default());
        }
        let f = self.family.0.as_deref_mut().expect("just set");
        (f as &mut dyn Any).downcast_mut::<T>().expect("just set")
    }

    /// Replaces the family part
    pub fn set<T: FamilyPeer>(&mut self, family: T) {
        self.family.0 = Some(Box::new(family));
    }
}

/// Encoder setup, fixed for a stream. Not `Copy`: [`PeerParams`] holds
/// its family's part in a box. Cloned when a stream is set up or
/// reconfigured, never per packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncoderConfig {
    pub sample_rate: u32,
    /// 1 or 2
    pub channels: u32,
    pub quality: Quality,
    /// Media payload size per packet, RTP header excluded (the stream's MTU
    /// after the media packet size limit)
    pub mtu: u16,
    /// 16 or 24: LDAC, aptX HD, LHDC V5 and SSC take 24-bit PCM (as I32)
    pub bits_per_sample: u8,
    /// Adaptive bit rate (LDAC, LHDC V5, SSC, SBC and SBC XQ: the bitpool)
    pub abr: bool,
    pub peer: PeerParams,
}

/// What an encoder runs with besides its bit rate (Diagnostics)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EncoderDetails {
    /// Bytes of every codec frame, when they all have the same length
    /// (SBC under ABR: of the frames encoded now)
    pub frame_bytes: Option<u32>,
    /// SBC, SBC XQ and FastStream: the frame setup, with the bitpool the
    /// encoder uses
    pub sbc: Option<sbc::SbcConfig>,
    /// SBC, SBC XQ under ABR: the range the bitpool moves in (floor,
    /// ceiling)
    pub sbc_abr: Option<(u8, u8)>,
}

/// One [`Encoder::encode`] call's output
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Encoded {
    /// Bytes written to the output
    pub bytes: usize,
    /// Codec frames in them (counted in the media payload header; 0 while an
    /// encoder that buffers input has nothing to emit)
    pub frames: u32,
}

#[derive(Debug, thiserror::Error)]
pub enum EncoderError {
    #[error("{0} is not built into this version")]
    NotAvailable(CodecKind),
    #[error("{codec}: unsupported configuration: {what}")]
    Unsupported { codec: CodecKind, what: String },
    #[error("{codec}: encoder initialization failed: {what}")]
    Init { codec: CodecKind, what: String },
    #[error("{codec}: encoding failed: {what}")]
    Encode { codec: CodecKind, what: String },
    #[error("output buffer too small ({have} < {need} bytes)")]
    OutputTooSmall { have: usize, need: usize },
    #[error("expected {expected} samples, got {got}")]
    InputLength { expected: usize, got: usize },
}

/// An A2DP encoder. Created per stream, used on the encode thread only.
/// `encode` must not allocate.
pub trait Encoder: Send {
    fn kind(&self) -> CodecKind;

    /// Sample format of the input
    fn pcm_format(&self) -> PcmFormat;

    /// PCM frames (samples per channel) one `encode` call consumes
    fn pcm_frames_per_encode(&self) -> usize;

    /// PCM frames one codec frame of [`Encoded::frames`] stands for. The
    /// RTP timestamp advances by this per frame sent, so it stays exact
    /// when an encoder buffers input (LDAC).
    fn pcm_frames_per_codec_frame(&self) -> usize {
        self.pcm_frames_per_encode()
    }

    /// Largest output of one `encode` call, for sizing the buffer
    fn max_output_bytes(&self) -> usize;

    /// How this codec's output goes into media packets; called once per
    /// stream, before the first packet
    fn packet_rules(&self) -> Box<dyn PacketRules>;

    /// Encodes `pcm_frames_per_encode() * channels` samples into `out`
    fn encode(&mut self, pcm: Pcm<'_>, out: &mut [u8]) -> Result<Encoded, EncoderError>;

    /// Current bit rate in kbps
    fn bitrate_kbps(&self) -> u32;

    /// The device's maximum bit rate lowered the fixed bit rate the quality
    /// mode asked for (LHDC V5 only; never under ABR)
    fn bitrate_capped(&self) -> bool {
        false
    }

    /// The packets are timed by the link's clock (aptX Adaptive
    /// source-timed): the encode thread then hands each reading of it to
    /// [`Encoder::link_clock`]
    fn wants_link_clock(&self) -> bool {
        false
    }

    /// A later reading of the link's clock than
    /// [`PeerParams::link_clock`]: its µs and when it was read
    fn link_clock(&mut self, _reading: (u32, std::time::Instant)) {}

    /// Adaptive bit rate step with the send queue depth (packets waiting);
    /// called by the encode thread when [`EncoderConfig::abr`] is set
    fn abr_adjust(&mut self, _queue_depth: u32) {}

    /// Adaptive bit rate is running: asked for and set up (LDAC keeps a
    /// fixed quality when its ABR module fails to start)
    fn abr_active(&self) -> bool {
        false
    }

    /// The encoder wants [`Encoder::abr_adjust`] with the
    /// queue depth although ABR is off (LHDC V5's queue guard under low
    /// latency). The encode thread then calls it as under ABR; the stream
    /// info still says ABR off.
    fn queue_guard_active(&self) -> bool {
        false
    }

    /// Puts ABR back to where a stream starts (after a reconnect: what the
    /// old link's queue made it do says nothing about the new one)
    fn abr_reset(&mut self) {}

    /// The link carries less for a while: the lowest bit rate while `on`,
    /// the one configured again after. False when the encoder has none to
    /// go down to (or ABR does it already).
    fn reduce(&mut self, _on: bool) -> bool {
        false
    }

    /// The setup for Diagnostics; nothing beyond the bit rate by default
    fn details(&self) -> EncoderDetails {
        EncoderDetails::default()
    }
}

/// How tight a further headphone's share of the radio is (more
/// headphones): each codec takes its own bit rate for it
/// ([`Codec::apply_budget`])
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetLevel {
    Modest,
    /// After sustained drops
    Low,
}

/// How much of a classic link's radio time a stream takes
/// ([`Codec::radio_load`])
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RadioLoad {
    /// Nothing the link has to be ready for
    #[default]
    Light,
    /// Much of it, in the codec's low latency mode
    LowLatency,
    /// Most of it, all the time: at 200 full 2-DH5 packets a second, three
    /// quarters of the slots before anything is sent again
    Full,
}

/// What a bit rate test can step for a stream ([`Codec::rate_steps`])
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RateSteps {
    /// A set bit rate in kbps within `range` (codec::dev's rate of the
    /// codec); `marks` are the rates a plan offers besides the packet-size
    /// boundaries
    Kbps { range: std::ops::RangeInclusive<u32>, marks: &'static [u32] },
    /// The codec's fixed quality modes: (kbps, quality), lowest first
    Qualities(&'static [(u32, Quality)]),
    /// The bitpool within the range (the packet-size boundaries come from
    /// the packetizer)
    Bitpool(std::ops::RangeInclusive<u8>),
}

/// What a codec's part of [`PeerParams`] is built from ([`Codec::peer`])
#[derive(Debug, Clone, Copy)]
pub struct PeerInputs<'a> {
    /// The sink's offer the codec reads ([`Offer::none`] when it made none)
    pub offer: &'a Offer,
    pub ask: &'a StreamAsk<'a>,
    /// Input channels of the stream
    pub channels: u32,
    /// The optional features of the configuration
    pub asks: Asks,
    /// The codec's settings are not held to what the sink lists
    /// (`RemoteCaps::is_unlisted`)
    pub unlisted: bool,
}

/// A codec's descriptor: how it negotiates ([`Negotiate`]), sets up and
/// builds its encoder. One static per codec in its family's crate; crate
/// codec's registry hands it out by kind. Called when a stream is set up,
/// never per packet.
pub trait Codec: Negotiate {
    /// The encoder for a stream set up as `config`
    fn create(&self, config: &EncoderConfig) -> Result<Box<dyn Encoder>, EncoderError>;

    /// Fills the codec's own fields of `peer` (the others are set) from
    /// `inputs`, as the SET_CONFIGURATION took them. Returns notes on a
    /// setting the sink does not list (English, for the log).
    fn peer(&self, _inputs: &PeerInputs<'_>, _peer: &mut PeerParams) -> Vec<String> {
        Vec::new()
    }

    /// Developer mode: the encoder goes by the quality, not by the largest
    /// bit rate (or bitpool) the sink lists in `peer`; the SET_CONFIGURATION
    /// still echoes the sink's (issue #237). Nothing by default.
    fn ignore_sink_max(&self, _peer: &mut PeerParams) {}

    /// The stream set up with `peer` is timed by the link's clock (aptX
    /// Adaptive source-timed): its encoder starts from a reading of it,
    /// [`PeerParams::link_clock`], and a reconnect sets it up anew
    fn timed_by_link_clock(&self, _peer: &PeerParams) -> bool {
        false
    }

    /// Each frame should fit one radio packet: the encoder keeps to
    /// [`PeerParams::radio_packet`]
    fn fits_radio_packet(&self) -> bool {
        false
    }

    /// The stream's adaptive bit rate, by the profile (`ask`) and the
    /// configuration's `asks`: by default the profile's switch where the
    /// encoder has one ([`Negotiate::abr_capable`])
    fn stream_abr(&self, ask: &StreamAsk, _asks: Asks) -> bool {
        ask.abr && self.abr_capable()
    }

    /// `peer` has a largest bit rate (or bitpool) the sink lists, which
    /// developer mode may ignore
    fn sink_max_listed(&self, _peer: &PeerParams) -> bool {
        false
    }

    /// The bit rate of a further headphone's stream within `level`
    /// (more headphones): nothing by default
    fn apply_budget(&self, _level: BudgetLevel, _config: &mut EncoderConfig) {}

    /// What the encoder's low latency mode is called when it runs in one
    /// that wants packets to wait less in the send queue (English, for the
    /// log); None when it does not
    fn low_latency(&self, _peer: &PeerParams) -> Option<&'static str> {
        None
    }

    /// How much of the radio time a stream set up as `config` takes, with its
    /// encoder at `kbps`: the core has the stack get the link ready for a
    /// heavy one before it starts
    fn radio_load(&self, _config: &EncoderConfig, _kbps: u32) -> RadioLoad {
        RadioLoad::Light
    }

    /// What a bit rate test can step for a stream set up as `config`; None
    /// when nothing
    fn rate_steps(&self, _config: &EncoderConfig) -> Option<RateSteps> {
        None
    }

    /// Codec frames in one packet at a set bit rate of `kbps`, when that
    /// varies with the rate and the encoder's details do not say it (LHDC
    /// V5's frames vary in length)
    fn frames_per_packet_at(&self, _config: &EncoderConfig, _kbps: u32) -> Option<u32> {
        None
    }
}
