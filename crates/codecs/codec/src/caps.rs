//! What a device offers ([`RemoteCaps`]): the remote's capabilities as
//! read from its stream endpoints, the configuration sent with
//! SET_CONFIGURATION, the local stream endpoints and the codec choice
//! ([`choose_in`]). The types and codec facts of the negotiation are
//! a2dp-caps's (`a2dp_caps::caps`, re-exported here).
//!
//! Vendor codec information here is what BTstack calls the media codec
//! information: vendor ID (4 bytes LE), codec ID (2 bytes LE), then the
//! codec-specific bytes. The values follow v1 (btstack_transport.cpp), which
//! follows Android and PipeWire.

pub use a2dp_caps::caps::*;
use a2dp_caps::sbc;

use crate::{Accept, AutoOrder, CodecKind, Offer, Setup, negotiation};

/// The log target of the negotiation's lines, as before they moved here
const LOG_TARGET: &str = "a2dp_caps::caps";

/// The local SBC SEP's largest bitpool
#[cfg(test)]
const SBC_MAX_BITPOOL: u8 = 53;

pub use codec_aac::a2dp::{AAC_MAX_BITRATE, usable as aac_usable};
pub use codec_sbc::a2dp::{SBC_XQ_MIN_MAX_BITPOOL, allows_xq as sbc_allows_xq, xq_refusal as sbc_xq_refusal};

/// The endpoints of the built-in codecs, in v1's order (endpoint slots)
pub fn local_endpoints() -> Vec<LocalEndpoint> {
    let mut eps = Vec::new();
    if CodecKind::Ldac.available() {
        eps.extend(negotiation(CodecKind::Ldac).local_endpoint());
    }
    if CodecKind::AptxHd.available() {
        for kind in [CodecKind::AptxHd, CodecKind::Aptx, CodecKind::AptxLl] {
            eps.extend(negotiation(kind).local_endpoint());
        }
    }
    eps.extend(negotiation(CodecKind::Sbc).local_endpoint());
    if CodecKind::Aac.available() {
        eps.extend(negotiation(CodecKind::Aac).local_endpoint());
    }
    if CodecKind::LhdcV5.available() {
        eps.extend(negotiation(CodecKind::LhdcV5).local_endpoint());
    }
    eps.extend(negotiation(CodecKind::FastStream).local_endpoint());
    for kind in [CodecKind::Opus, CodecKind::Opus05] {
        if kind.available() {
            eps.extend(negotiation(kind).local_endpoint());
        }
    }
    if CodecKind::AptxAdaptive.available() {
        eps.extend(negotiation(CodecKind::AptxAdaptive).local_endpoint());
    }
    if CodecKind::Ssc.available() {
        eps.extend(negotiation(CodecKind::Ssc).local_endpoint());
    }
    eps
}

/// The A2DP sink tool's endpoints: what a source may configure for each
/// of [`SINK_CODECS`] built in. `config` is empty: a sink endpoint takes
/// the source's configuration.
pub fn sink_endpoints() -> Vec<LocalEndpoint> {
    SINK_CODECS.into_iter().filter(|k| k.available()).filter_map(|k| negotiation(k).sink_endpoint()).collect()
}

/// What the remote reported during capability discovery
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteCaps {
    /// Company IDs of the vendor codecs listed, each once, whether this
    /// app sends the codec or not (a maker's own codec tells its earbuds
    /// apart when their Device ID does not)
    pub vendor_codec_ids: Vec<u32>,
    /// SEP discovery: audio sink SEPs, and how many of them were in use (a
    /// codec streaming to another device is missing from the above)
    pub audio_sinks: u8,
    pub audio_sinks_in_use: u8,
    /// Vendor SEPs of a known codec that were not taken
    /// ([`VendorCapability::Ignored`]): what [`Self::forcing`] asks first
    pub ignored: Vec<(CodecKind, RemoteSep)>,
    /// Each codec's offer, held by the codec that reads it (SBC XQ reads
    /// SBC's), in [`CodecKind::ALL`]'s order
    offers: Vec<(CodecKind, Offer)>,
    /// Every codec a capability was recognised as, taken or not, built in
    /// or not ([`Self::aptx_adaptive`])
    recognised: Vec<CodecKind>,
    /// The codecs whose settings are not held to what the sink lists
    /// ([`Self::unlisted`])
    unlisted: Vec<CodecKind>,
}

impl RemoteCaps {
    pub fn has(&self, kind: CodecKind) -> bool {
        self.sep(kind).is_some()
    }

    pub fn sep(&self, kind: CodecKind) -> Option<RemoteSep> {
        self.offer(kind).filter(|o| negotiation(kind).usable(o)).map(|o| RemoteSep { seid: o.seid })
    }

    /// A codec capability of SEP `seid` as the stack hands it up: its
    /// AVDTP media codec type and codec information. SBC and AAC are read
    /// as such (too short: capabilities not known); every other type as a
    /// vendor codec, as BTstack reports them.
    pub fn add_raw(&mut self, seid: u8, codec_type: u8, info: &[u8]) -> Option<VendorCapability> {
        match codec_type {
            CODEC_TYPE_SBC => {
                self.take(CodecKind::Sbc, seid, info);
                None
            }
            CODEC_TYPE_AAC => {
                self.take(CodecKind::Aac, seid, info);
                None
            }
            _ => Some(self.add_vendor(seid, info)),
        }
    }

    /// An SBC SEP whose capabilities are not known (no SBC XQ)
    pub fn add_sbc(&mut self, seid: u8) {
        self.take(CodecKind::Sbc, seid, &[]);
    }

    /// An SBC SEP with its capabilities. With several, the first that
    /// allows SBC XQ wins, else the last.
    pub fn add_sbc_caps(&mut self, seid: u8, caps: SbcCapabilities) {
        self.take(CodecKind::Sbc, seid, &caps.info());
    }

    /// The SBC SEP's capabilities, when reported (SBC XQ needs them)
    pub fn sbc_caps(&self) -> Option<SbcCapabilities> {
        self.offer(CodecKind::Sbc).and_then(codec_sbc::a2dp::sbc_caps)
    }

    /// SBC / SBC XQ settings not held to what the sink lists
    /// ([`Self::unlisted`]): SBC XQ's bitpool then goes up to SBC's 53
    pub fn sbc_unlisted(&self) -> bool {
        self.is_unlisted(CodecKind::Sbc)
    }

    /// `kind`'s settings, or those of a codec on the same offer, are not
    /// held to what the sink lists
    pub fn is_unlisted(&self, kind: CodecKind) -> bool {
        self.unlisted.iter().any(|k| k.shares_endpoint_of() == kind.shares_endpoint_of())
    }

    /// What the sink lists that one flat encoder setup held for every codec
    /// (`PeerParams::listed_key`): LHDC V5's bit rate limits, the SBC
    /// bitpool range and SBC's unlisted settings, as one number to compare.
    /// With `ignore_sink_max` (developer mode) without the maximums, as the
    /// encoders get them.
    pub fn listed_key(&self, ignore_sink_max: bool) -> u64 {
        let mut limits = self.lhdcv5_bitrate_limits();
        let mut max = self.sbc_max_bitpool();
        if ignore_sink_max {
            limits &= !0x30;
            if max >= 2 {
                max = u8::MAX;
            }
        }
        u64::from(limits)
            | u64::from(self.sbc_min_bitpool()) << 8
            | u64::from(max) << 16
            | u64::from(self.sbc_unlisted()) << 24
    }

    /// The sink's largest SBC bitpool (0 = not known)
    pub fn sbc_max_bitpool(&self) -> u8 {
        codec_sbc::a2dp::max_bitpool_listed(self.offer_or_none(CodecKind::Sbc))
    }

    /// The sink's smallest SBC bitpool (0 = not known)
    pub fn sbc_min_bitpool(&self) -> u8 {
        codec_sbc::a2dp::min_bitpool_listed(self.offer_or_none(CodecKind::Sbc))
    }

    /// The bitpool range of an SBC / SBC XQ SET_CONFIGURATION: up to `cap`
    /// within the sink's range (as PipeWire's select_config); 2..cap when
    /// the sink's capabilities are not known
    pub fn sbc_bitpool_range(&self, cap: u8) -> (u8, u8) {
        codec_sbc::a2dp::bitpool_range(self.offer_or_none(CodecKind::Sbc), cap)
    }

    /// The SBC setup of a `kind` stream (SBC or SBC XQ) from what the
    /// profile asks for: a value the sink does not list falls back to the
    /// default (the SET_CONFIGURATION would be refused), said in the notes
    /// returned (English, for the log). Unknown capabilities take every
    /// value. SBC XQ has no channel mode of its own choice (dual channel);
    /// plain SBC no dual channel (that is SBC XQ, issue #86).
    pub fn sbc_params(&self, kind: CodecKind, wanted: sbc::SbcParams) -> (sbc::SbcParams, Vec<String>) {
        codec_sbc::a2dp::params(kind, self.offer_or_none(CodecKind::Sbc), wanted)
    }

    /// An AAC SEP whose capabilities are not known
    pub fn add_aac(&mut self, seid: u8) {
        self.take(CodecKind::Aac, seid, &[]);
    }

    /// An AAC SEP with its capabilities. With several, the first usable one
    /// wins, else the last.
    pub fn add_aac_caps(&mut self, seid: u8, caps: AacCapabilities) {
        self.take(CodecKind::Aac, seid, &caps.info());
    }

    /// The AAC SEP's capabilities, when reported
    pub fn aac_caps(&self) -> Option<AacCapabilities> {
        self.offer(CodecKind::Aac).and_then(codec_aac::a2dp::caps)
    }

    /// The largest AAC bit rate of the configuration: the sink's when it
    /// gives one below [`AAC_MAX_BITRATE`] (as PipeWire's select_config)
    pub fn aac_max_bitrate(&self) -> u32 {
        codec_aac::a2dp::max_bitrate(self.offer_or_none(CodecKind::Aac))
    }

    /// The sink lists variable bit rate AAC
    pub fn aac_vbr(&self) -> bool {
        codec_aac::a2dp::vbr(self.offer_or_none(CodecKind::Aac))
    }

    /// Capture rate for AAC: 44.1 or 48 kHz as the sink lists them,
    /// preferring 44.1k for `wanted` 44.1k, else 48k
    pub fn pick_aac_sample_rate(&self, wanted: u32) -> u32 {
        negotiation(CodecKind::Aac).pick_rate(self.offer_or_none(CodecKind::Aac), wanted, crate::Quality::High)
    }

    /// A vendor codec capability (media codec information) of SEP `seid`
    pub fn add_vendor(&mut self, seid: u8, info: &[u8]) -> VendorCapability {
        if let Some((vid, _)) = read_vendor(info)
            && !self.vendor_codec_ids.contains(&vid)
        {
            self.vendor_codec_ids.push(vid);
        }
        let taken = self.take_vendor(seid, info);
        if let VendorCapability::Ignored(kind, _) = taken {
            self.ignored.push((kind, RemoteSep { seid }));
        }
        taken
    }

    fn take_vendor(&mut self, seid: u8, info: &[u8]) -> VendorCapability {
        let Some((vid, cid)) = read_vendor(info) else {
            return VendorCapability::TooShort;
        };
        match CodecKind::from_vendor_ids(vid, cid) {
            Some(kind) => self.take(kind, seid, info),
            _ => VendorCapability::Unknown { vendor_id: vid, codec_id: cid },
        }
    }

    /// A capability of `kind`'s codec, as its family takes it
    fn take(&mut self, kind: CodecKind, seid: u8, info: &[u8]) -> VendorCapability {
        if !self.recognised.contains(&kind) {
            self.recognised.push(kind);
        }
        let offer = Offer { seid, info: info.to_vec() };
        match negotiation(kind).accept(&offer) {
            Accept::Taken => {
                self.hold(kind, offer);
                VendorCapability::Taken(kind)
            }
            Accept::Ignored(why) => VendorCapability::Ignored(kind, why),
            Accept::NotBuilt => VendorCapability::AptxAdaptive,
        }
    }

    /// `offer` of `kind`'s codec taken: kept when none is held, else when
    /// the family prefers it to the one held
    fn hold(&mut self, kind: CodecKind, offer: Offer) {
        let place = |k: CodecKind| CodecKind::ALL.iter().position(|&a| a == k);
        match self.offers.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, held)) => {
                if negotiation(kind).prefer(held, &offer) {
                    *held = offer;
                }
            }
            None => {
                let at = self.offers.iter().position(|&(k, _)| place(k) > place(kind)).unwrap_or(self.offers.len());
                self.offers.insert(at, (kind, offer));
            }
        }
    }

    /// The offer `kind` reads (SBC XQ: SBC's), whether the codec can stream
    /// to it or not
    pub fn offer(&self, kind: CodecKind) -> Option<&Offer> {
        let kind = kind.shares_endpoint_of();
        self.offers.iter().find(|(k, _)| *k == kind).map(|(_, o)| o)
    }

    fn offer_mut(&mut self, kind: CodecKind) -> Option<&mut Offer> {
        let kind = kind.shares_endpoint_of();
        self.offers.iter_mut().find(|(k, _)| *k == kind).map(|(_, o)| o)
    }

    /// aptX Adaptive offered, usable or not, built in or not (for messages)
    pub fn aptx_adaptive(&self) -> bool {
        self.recognised.contains(&CodecKind::AptxAdaptive)
    }

    /// The device offered `kind`'s codec on a SEP, whether the codec can
    /// stream to it or not
    pub fn offered(&self, kind: CodecKind) -> bool {
        self.offer(kind).is_some()
    }

    /// The SEP of `kind`'s offer, whether usable or not
    fn held(&self, kind: CodecKind) -> Option<RemoteSep> {
        self.offer(kind).map(|o| RemoteSep { seid: o.seid })
    }

    /// The offer `kind`'s family reads (SBC XQ: SBC's): [`Offer::none`]
    /// when there is none
    pub fn offer_or_none(&self, kind: CodecKind) -> &Offer {
        self.offer(kind).unwrap_or(Offer::none())
    }

    pub fn lhdcv5_rates(&self) -> u8 {
        codec_lhdcv5::a2dp::rates(self.offer_or_none(CodecKind::LhdcV5))
    }

    pub fn lhdcv5_24bit(&self) -> bool {
        codec_lhdcv5::a2dp::lists_24bit(self.offer_or_none(CodecKind::LhdcV5))
    }

    pub fn lhdcv5_bitrate_limits(&self) -> u8 {
        codec_lhdcv5::a2dp::bitrate_limits(self.offer_or_none(CodecKind::LhdcV5))
    }

    /// The sink lists LHDC V5 low latency (P9[6])
    pub fn lhdcv5_lists_low_latency(&self) -> bool {
        codec_lhdcv5::a2dp::lists_low_latency(self.offer_or_none(CodecKind::LhdcV5))
    }

    /// LHDC V5 low latency goes into the configuration: asked for and
    /// listed by the sink
    pub fn lhdcv5_low_latency(&self, asks: Asks) -> bool {
        codec_lhdcv5::a2dp::low_latency(self.offer_or_none(CodecKind::LhdcV5), asks)
    }

    /// The sample rates the sink lists for `kind`, lowest first, as the
    /// codec settings offer them (issue #86); empty when it said none.
    /// aptX Adaptive lists 96 kHz only when the sink can take it
    /// ([`Self::aptxad_96k`]); Opus and Opus 05 are 48 kHz.
    pub fn listed_sample_rates(&self, kind: CodecKind) -> Vec<u32> {
        match kind {
            _ if !self.has(kind) => Vec::new(),
            k => negotiation(k).listed(self.offer_or_none(k)).rates,
        }
    }

    /// The rate `kind` streams at to match the PC's `source` rate, from
    /// those the sink lists (developer mode's match_source): see
    /// [`nearest_rate`]
    pub fn match_sample_rate(&self, kind: CodecKind, source: u32) -> u32 {
        nearest_rate(&self.listed_sample_rates(kind), source)
    }

    /// The bit depths the sink lists for `kind` (LHDC V5, and SSC by its
    /// modes: 16-bit at 44.1 / 48 kHz, 24-bit at 48 / 96 kHz; empty for the
    /// others: no choice, or the sink does not say)
    pub fn listed_bit_depths(&self, kind: CodecKind) -> Vec<u32> {
        if !self.has(kind) {
            return Vec::new();
        }
        negotiation(kind).listed(self.offer_or_none(kind)).depths
    }

    /// The largest bit rate (bps) the sink lists for `kind`: AAC's bit rate
    /// field, LHDC V5's maximum (400 / 500 / 900 kbps); 0 when it gives none
    pub fn listed_max_bitrate(&self, kind: CodecKind) -> u32 {
        match kind {
            _ if !self.has(kind) => 0,
            k => negotiation(k).listed(self.offer_or_none(k)).max_bitrate,
        }
    }

    /// SSC: the mode flag of a stream at `sample_rate` and `bits_per_sample`
    /// (16-bit at 44.1 / 48 kHz, 24-bit HiFi at 48 kHz, 24-bit UHQ at 96
    /// kHz); None when the sink does not list that mode
    pub fn ssc_mode(&self, sample_rate: u32, bits_per_sample: u8) -> Option<u8> {
        codec_ssc::a2dp::mode(self.offer_or_none(CodecKind::Ssc), sample_rate, bits_per_sample)
    }

    /// SSC: the bit depth of a stream at `sample_rate`: 24-bit at 96 kHz,
    /// 16-bit at 44.1 kHz; at 48 kHz 24-bit (HiFi) when the sink lists it,
    /// unless 16-bit is asked for (`want_16`) and listed too
    pub fn ssc_bits(&self, sample_rate: u32, want_16: bool) -> u8 {
        codec_ssc::a2dp::bits(self.offer_or_none(CodecKind::Ssc), sample_rate, want_16)
    }

    /// SSC: the sink lists the unlimited-bit-rate flag, which the
    /// configuration then has too
    pub fn ssc_unlimited(&self) -> bool {
        codec_ssc::a2dp::unlimited(self.offer_or_none(CodecKind::Ssc))
    }

    /// Capture rate for SSC: `wanted` when the sink lists a mode at it,
    /// else 48 kHz, 44.1 kHz, 96 kHz, the first it lists
    pub fn pick_ssc_sample_rate(&self, wanted: u32) -> u32 {
        negotiation(CodecKind::Ssc).pick_rate(self.offer_or_none(CodecKind::Ssc), wanted, crate::Quality::High)
    }

    /// Opus: the frame duration (ms) and the channels on the wire for
    /// `channels` of input. 20 ms when offered (the only duration Android
    /// has a bit rate for; PipeWire prefers it too), else 10 ms. Mono only
    /// for mono input to a sink that has it.
    pub fn opus_stream(&self, channels: u32) -> (u8, u8) {
        codec_opus::a2dp::opus_stream(self.offer_or_none(CodecKind::Opus), channels)
    }

    /// Opus 05: the frame duration (ms) and the channels on the wire. 10 ms
    /// when offered (PipeWire's choice), else 20 ms; stereo unless the sink
    /// takes one channel only (mono input is duplicated, as PipeWire's own
    /// opus_05 sends stereo)
    pub fn opus05_stream(&self) -> (u8, u8) {
        codec_opus::a2dp::opus05_stream(self.offer_or_none(CodecKind::Opus05))
    }

    /// Opus 05: the bit rate limit of the configuration, units of 1024 bps:
    /// the sink's limit, at most PipeWire's 312 (320 kbps)
    pub fn opus05_bitrate_units(&self) -> u16 {
        codec_opus::a2dp::opus05_bitrate_units(self.offer_or_none(CodecKind::Opus05))
    }

    /// Opus / Opus 05 encoder parameters for `kind` and `channels` of input:
    /// (frame duration in ms, channels on the wire, bit rate limit in bps
    /// or 0); zeros for other codecs
    pub fn opus_params(&self, kind: CodecKind, channels: u32) -> (u8, u8, u32) {
        codec_opus::a2dp::params(kind, self.offer_or_none(kind), channels)
    }

    /// aptX Adaptive: the sink is R2 (capability extension version 1), which
    /// decides the bitstream; else R1 (§1.3)
    pub fn aptxad_r2(&self) -> bool {
        codec_aptx_adaptive::a2dp::r2(self.offer_or_none(CodecKind::AptxAdaptive))
    }

    /// aptX Adaptive at 96 kHz: an R2 sink that lists the rate, by either
    /// of its bits as Android checks it (upstream offers 96 kHz to R2 sinks
    /// only; an R1 sink is always 48 kHz)
    pub fn aptxad_96k(&self) -> bool {
        codec_aptx_adaptive::a2dp::lists_96k(self.offer_or_none(CodecKind::AptxAdaptive))
    }

    /// Capture rate for aptX Adaptive: 96 kHz when the profile asks for it
    /// (`wanted`), the stream is high quality (96 kHz has no low latency
    /// bitstream) and the sink can take it ([`Self::aptxad_96k`]); else 48
    /// kHz, the rate every sink takes
    pub fn pick_aptxad_sample_rate(&self, wanted: u32, quality: crate::Quality) -> u32 {
        negotiation(CodecKind::AptxAdaptive).pick_rate(self.offer_or_none(CodecKind::AptxAdaptive), wanted, quality)
    }

    /// Why aptX Adaptive cannot stream at 96 kHz in `quality`; None when it
    /// can
    pub fn aptxad_no_96k(&self, quality: crate::Quality) -> Option<&'static str> {
        codec_aptx_adaptive::a2dp::no_96k(self.offer_or_none(CodecKind::AptxAdaptive), quality)
    }

    /// These capabilities with `kind`'s settings no longer held to what the
    /// sink lists (its codec card's "Show only supported options" off, issue
    /// #86): every rate and bit depth BlueCaster has for it, no largest bit
    /// rate or bitpool, SBC's whole frame setup. aptX Adaptive keeps its 96
    /// kHz to an R2 sink (an R1 bitstream has none), Opus has nothing to
    /// widen. SSC gets every mode. The sink may refuse what it did not list.
    pub fn unlisted(&self, kind: CodecKind) -> RemoteCaps {
        let mut caps = self.clone();
        if let Some(offer) = caps.offer_mut(kind) {
            negotiation(kind).widen(offer);
        }
        if !caps.unlisted.contains(&kind) {
            caps.unlisted.push(kind);
        }
        caps
    }

    /// These capabilities with `kind` usable even though the sink does not
    /// list it (a codec chosen on its card that the device does not offer,
    /// issue #86): it is taken to list what
    /// BlueCaster offers itself, and the SET_CONFIGURATION goes to the SEP
    /// that has the codec in a form BlueCaster does not use, else to any SEP
    /// (SBC's first). None without an encoder for it or a SEP to ask.
    pub fn forcing(&self, kind: CodecKind) -> Option<RemoteCaps> {
        if !kind.available() {
            return None;
        }
        if self.has(kind) {
            return Some(self.clone());
        }
        let own = self.ignored.iter().find(|(k, _)| *k == kind).map(|&(_, sep)| sep);
        let seid = own.or(self.any_sep())?.seid;
        let mut caps = self.clone();
        let info = negotiation(kind).forced(self.offer(kind))?;
        if kind.codec_type() == CODEC_TYPE_VENDOR {
            caps.add_vendor(seid, &info);
        } else {
            caps.take(kind.shares_endpoint_of(), seid, &info);
        }
        caps.has(kind).then_some(caps)
    }

    /// These capabilities without the codecs of developer mode
    /// ([`CodecKind::developer_only`]), as if the device did not offer them
    /// (issue #86: outside developer mode)
    pub fn without_developer_codecs(mut self) -> RemoteCaps {
        self.offers.retain(|(k, _)| !k.developer_only());
        self.ignored.retain(|(k, _)| !k.developer_only());
        debug_assert!(CodecKind::ALL.iter().all(|&k| !k.developer_only() || !self.has(k)));
        self
    }

    /// A SEP of the sink, whatever its codec: SBC's when it has one
    fn any_sep(&self) -> Option<RemoteSep> {
        [
            self.held(CodecKind::Sbc),
            self.held(CodecKind::Aac),
            self.held(CodecKind::Ldac),
            self.held(CodecKind::Aptx),
            self.held(CodecKind::AptxHd),
            self.held(CodecKind::AptxLl),
            self.held(CodecKind::AptxAdaptive),
            self.held(CodecKind::LhdcV5),
            self.held(CodecKind::Opus),
            self.held(CodecKind::Opus05),
            self.held(CodecKind::Ssc),
            self.held(CodecKind::FastStream),
        ]
        .into_iter()
        .flatten()
        .next()
        .or(self.ignored.first().map(|&(_, sep)| sep))
    }

    /// The best codec both sides have (Auto)
    pub fn best(&self) -> Option<CodecKind> {
        self.best_in(&AutoOrder::default())
    }

    /// The first codec in `order` both sides have
    pub fn best_in(&self, order: &AutoOrder) -> Option<CodecKind> {
        order.codecs().into_iter().find(|&k| self.usable(k))
    }

    fn usable(&self, kind: CodecKind) -> bool {
        kind.available() && self.has(kind)
    }

    /// Capture rate for the aptX family: 44.1 or 48 kHz as the remote lists
    /// them, preferring `wanted` (other rates: 48k, then 44.1k)
    pub fn pick_aptx_sample_rate(&self, kind: CodecKind, wanted: u32) -> u32 {
        match kind {
            CodecKind::Aptx | CodecKind::AptxHd | CodecKind::AptxLl => {
                negotiation(kind).pick_rate(self.offer_or_none(kind), wanted, crate::Quality::High)
            }
            _ => wanted,
        }
    }

    /// Capture rate for LDAC: `wanted` when the sink lists it, else the
    /// highest listed rate below it, else the lowest above it (88.2 / 96 kHz
    /// are optional for a sink)
    pub fn pick_ldac_sample_rate(&self, wanted: u32) -> u32 {
        negotiation(CodecKind::Ldac).pick_rate(self.offer_or_none(CodecKind::Ldac), wanted, crate::Quality::High)
    }

    /// Capture rate for FastStream: 44.1 or 48 kHz as the sink lists them,
    /// preferring `wanted` (other rates: 48k, then 44.1k)
    pub fn pick_faststream_sample_rate(&self, wanted: u32) -> u32 {
        negotiation(CodecKind::FastStream).pick_rate(
            self.offer_or_none(CodecKind::FastStream),
            wanted,
            crate::Quality::High,
        )
    }

    /// Capture rate for LHDC V5: 44.1 / 48 / 96 / 192 kHz as the remote
    /// lists them, preferring `wanted`. LHDC V5 has no 88.2 kHz: a profile
    /// an earlier version saved with it gets Auto's rate, as any rate the
    /// sink does not list (issue #86: not 96 kHz behind a "88200 Hz")
    pub fn pick_lhdcv5_sample_rate(&self, wanted: u32) -> u32 {
        negotiation(CodecKind::LhdcV5).pick_rate(self.offer_or_none(CodecKind::LhdcV5), wanted, crate::Quality::High)
    }

    /// The SET_CONFIGURATION for a stream of `kind`
    pub fn configuration(
        &self,
        kind: CodecKind,
        sample_rate: u32,
        channels: u32,
        bits_per_sample: u8,
    ) -> Result<Configuration, ConfigError> {
        self.configuration_vbr(kind, sample_rate, channels, bits_per_sample, false)
    }

    /// [`Self::configuration`] with AAC's variable bit rate asked for (taken
    /// only where the sink lists it)
    pub fn configuration_vbr(
        &self,
        kind: CodecKind,
        sample_rate: u32,
        channels: u32,
        bits_per_sample: u8,
        vbr: bool,
    ) -> Result<Configuration, ConfigError> {
        let asks = Asks { vbr, ..Asks::default() };
        self.configuration_with(kind, sample_rate, channels, bits_per_sample, asks, sbc::SbcParams::default())
    }

    /// [`Self::configuration_vbr`] with what a profile asks for: the
    /// optional features of [`Asks`], and the SBC setup (SBC, SBC XQ). What
    /// the sink does not list falls back to the default, as
    /// [`Self::sbc_params`] (the encoder takes the same)
    pub fn configuration_with(
        &self,
        kind: CodecKind,
        sample_rate: u32,
        channels: u32,
        bits_per_sample: u8,
        asks: Asks,
        sbc: sbc::SbcParams,
    ) -> Result<Configuration, ConfigError> {
        tracing::debug!(
            target: LOG_TARGET,
            "caps: {kind} configuration for {sample_rate} Hz, {channels} ch, {bits_per_sample} bit, {asks:?}, {sbc:?}"
        );
        let Some(sep) = self.sep(kind) else {
            return Err(ConfigError::NotOffered(kind));
        };
        let remote_seid = sep.seid;
        let setup = Setup { sample_rate, channels, bits: bits_per_sample, asks, sbc, unlisted: self.is_unlisted(kind) };
        let request = negotiation(kind).configure(self.offer_or_none(kind), &setup)?;
        match &request {
            ConfigRequest::Vendor(info) => {
                tracing::debug!(target: LOG_TARGET, "caps: {kind} SET_CONFIGURATION to SEID {remote_seid}: {info:02X?}")
            }
            other => {
                tracing::debug!(target: LOG_TARGET, "caps: {kind} SET_CONFIGURATION to SEID {remote_seid}: {other:?}")
            }
        }
        Ok(Configuration { kind, remote_seid, request })
    }
}

/// Picks the codec for `requested` (None = Auto). A requested codec the
/// device does not offer is replaced, with `fallback`, by the best one it
/// offers (the first in [`CodecKind::AUTO_PRIORITY`], issue #86 round 8:
/// not the next one below the codec asked for); without, it is an error.
pub fn choose(
    caps: &RemoteCaps,
    requested: Option<CodecKind>,
    fallback: bool,
) -> Result<Choice, Option<(CodecKind, Unavailable)>> {
    choose_in(caps, requested, fallback, &AutoOrder::default())
}

/// [`choose`] in the device's codec order as the user set it (the profile's
/// `codec_order`): Auto, and a fallback, take the first codec in `order`
/// the device offers
pub fn choose_in(
    caps: &RemoteCaps,
    requested: Option<CodecKind>,
    fallback: bool,
    order: &AutoOrder,
) -> Result<Choice, Option<(CodecKind, Unavailable)>> {
    let Some(wanted) = requested else {
        return caps.best_in(order).map(|kind| Choice { kind, replaced: None }).ok_or(None);
    };
    if caps.usable(wanted) {
        return Ok(Choice { kind: wanted, replaced: None });
    }
    let why = if caps.audio_sinks_in_use > 0 {
        Unavailable::SepInUse { in_use: caps.audio_sinks_in_use, total: caps.audio_sinks }
    } else if matches!(wanted, CodecKind::Aptx | CodecKind::AptxHd | CodecKind::AptxLl) && caps.aptx_adaptive() {
        Unavailable::AdaptiveOnly
    } else {
        Unavailable::NotSupported
    };
    if fallback && let Some(kind) = caps.best_in(order) {
        return Ok(Choice { kind, replaced: Some((wanted, why)) });
    }
    Err(Some((wanted, why)))
}

#[cfg(test)]
mod tests {
    use a2dp_caps::sbc::{Allocation, ChannelMode};

    use super::*;
    use crate::Quality;

    /// The identity table's codec types and vendor IDs are those the
    /// negotiation recognises: each vendor ID pair is taken (or ignored) as
    /// its codec, and each local endpoint carries its codec's
    #[test]
    fn the_identity_table_matches_the_negotiation() {
        for kind in CodecKind::ALL {
            assert_eq!(CodecKind::from_key(kind.key()), Some(kind));
            assert_eq!(kind.vendor_ids().is_empty(), kind.codec_type() != CODEC_TYPE_VENDOR, "{kind}");
            for &(vid, cid) in kind.vendor_ids() {
                assert_eq!(CodecKind::from_vendor_ids(vid, cid), Some(kind), "{kind}");
                let mut info = vid.to_le_bytes().to_vec();
                info.extend_from_slice(&cid.to_le_bytes());
                let got = match RemoteCaps::default().add_vendor(1, &info) {
                    VendorCapability::Taken(k) | VendorCapability::Ignored(k, _) => Some(k),
                    VendorCapability::AptxAdaptive => Some(CodecKind::AptxAdaptive),
                    _ => None,
                };
                assert_eq!(got, Some(kind), "{kind} 0x{vid:08X}/0x{cid:04X}");
            }
        }
        for ep in local_endpoints().into_iter().chain(sink_endpoints()) {
            assert_eq!(ep.codec_type, ep.kind.codec_type(), "{}", ep.kind);
            if ep.codec_type == CODEC_TYPE_VENDOR {
                let vid = u32::from_le_bytes([ep.caps[0], ep.caps[1], ep.caps[2], ep.caps[3]]);
                let cid = u16::from_le_bytes([ep.caps[4], ep.caps[5]]);
                assert_eq!(CodecKind::from_vendor_ids(vid, cid), Some(ep.kind));
            }
        }
        assert_eq!(CodecKind::SbcXq.shares_endpoint_of(), CodecKind::Sbc);
        assert!(CodecKind::ALL.iter().filter(|&&k| k != CodecKind::SbcXq).all(|&k| k.shares_endpoint_of() == k));
    }

    #[test]
    fn forcing_makes_every_codec_configurable_on_a_sbc_only_sink() {
        let mut caps = RemoteCaps::default();
        caps.add_sbc(3);
        for kind in CodecKind::ALL.into_iter().filter(|k| k.available()) {
            let forced = caps.forcing(kind).unwrap();
            assert!(forced.has(kind), "{kind}");
            assert_eq!(forced.configuration(kind, 48000, 2, 16).unwrap().remote_seid, 3, "{kind}");
        }
    }

    /// Issue #543: P9[6] goes into the configuration only when the profile
    /// asks for it and the sink lists it
    #[test]
    fn lhdcv5_low_latency_only_when_asked_and_listed() {
        use codec_lhdcv5::a2dp::LHDCV5_FEATURE_LL;
        if !CodecKind::LhdcV5.available() {
            return;
        }
        // Realme Buds Air 8 Pro's codec information
        let mut realme = [0x3A, 0x05, 0x00, 0x00, 0x35, 0x4C, 0x35, 0x06, 0x11, 0xF7, 0x80];
        let mut caps = RemoteCaps::default();
        caps.add_vendor(4, &realme);
        let p9 = |c: &RemoteCaps, ll: bool| {
            let asks = Asks { lhdcv5_low_latency: ll, ..Asks::default() };
            match c.configuration_with(CodecKind::LhdcV5, 48000, 2, 24, asks, Default::default()).unwrap().request {
                ConfigRequest::Vendor(info) => info[9],
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(p9(&caps, true), LHDCV5_FEATURE_LL);
        assert_eq!(p9(&caps, false), 0);
        realme[9] &= !LHDCV5_FEATURE_LL;
        let mut caps = RemoteCaps::default();
        caps.add_vendor(4, &realme);
        assert!(!caps.lhdcv5_low_latency(Asks { lhdcv5_low_latency: true, ..Asks::default() }));
        assert_eq!(p9(&caps, true), 0, "not listed: not asked");
    }

    #[test]
    fn unlisted_takes_every_setting_of_the_codec_and_leaves_the_others() {
        if !CodecKind::LhdcV5.available() {
            return;
        }
        // LHDC V5 at 48 kHz, 16-bit, at most 400 kbps; AAC 44.1 kHz at 128 kbps
        let mut caps = RemoteCaps::default();
        caps.add_vendor(1, &[0x3A, 0x05, 0, 0, 0x35, 0x4C, 0x10, 0x04 | 0x10, 0x11, 0, 0]);
        caps.add_aac_caps(
            2,
            AacCapabilities {
                object_types: AAC_OBJ_MPEG2_LC,
                sampling_frequency: AAC_FREQ_44100,
                channels: AAC_CH_2,
                bit_rate: 128_000,
                vbr: false,
            },
        );
        caps.add_sbc_caps(3, SbcCapabilities { sampling_frequency: 0x01, max_bitpool: 35, ..sbc_all() });
        let lhdc = caps.unlisted(CodecKind::LhdcV5);
        assert_eq!(lhdc.listed_sample_rates(CodecKind::LhdcV5), vec![44100, 48000, 96000, 192000]);
        assert_eq!(lhdc.listed_bit_depths(CodecKind::LhdcV5), vec![16, 24]);
        assert_eq!(lhdc.listed_max_bitrate(CodecKind::LhdcV5), 0);
        assert!(lhdc.configuration_with(CodecKind::LhdcV5, 96000, 2, 24, Asks::default(), Default::default()).is_ok());
        // The other codecs as listed
        assert_eq!(lhdc.aac_caps(), caps.aac_caps());
        assert_eq!(lhdc.sbc_caps(), caps.sbc_caps());
        let aac = caps.unlisted(CodecKind::Aac);
        assert_eq!(aac.listed_sample_rates(CodecKind::Aac), vec![44100, 48000]);
        assert_eq!(aac.aac_max_bitrate(), AAC_MAX_BITRATE);
        assert!(aac.aac_vbr());
        assert_eq!(aac.offer(CodecKind::LhdcV5), caps.offer(CodecKind::LhdcV5));
        let sbc = caps.unlisted(CodecKind::Sbc);
        assert_eq!(sbc.sbc_max_bitpool(), u8::MAX);
        assert_eq!(sbc.listed_sample_rates(CodecKind::Sbc), vec![44100, 48000]);
        // The configuration still keeps to what BlueCaster encodes
        assert_eq!(sbc.sbc_bitpool_range(SBC_MAX_BITPOOL).1, SBC_MAX_BITPOOL);
    }

    #[test]
    fn sbc_xq_goes_up_to_53_when_not_held_to_the_list() {
        let mut caps = RemoteCaps::default();
        caps.add_sbc_caps(1, SbcCapabilities { max_bitpool: SBC_MAX_BITPOOL, ..sbc_all() });
        let xq_max = |c: &RemoteCaps| match c.configuration_with(
            CodecKind::SbcXq,
            48000,
            2,
            16,
            Asks::default(),
            Default::default(),
        ) {
            Ok(Configuration { request: ConfigRequest::Sbc { max_bitpool, .. }, .. }) => max_bitpool,
            other => panic!("{other:?}"),
        };
        assert_eq!(xq_max(&caps), sbc::xq_max_bitpool(48000));
        // Issue #86: "Show only options it supports" off
        assert_eq!(xq_max(&caps.unlisted(CodecKind::SbcXq)), SBC_MAX_BITPOOL);
    }

    #[test]
    fn forcing_keeps_what_the_sink_lists_and_asks_the_codec_s_own_sep() {
        let mut caps = RemoteCaps::default();
        caps.add_sbc(1);
        assert_eq!(caps.forcing(CodecKind::Sbc), Some(caps.clone()));
        // Mono-only aptX: not offered, but its SEP is the one to ask
        caps.add_vendor(7, &[0x4F, 0, 0, 0, 0x01, 0x00, 0x21]);
        assert!(!caps.has(CodecKind::Aptx));
        if CodecKind::Aptx.available() {
            let c = caps.forcing(CodecKind::Aptx).unwrap().configuration(CodecKind::Aptx, 48000, 2, 16).unwrap();
            assert_eq!(c.remote_seid, 7);
        }
        assert_eq!(RemoteCaps::default().forcing(CodecKind::Sbc), None);
    }

    #[test]
    fn every_vendor_codec_id_is_kept_once() {
        let mut caps = RemoteCaps::default();
        caps.add_vendor(1, &vendor_header(0x027D, 0x4C36));
        caps.add_vendor(2, &vendor_header(0x027D, 0x4C37));
        caps.add_vendor(3, &vendor_header(LDAC_VENDOR_ID, LDAC_CODEC_ID));
        caps.add_vendor(4, &vendor_header(APTX_VENDOR_ID, APTX_CODEC_ID));
        assert_eq!(caps.vendor_codec_ids, [0x027D, LDAC_VENDOR_ID, APTX_VENDOR_ID]);
    }

    #[test]
    fn auto_prefers_ldac_then_aptx_family() {
        let mut caps = RemoteCaps::default();
        caps.add_sbc(1);
        caps.add_aac(2);
        assert_eq!(caps.best(), if CodecKind::Aac.available() { Some(CodecKind::Aac) } else { Some(CodecKind::Sbc) });
        caps.add_vendor(3, &[0x4F, 0, 0, 0, 0x01, 0x00, 0x22]);
        if CodecKind::Aptx.available() {
            assert_eq!(caps.best(), Some(CodecKind::Aptx));
        }
        caps.add_vendor(4, &[0x2D, 0x01, 0, 0, 0xAA, 0x00, 0x3C, 0x07]);
        if CodecKind::Ldac.available() {
            assert_eq!(caps.best(), Some(CodecKind::Ldac));
        }
    }

    #[test]
    fn mono_only_aptx_is_ignored() {
        let mut caps = RemoteCaps::default();
        let r = caps.add_vendor(3, &[0x4F, 0, 0, 0, 0x01, 0x00, 0x21]);
        assert_eq!(r, VendorCapability::Ignored(CodecKind::Aptx, "no stereo"));
        assert!(!caps.has(CodecKind::Aptx));
    }

    #[test]
    fn aptx_ll_extended_config_echoes_raised_levels() {
        use codec_aptx::a2dp::{APTXLL_GOOD_LEVEL, APTXLL_HAS_NEW_CAPS, APTXLL_SRA_MAX_RATE, APTXLL_TARGET_LEVEL};
        let mut caps = RemoteCaps::default();
        let mut info = vec![0x0A, 0, 0, 0, 0x02, 0x00, 0x32, 0x02, 0x00];
        info.extend_from_slice(&100u16.to_le_bytes()); // target
        info.extend_from_slice(&1000u16.to_le_bytes()); // initial
        info.extend_from_slice(&[0, 0]); // sra
        info.extend_from_slice(&50u16.to_le_bytes()); // good
        assert_eq!(caps.add_vendor(7, &info), VendorCapability::Taken(CodecKind::AptxLl));
        let c = caps.configuration(CodecKind::AptxLl, 48000, 2, 16).unwrap();
        let ConfigRequest::Vendor(v) = c.request else { panic!() };
        assert_eq!(v.len(), 17);
        assert_eq!(v[6], 0x12);
        assert_eq!(v[7], APTXLL_HAS_NEW_CAPS);
        assert_eq!(u16::from_le_bytes([v[9], v[10]]), APTXLL_TARGET_LEVEL);
        assert_eq!(u16::from_le_bytes([v[11], v[12]]), 1000);
        assert_eq!(v[13], APTXLL_SRA_MAX_RATE);
        assert_eq!(u16::from_le_bytes([v[15], v[16]]), APTXLL_GOOD_LEVEL);
    }

    #[test]
    fn auto_order_is_by_sound_quality() {
        use CodecKind::*;
        assert_eq!(CodecKind::AUTO_PRIORITY, [LhdcV5, Ldac, AptxAdaptive, Opus, AptxHd, Aptx, AptxLl, Aac, SbcXq, Sbc]);
        assert!(LhdcV5.quality_rank() < Ldac.quality_rank());
        assert_eq!(Opus05.quality_rank(), Opus.quality_rank());
        assert_eq!(FastStream.quality_rank(), CodecKind::AUTO_PRIORITY.len());
    }

    #[test]
    fn auto_order_from_keys_keeps_every_codec_once() {
        use CodecKind::*;
        assert!(AutoOrder::from_keys::<&str>(&[]).is_default());
        let o = AutoOrder::from_keys(&["aac", "nope", "ldac", "aac", "fs"]);
        let c = o.codecs();
        assert_eq!(&c[..3], &[Aac, Ldac, LhdcV5]);
        assert_eq!(c.len(), CodecKind::AUTO_PRIORITY.len());
        assert_eq!(o.rank(Aac), 0);
        assert_eq!(o.rank(FastStream), c.len());
        assert_eq!(o.rank(Opus05), o.rank(Opus));
    }

    #[test]
    fn auto_and_the_fallback_follow_the_order_set() {
        use CodecKind::*;
        let mut caps = RemoteCaps::default();
        caps.add_sbc(1);
        caps.add_aac(2);
        caps.add_vendor(4, &[0x2D, 0x01, 0, 0, 0xAA, 0x00, 0x3C, 0x07]);
        if !Aac.available() || !Ldac.available() {
            return;
        }
        let aac_first = AutoOrder::from_keys(&["aac"]);
        assert_eq!(choose_in(&caps, None, true, &aac_first).unwrap().kind, Aac);
        assert_eq!(choose(&caps, None, true).unwrap().kind, Ldac);
        // aptX HD not offered: the first codec in the order set the device
        // offers (issue #86 round 8), SBC here, not LDAC below aptX HD
        let order = AutoOrder::from_keys(&["aptxhd", "sbc", "ldac"]);
        let c = choose_in(&caps, Some(AptxHd), true, &order).unwrap();
        assert_eq!(c.kind, Sbc);
        assert_eq!(c.replaced.map(|r| r.0), Some(AptxHd));
        // An offered codec is taken whatever the order
        assert_eq!(choose_in(&caps, Some(Ldac), true, &aac_first).unwrap().kind, Ldac);
    }

    #[test]
    fn fallback_takes_the_best_codec_offered() {
        use CodecKind::*;
        // SBC, AAC, aptX and LDAC (no aptX HD, no LHDC)
        let mut caps = RemoteCaps::default();
        caps.add_sbc(1);
        caps.add_aac(2);
        caps.add_vendor(3, &[0x4F, 0, 0, 0, 0x01, 0x00, 0x22]);
        caps.add_vendor(4, &[0x2D, 0x01, 0, 0, 0xAA, 0x00, 0x3C, 0x07]);
        let fell = |want| choose(&caps, Some(want), true).unwrap().kind;
        let best = caps.best().unwrap();
        // Whatever is missing: the best the device offers (issue #86 round
        // 8: not the next one below the codec asked for)
        for want in [LhdcV5, AptxHd, Opus, Opus05, SbcXq, FastStream, AptxLl] {
            assert_eq!(fell(want), best, "{want}");
        }
        if Ldac.available() {
            assert_eq!(fell(AptxHd), Ldac);
        }
        // An offered codec is taken as it is
        assert_eq!(fell(Sbc), Sbc);
        let r = choose(&caps, Some(SbcXq), true).unwrap();
        assert_eq!(r.replaced, Some((SbcXq, Unavailable::NotSupported)));
        // Only SBC: whatever was asked for ends there
        let mut sbc = RemoteCaps::default();
        sbc.add_sbc(1);
        for k in CodecKind::ALL {
            assert_eq!(choose(&sbc, Some(k), true).unwrap().kind, Sbc, "{k}");
        }
    }

    #[test]
    fn opus_missing_falls_back_to_aptx_adaptive_not_aptx() {
        use CodecKind::*;
        // The tester's EarFun Air Pro 4+ (issue #86 round 8): SBC, AAC, aptX
        // and aptX Adaptive; Opus chosen
        let mut caps = RemoteCaps::default();
        caps.add_sbc(1);
        caps.add_aac(2);
        caps.add_vendor(3, &[0x4F, 0, 0, 0, 0x01, 0x00, 0x22]);
        caps.add_vendor(9, &PX7_S2E_APTXAD);
        if !AptxAdaptive.available() || !Aptx.available() || !Aac.available() {
            return;
        }
        let c = choose(&caps, Some(Opus), true).unwrap();
        assert_eq!(c.kind, AptxAdaptive);
        assert_eq!(c.replaced.map(|r| r.0), Some(Opus));
        // The device's own order, AAC first: AAC
        let aac_first = AutoOrder::from_keys(&["aac", "sbc"]);
        assert_eq!(choose_in(&caps, Some(Opus), true, &aac_first).unwrap().kind, Aac);
    }

    #[test]
    fn fallback_reports_why() {
        let mut caps = RemoteCaps::default();
        caps.add_sbc(1);
        caps.audio_sinks = 2;
        caps.audio_sinks_in_use = 1;
        let c = choose(&caps, Some(CodecKind::Ldac), true).unwrap();
        assert_eq!(c.kind, CodecKind::Sbc);
        assert_eq!(c.replaced, Some((CodecKind::Ldac, Unavailable::SepInUse { in_use: 1, total: 2 })));
        assert!(choose(&caps, Some(CodecKind::Ldac), false).is_err());
    }

    #[test]
    fn ldac_rate_as_the_sink_lists_it() {
        let ldac = |rates: u8| {
            let mut caps = RemoteCaps::default();
            let mut info = vendor_header(LDAC_VENDOR_ID, LDAC_CODEC_ID);
            // Every channel mode
            info.extend_from_slice(&[rates, 0x07]);
            assert_eq!(caps.add_vendor(1, &info), VendorCapability::Taken(CodecKind::Ldac));
            caps
        };
        // Every rate: as asked (96 kHz chosen, Auto's 48 kHz)
        let all = ldac(0x3C);
        assert_eq!((all.pick_ldac_sample_rate(96000), all.pick_ldac_sample_rate(48000)), (96000, 48000));
        // Not reported: as every rate
        assert_eq!(RemoteCaps::default().pick_ldac_sample_rate(96000), 96000);
        // 44.1 / 48 kHz only (88.2 / 96 kHz are optional): the highest below
        let base = ldac(0x30);
        assert_eq!((base.pick_ldac_sample_rate(96000), base.pick_ldac_sample_rate(44100)), (48000, 44100));
        // 88.2 kHz the highest
        assert_eq!(ldac(0x38).pick_ldac_sample_rate(96000), 88200);
        // Only above: the lowest of them
        assert_eq!(ldac(0x0C).pick_ldac_sample_rate(48000), 88200);
    }

    #[test]
    fn aac_caps_and_configuration() {
        let all = AacCapabilities {
            object_types: AAC_OBJ_MPEG2_LC | AAC_OBJ_MPEG4_LC,
            sampling_frequency: AAC_FREQ_44100 | AAC_FREQ_48000,
            channels: AAC_CH_1 | AAC_CH_2,
            bit_rate: 320_000,
            vbr: true,
        };
        // Unknown capabilities: as before
        let mut caps = RemoteCaps::default();
        caps.add_aac(2);
        assert_eq!(caps.aac_max_bitrate(), 256_000);
        assert_eq!((caps.pick_aac_sample_rate(44100), caps.pick_aac_sample_rate(96000)), (44100, 48000));

        // A sink above 256 kbps: 256 kbps, MPEG-2 AAC-LC
        caps.add_aac_caps(2, all);
        let c = caps.configuration(CodecKind::Aac, 48000, 2, 16).unwrap();
        assert_eq!(
            c.request,
            ConfigRequest::Aac {
                object_type: AacObjectType::Mpeg2Lc,
                sampling_frequency: 48000,
                channels: 2,
                bit_rate: 256_000,
                vbr: false
            }
        );

        // 128 kbps, 44.1 kHz, MPEG-4 AAC-LC only
        let mut caps = RemoteCaps::default();
        caps.add_aac_caps(
            3,
            AacCapabilities {
                object_types: AAC_OBJ_MPEG4_LC,
                sampling_frequency: AAC_FREQ_44100,
                bit_rate: 128_000,
                ..all
            },
        );
        assert_eq!(caps.aac_max_bitrate(), 128_000);
        assert_eq!(caps.pick_aac_sample_rate(48000), 44100);
        assert_eq!(
            caps.configuration(CodecKind::Aac, 48000, 2, 16),
            Err(ConfigError::SampleRate(CodecKind::Aac, 48000))
        );
        let c = caps.configuration(CodecKind::Aac, 44100, 2, 16).unwrap();
        assert_eq!(
            c.request,
            ConfigRequest::Aac {
                object_type: AacObjectType::Mpeg4Lc,
                sampling_frequency: 44100,
                channels: 2,
                bit_rate: 128_000,
                vbr: false
            }
        );
        // VBR asked for: taken only where the sink lists it
        let vbr = |c: Configuration| matches!(c.request, ConfigRequest::Aac { vbr: true, .. });
        assert!(vbr(caps.configuration_vbr(CodecKind::Aac, 44100, 2, 16, true).unwrap()));
        let mut cbr = RemoteCaps::default();
        cbr.add_aac_caps(
            3,
            AacCapabilities {
                object_types: AAC_OBJ_MPEG4_LC,
                sampling_frequency: AAC_FREQ_44100,
                bit_rate: 128_000,
                vbr: false,
                ..all
            },
        );
        assert!(!vbr(cbr.configuration_vbr(CodecKind::Aac, 44100, 2, 16, true).unwrap()));
        assert!(vbr(caps.configuration_vbr(CodecKind::Aac, 44100, 2, 16, true).unwrap()));
        assert!(!vbr(caps.configuration(CodecKind::Aac, 44100, 2, 16).unwrap()));

        // HE-AAC only: no AAC for Auto; a later usable SEP is taken
        let mut caps = RemoteCaps::default();
        caps.add_sbc(1);
        caps.add_aac_caps(2, AacCapabilities { object_types: 0x08, ..all });
        assert!(!caps.has(CodecKind::Aac));
        assert_eq!(caps.best(), Some(CodecKind::Sbc));
        caps.add_aac_caps(4, all);
        assert_eq!(caps.sep(CodecKind::Aac), Some(RemoteSep { seid: 4 }));
        caps.add_aac_caps(5, AacCapabilities { object_types: 0x08, ..all });
        assert_eq!(caps.sep(CodecKind::Aac), Some(RemoteSep { seid: 4 }));
    }

    /// A headset's SBC SEP: everything, bitpool 2..53
    fn sbc_all() -> SbcCapabilities {
        SbcCapabilities {
            sampling_frequency: 0x0F,
            channel_mode: 0x0F,
            block_length: 0x0F,
            subbands: 0x03,
            allocation_method: 0x03,
            min_bitpool: 2,
            max_bitpool: 53,
        }
    }

    #[test]
    fn capabilities_as_lists() {
        let c = SbcCapabilities {
            sampling_frequency: 0x03,
            channel_mode: 0x09,
            block_length: 0x05,
            subbands: 0x01,
            allocation_method: 0x01,
            ..sbc_all()
        };
        assert_eq!(c.sample_rates(), vec![44100, 48000]);
        assert_eq!(c.channel_modes(), vec![ChannelMode::Mono, ChannelMode::JointStereo]);
        assert_eq!((c.block_lengths(), c.subband_counts()), (vec![8, 16], vec![8]));
        assert_eq!(c.allocations(), vec![Allocation::Loudness]);
        let all = sbc_all();
        assert_eq!((all.sample_rates().len(), all.channel_modes().len(), all.allocations().len()), (4, 4, 2));
        let a = AacCapabilities {
            object_types: AAC_OBJ_MPEG2_LC | 0x04,
            sampling_frequency: AAC_FREQ_44100 | AAC_FREQ_48000 | 0x001,
            channels: AAC_CH_1 | AAC_CH_2,
            bit_rate: 320_000,
            vbr: true,
        };
        assert_eq!(a.object_type_names(), vec!["MPEG-2 AAC-LC", "MPEG-4 HE-AAC"]);
        assert_eq!(a.sample_rates(), vec![44100, 48000, 96000]);
        assert_eq!(a.channel_counts(), vec![1, 2]);
    }

    /// SBC's and AAC's capabilities as codec information read back as they
    /// were
    #[test]
    fn capabilities_round_trip_through_their_codec_information() {
        let aac = AacCapabilities {
            object_types: 0x60,
            sampling_frequency: 0xFFF,
            channels: 0x0C,
            bit_rate: 0x7F_FFFF,
            vbr: true,
        };
        for c in [aac, AacCapabilities { vbr: false, bit_rate: 320_000, channels: 0x08, ..aac }] {
            assert_eq!(AacCapabilities::from_info(&c.info()), Some(c));
        }
        for info in [[0x80, 0x01, 0x8C, 0x84, 0xE2, 0x00], [0xC0, 0xFF, 0x8C, 0x84, 0xE2, 0x00]] {
            assert_eq!(AacCapabilities::from_info(&info).unwrap().info(), info);
        }
    }

    #[test]
    fn nearest_rate_keeps_the_family() {
        let ldac = [44100, 48000, 88200, 96000];
        assert_eq!(nearest_rate(&ldac, 48000), 48000);
        assert_eq!(nearest_rate(&ldac, 192000), 96000);
        assert_eq!(nearest_rate(&ldac, 176400), 88200);
        // 44.1 kHz family first, even when 48 kHz is closer
        let lhdc = [44100, 48000, 96000];
        assert_eq!(nearest_rate(&lhdc, 88200), 44100);
        assert_eq!(nearest_rate(&lhdc, 192000), 96000);
        // No rate of its family: the lowest above, else the highest below
        assert_eq!(nearest_rate(&[48000], 44100), 48000);
        assert_eq!(nearest_rate(&[44100], 96000), 44100);
        assert_eq!(nearest_rate(&[16000, 32000, 48000], 44100), 48000);
        // Below every listed rate of its family
        assert_eq!(nearest_rate(&[48000, 96000], 32000), 48000);
        assert_eq!(nearest_rate(&[], 96000), 96000);
    }

    #[test]
    fn listed_rates_depths_and_bit_rates() {
        // Not offered: nothing listed
        let none = RemoteCaps::default();
        assert!(none.listed_sample_rates(CodecKind::Ldac).is_empty());
        assert_eq!(none.listed_max_bitrate(CodecKind::Aac), 0);

        // An LHDC V5 sink of 44.1 / 48 kHz, 16 / 24-bit, at most 900 kbps
        // (moto buds+: 48 kHz at most, issue #86)
        use codec_lhdcv5::a2dp::{LHDCV5_BITS_16, LHDCV5_BITS_24, LHDCV5_SR_44100, LHDCV5_SR_48000, LHDCV5_SR_96000};
        let lhdc = |p6: u8, p7: u8| {
            let mut caps = RemoteCaps::default();
            caps.add_vendor(1, &[0x3A, 0x05, 0, 0, 0x35, 0x4C, p6, p7, 0x11, 0, 0]);
            caps
        };
        if CodecKind::LhdcV5.available() {
            let caps = lhdc(LHDCV5_SR_44100 | LHDCV5_SR_48000, LHDCV5_BITS_16 | LHDCV5_BITS_24 | 0x30);
            assert_eq!(caps.listed_sample_rates(CodecKind::LhdcV5), vec![44100, 48000]);
            assert_eq!(caps.listed_bit_depths(CodecKind::LhdcV5), vec![16, 24]);
            assert_eq!(caps.listed_max_bitrate(CodecKind::LhdcV5), 900_000);
            // No 88.2 kHz: a rate not listed falls back to 48 kHz, not 96 kHz
            let caps =
                lhdc(LHDCV5_SR_44100 | LHDCV5_SR_48000 | LHDCV5_SR_96000, LHDCV5_BITS_16 | LHDCV5_BITS_24 | 0x30);
            assert_eq!(caps.listed_sample_rates(CodecKind::LhdcV5), vec![44100, 48000, 96000]);
            assert_eq!(caps.pick_lhdcv5_sample_rate(88200), 48000);
            assert_eq!(caps.pick_lhdcv5_sample_rate(96000), 96000);
            let caps = lhdc(LHDCV5_SR_44100 | LHDCV5_SR_48000 | LHDCV5_SR_96000, LHDCV5_BITS_16);
            assert_eq!(caps.listed_bit_depths(CodecKind::LhdcV5), vec![16]);
            assert_eq!(caps.listed_max_bitrate(CodecKind::LhdcV5), 0);
        }
        let mut caps = lhdc(LHDCV5_SR_44100 | LHDCV5_SR_48000 | LHDCV5_SR_96000, LHDCV5_BITS_16);

        // AAC's bit rate field as it is (0x020000 = 131072 bps)
        caps.add_aac_caps(
            2,
            AacCapabilities {
                object_types: AAC_OBJ_MPEG2_LC,
                sampling_frequency: AAC_FREQ_44100 | AAC_FREQ_48000,
                channels: AAC_CH_2,
                bit_rate: 0x02_0000,
                vbr: false,
            },
        );
        assert_eq!(caps.listed_max_bitrate(CodecKind::Aac), 131_072);
        assert_eq!(caps.listed_sample_rates(CodecKind::Aac), vec![44100, 48000]);

        // SBC from its capabilities; LDAC's rates, every one when not said
        caps.add_sbc_caps(3, SbcCapabilities { sampling_frequency: 0x01, ..sbc_all() });
        assert_eq!(caps.listed_sample_rates(CodecKind::Sbc), vec![48000]);
        caps.add_vendor(4, &[0x2D, 0x01, 0, 0, 0xAA, 0x00, 0x30, 0x07]);
        assert_eq!(caps.listed_sample_rates(CodecKind::Ldac), vec![44100, 48000]);
        caps.add_vendor(4, &[0x2D, 0x01, 0, 0, 0xAA, 0x00, 0x00, 0x07]);
        assert_eq!(caps.listed_sample_rates(CodecKind::Ldac), vec![44100, 48000, 88200, 96000]);

        // aptX Adaptive: 96 kHz only to an R2 sink that lists it (read only
        // when built in)
        if CodecKind::AptxAdaptive.available() {
            let mut r2 = RemoteCaps::default();
            r2.add_vendor(5, &r2_aptxad(0x0F00_0000)[..30]);
            assert_eq!(r2.listed_sample_rates(CodecKind::AptxAdaptive), vec![48000, 96000]);
            let mut r1 = RemoteCaps::default();
            r1.add_vendor(5, &PX7_S2E_APTXAD);
            assert_eq!(r1.listed_sample_rates(CodecKind::AptxAdaptive), vec![48000]);
        }
    }

    #[test]
    fn sbc_xq_negotiation() {
        let mut caps = RemoteCaps::default();
        caps.add_sbc_caps(1, sbc_all());
        assert!(caps.has(CodecKind::SbcXq) && caps.has(CodecKind::Sbc));
        assert_eq!(caps.sep(CodecKind::SbcXq), Some(RemoteSep { seid: 1 }));
        assert_eq!(caps.best(), Some(CodecKind::SbcXq));
        assert_eq!(caps.sbc_max_bitpool(), 53);
        assert_eq!(CodecKind::from_key("SBCXQ"), Some(CodecKind::SbcXq));
        assert_eq!(CodecKind::SbcXq.name(), "SBC XQ");
        // Above SBC, below AAC
        caps.add_aac(2);
        if CodecKind::Aac.available() {
            assert_eq!(caps.best(), Some(CodecKind::Aac));
        }

        let c = caps.configuration(CodecKind::SbcXq, 44100, 2, 16).unwrap();
        assert_eq!(endpoint_kind(c.kind), CodecKind::Sbc);
        assert_eq!(
            c.request,
            ConfigRequest::Sbc {
                sampling_frequency: 44100,
                channel_mode: ChannelMode::DualChannel,
                blocks: 16,
                subbands: 8,
                allocation: Allocation::Loudness,
                min_bitpool: 2,
                max_bitpool: 47
            }
        );
        let c = caps.configuration(CodecKind::SbcXq, 48000, 1, 16).unwrap();
        assert_eq!(
            c.request,
            ConfigRequest::Sbc {
                sampling_frequency: 48000,
                channel_mode: ChannelMode::Mono,
                blocks: 16,
                subbands: 8,
                allocation: Allocation::Loudness,
                min_bitpool: 2,
                max_bitpool: 43
            }
        );
        assert!(caps.configuration(CodecKind::SbcXq, 32000, 2, 16).is_err());
        // Plain SBC is unchanged
        let c = caps.configuration(CodecKind::Sbc, 48000, 2, 16).unwrap();
        assert_eq!(
            c.request,
            ConfigRequest::Sbc {
                sampling_frequency: 48000,
                channel_mode: ChannelMode::JointStereo,
                blocks: 16,
                subbands: 8,
                allocation: Allocation::Loudness,
                min_bitpool: 2,
                max_bitpool: 53
            }
        );

        // A sink taking up to 45: XQ capped there
        let mut caps = RemoteCaps::default();
        caps.add_sbc_caps(1, SbcCapabilities { max_bitpool: 45, ..sbc_all() });
        let c = caps.configuration(CodecKind::SbcXq, 44100, 2, 16).unwrap();
        assert!(matches!(c.request, ConfigRequest::Sbc { max_bitpool: 45, .. }));

        // Moto buds+ (issue #86): dual channel up to 39. PipeWire streams
        // SBC-XQ at 39 per channel there (~463 kbps at 44.1 kHz), so do we
        let moto = SbcCapabilities { min_bitpool: 2, max_bitpool: 39, ..sbc_all() };
        assert_eq!(sbc_xq_refusal(&moto), None);
        let mut caps = RemoteCaps::default();
        caps.add_sbc_caps(1, moto);
        assert!(caps.has(CodecKind::SbcXq));
        for rate in [44100, 48000] {
            let c = caps.configuration(CodecKind::SbcXq, rate, 2, 16).unwrap();
            let ConfigRequest::Sbc { min_bitpool, max_bitpool, channel_mode, .. } = c.request else { panic!() };
            assert_eq!((min_bitpool, max_bitpool, channel_mode), (2, 39, ChannelMode::DualChannel), "{rate}");
        }
        // Below the lowest XQ bitpool: plain SBC, and the log says why
        let low = SbcCapabilities { max_bitpool: 28, ..sbc_all() };
        assert_eq!(sbc_xq_refusal(&low), Some("largest bitpool below 29"));
        assert_eq!(sbc_xq_refusal(&SbcCapabilities { channel_mode: 0x0B, ..sbc_all() }), Some("no dual channel"));
    }

    #[test]
    fn sbc_configuration_takes_the_profiles_setup() {
        let mut caps = RemoteCaps::default();
        caps.add_sbc_caps(1, sbc_all());
        let wanted = sbc::SbcParams {
            blocks: 8,
            subbands: 4,
            allocation: Some(Allocation::Snr),
            channel_mode: Some(ChannelMode::Stereo),
            min_bitpool: 0,
            max_bitpool: 0,
        };
        let c = caps.configuration_with(CodecKind::Sbc, 44100, 2, 16, Asks::default(), wanted).unwrap();
        assert_eq!(
            c.request,
            ConfigRequest::Sbc {
                sampling_frequency: 44100,
                channel_mode: ChannelMode::Stereo,
                blocks: 8,
                subbands: 4,
                allocation: Allocation::Snr,
                min_bitpool: 2,
                max_bitpool: 53
            }
        );
        assert_eq!(caps.sbc_params(CodecKind::Sbc, wanted), (wanted, vec![]));
        // Mono input stays mono; mono asked for stereo input is mono too
        let c = caps.configuration_with(CodecKind::Sbc, 48000, 1, 16, Asks::default(), wanted).unwrap();
        assert!(matches!(c.request, ConfigRequest::Sbc { channel_mode: ChannelMode::Mono, blocks: 8, .. }));
        let mono = sbc::SbcParams { channel_mode: Some(ChannelMode::Mono), ..Default::default() };
        let c = caps.configuration_with(CodecKind::Sbc, 48000, 2, 16, Asks::default(), mono).unwrap();
        assert!(matches!(c.request, ConfigRequest::Sbc { channel_mode: ChannelMode::Mono, blocks: 16, .. }));
        // SBC XQ: the frame setup, but always dual channel and its bitpool cap
        let c = caps.configuration_with(CodecKind::SbcXq, 44100, 2, 16, Asks::default(), wanted).unwrap();
        assert_eq!(
            c.request,
            ConfigRequest::Sbc {
                sampling_frequency: 44100,
                channel_mode: ChannelMode::DualChannel,
                blocks: 8,
                subbands: 4,
                allocation: Allocation::Snr,
                min_bitpool: 2,
                max_bitpool: 47
            }
        );
        // Unknown capabilities: taken as asked
        let mut unknown = RemoteCaps::default();
        unknown.add_sbc(1);
        let c = unknown.configuration_with(CodecKind::Sbc, 44100, 2, 16, Asks::default(), wanted).unwrap();
        assert!(matches!(c.request, ConfigRequest::Sbc { blocks: 8, subbands: 4, allocation: Allocation::Snr, .. }));
    }

    #[test]
    fn sbc_setup_the_device_does_not_list_falls_back() {
        // 16 blocks, 8 subbands, loudness, joint stereo and mono only
        let mut caps = RemoteCaps::default();
        caps.add_sbc_caps(
            1,
            SbcCapabilities {
                channel_mode: 0x09,
                block_length: 0x01,
                subbands: 0x01,
                allocation_method: 0x01,
                ..sbc_all()
            },
        );
        let wanted = sbc::SbcParams {
            blocks: 4,
            subbands: 4,
            allocation: Some(Allocation::Snr),
            channel_mode: Some(ChannelMode::Stereo),
            min_bitpool: 0,
            max_bitpool: 0,
        };
        let (p, notes) = caps.sbc_params(CodecKind::Sbc, wanted);
        assert!(p.is_default(), "{p:?}");
        assert_eq!(notes.len(), 4, "{notes:?}");
        assert!(notes[0].contains("4 blocks"), "{notes:?}");
        let c = caps.configuration_with(CodecKind::Sbc, 44100, 2, 16, Asks::default(), wanted).unwrap();
        assert_eq!(c.request, caps.configuration(CodecKind::Sbc, 44100, 2, 16).unwrap().request);
        // What it lists is kept
        let (p, notes) = caps
            .sbc_params(CodecKind::Sbc, sbc::SbcParams { blocks: 16, channel_mode: Some(ChannelMode::Mono), ..wanted });
        assert_eq!((p.blocks, p.subbands, p.allocation, p.channel_mode), (16, 0, None, Some(ChannelMode::Mono)));
        assert_eq!(notes.len(), 2);
        // Values SBC does not have are the default, without a note
        let (p, notes) =
            caps.sbc_params(CodecKind::Sbc, sbc::SbcParams { blocks: 6, subbands: 2, ..Default::default() });
        assert!(p.is_default() && notes.is_empty());
        // SBC XQ never takes a channel mode of its own
        let (p, notes) = caps.sbc_params(
            CodecKind::SbcXq,
            sbc::SbcParams { channel_mode: Some(ChannelMode::Stereo), ..Default::default() },
        );
        assert!(p.is_default() && notes.is_empty());
        // Plain SBC has no dual channel (SBC XQ is that, issue #86), even
        // from a sink that lists it
        let mut all = RemoteCaps::default();
        all.add_sbc_caps(1, sbc_all());
        let dual = sbc::SbcParams { channel_mode: Some(ChannelMode::DualChannel), ..Default::default() };
        let (p, notes) = all.sbc_params(CodecKind::Sbc, dual);
        assert!(p.is_default() && notes.len() == 1, "{p:?} {notes:?}");
        let c = all.configuration_with(CodecKind::Sbc, 44100, 2, 16, Asks::default(), dual).unwrap();
        assert!(matches!(
            c.request,
            ConfigRequest::Sbc { channel_mode: ChannelMode::JointStereo, max_bitpool: 53, .. }
        ));
    }

    #[test]
    fn local_sbc_endpoint_offers_every_setup() {
        let sbc = local_endpoints().into_iter().find(|e| e.kind == CodecKind::Sbc).unwrap();
        // All block lengths, both subbands and allocations
        assert_eq!(sbc.caps[1], 0xFF);
        // Configured by default: 16 blocks, 8 subbands, loudness
        assert_eq!(sbc.config[1], 0x15);
    }

    #[test]
    fn sbc_uses_the_sinks_bitpool_range() {
        // Not known (no capabilities): 2..53
        let mut caps = RemoteCaps::default();
        caps.add_sbc(1);
        assert_eq!(caps.sbc_bitpool_range(53), (2, 53));
        let c = caps.configuration(CodecKind::Sbc, 48000, 2, 16).unwrap();
        assert!(matches!(c.request, ConfigRequest::Sbc { min_bitpool: 2, max_bitpool: 53, .. }));
        // (sink min, sink max) -> configured (min, max)
        for ((smin, smax), want) in [
            ((2, 53), (2, 53)),
            ((2, 35), (2, 35)),
            ((2, 250), (2, 53)),
            ((10, 40), (10, 40)),
            ((0, 0), (2, 2)),
            ((60, 70), (53, 53)),
        ] {
            let mut caps = RemoteCaps::default();
            caps.add_sbc_caps(1, SbcCapabilities { min_bitpool: smin, max_bitpool: smax, ..sbc_all() });
            assert_eq!((caps.sbc_min_bitpool(), caps.sbc_max_bitpool()), (smin, smax));
            let c = caps.configuration(CodecKind::Sbc, 44100, 2, 16).unwrap();
            let ConfigRequest::Sbc { min_bitpool, max_bitpool, channel_mode, .. } = c.request else { panic!() };
            assert_eq!(((min_bitpool, max_bitpool), channel_mode), (want, ChannelMode::JointStereo), "{smin}-{smax}");
        }
    }

    #[test]
    fn sbc_configuration_takes_the_profiles_minimum_bitpool() {
        let range = |caps: &RemoteCaps, kind: CodecKind, rate: u32, min: u8| {
            let p = sbc::SbcParams { min_bitpool: min, ..Default::default() };
            let c = caps.configuration_with(kind, rate, 2, 16, Asks::default(), p).unwrap();
            let ConfigRequest::Sbc { min_bitpool, max_bitpool, .. } = c.request else { panic!() };
            (min_bitpool, max_bitpool)
        };
        // (sink min, sink max, profile min) -> configured (min, max)
        for ((smin, smax), min, want) in [
            ((2, 53), 0, (2, 53)), // Auto: as before
            ((2, 53), 30, (30, 53)),
            ((2, 53), 60, (53, 53)),  // never above the maximum
            ((10, 40), 5, (10, 40)),  // never below the sink's minimum
            ((10, 40), 45, (40, 40)), // nor above its maximum
            ((2, 250), 53, (53, 53)),
        ] {
            let mut caps = RemoteCaps::default();
            caps.add_sbc_caps(1, SbcCapabilities { min_bitpool: smin, max_bitpool: smax, ..sbc_all() });
            assert_eq!(range(&caps, CodecKind::Sbc, 44100, min), want, "{smin}-{smax} {min}");
        }
        // SBC XQ: within its cap of the rate
        let mut caps = RemoteCaps::default();
        caps.add_sbc_caps(1, sbc_all());
        assert_eq!(range(&caps, CodecKind::SbcXq, 48000, 0), (2, 43));
        assert_eq!(range(&caps, CodecKind::SbcXq, 48000, 30), (30, 43));
        assert_eq!(range(&caps, CodecKind::SbcXq, 48000, 50), (43, 43));
        // Capabilities not known: 2..53 and the minimum in it
        let mut unknown = RemoteCaps::default();
        unknown.add_sbc(1);
        assert_eq!(range(&unknown, CodecKind::Sbc, 44100, 0), (2, 53));
        assert_eq!(range(&unknown, CodecKind::Sbc, 44100, 20), (20, 53));
    }

    #[test]
    fn sbc_xq_falls_back_to_sbc() {
        let no_xq = [
            SbcCapabilities { channel_mode: 0x0B, ..sbc_all() }, // no dual channel
            SbcCapabilities { max_bitpool: 28, ..sbc_all() },    // bitpool too low
            SbcCapabilities { block_length: 0x0E, ..sbc_all() }, // no 16 blocks
            SbcCapabilities { subbands: 0x02, ..sbc_all() },     // 4 subbands only
            SbcCapabilities { allocation_method: 0x02, ..sbc_all() }, // SNR only
            SbcCapabilities { sampling_frequency: 0x0C, ..sbc_all() }, // 16 / 32k only
        ];
        for sbc in no_xq {
            let mut caps = RemoteCaps::default();
            caps.add_sbc_caps(1, sbc);
            assert!(!caps.has(CodecKind::SbcXq), "{sbc:?}");
            assert_eq!(caps.best(), Some(CodecKind::Sbc));
            assert_eq!(
                caps.configuration(CodecKind::SbcXq, 48000, 2, 16),
                Err(ConfigError::NotOffered(CodecKind::SbcXq))
            );
            let c = choose(&caps, Some(CodecKind::SbcXq), true).unwrap();
            assert_eq!(c.kind, CodecKind::Sbc);
            assert_eq!(c.replaced, Some((CodecKind::SbcXq, Unavailable::NotSupported)));
            assert!(choose(&caps, Some(CodecKind::SbcXq), false).is_err());
        }
        // Capabilities not known: SBC only
        let mut caps = RemoteCaps::default();
        caps.add_sbc(3);
        assert!(!caps.has(CodecKind::SbcXq));
        // A second SBC SEP without dual channel keeps the one that allows XQ
        let mut caps = RemoteCaps::default();
        caps.add_sbc_caps(1, sbc_all());
        caps.add_sbc_caps(2, SbcCapabilities { channel_mode: 0x01, ..sbc_all() });
        assert_eq!(caps.sep(CodecKind::SbcXq), Some(RemoteSep { seid: 1 }));
    }

    #[test]
    fn faststream_negotiation() {
        // A CSR headset: music 44.1 / 48 kHz plus the 16 kHz voice direction
        let mut caps = RemoteCaps::default();
        caps.add_sbc_caps(1, sbc_all());
        let info = [0x0A, 0, 0, 0, 0x01, 0x00, 0x03, 0x23];
        assert_eq!(caps.add_vendor(5, &info), VendorCapability::Taken(CodecKind::FastStream));
        assert!(caps.has(CodecKind::FastStream));
        // Never Auto's choice, not even over SBC
        assert_eq!(caps.best(), Some(CodecKind::SbcXq));
        let mut only = RemoteCaps::default();
        only.add_vendor(5, &info);
        assert_eq!(only.best(), None);
        assert_eq!(choose(&only, Some(CodecKind::FastStream), false).unwrap().kind, CodecKind::FastStream);

        let c = caps.configuration(CodecKind::FastStream, 48000, 2, 16).unwrap();
        assert_eq!(c.remote_seid, 5);
        assert_eq!(c.request, ConfigRequest::Vendor(vec![0x0A, 0, 0, 0, 0x01, 0x00, 0x01, 0x01]));
        let c = caps.configuration(CodecKind::FastStream, 44100, 1, 16).unwrap();
        assert_eq!(c.request, ConfigRequest::Vendor(vec![0x0A, 0, 0, 0, 0x01, 0x00, 0x01, 0x02]));
        assert!(caps.configuration(CodecKind::FastStream, 32000, 2, 16).is_err());
        assert_eq!(caps.pick_faststream_sample_rate(44100), 44100);
        assert_eq!(caps.pick_faststream_sample_rate(96000), 48000);

        // 44.1 kHz only
        let mut caps = RemoteCaps::default();
        caps.add_vendor(5, &[0x0A, 0, 0, 0, 0x01, 0x00, 0x01, 0x02]);
        assert_eq!(caps.pick_faststream_sample_rate(48000), 44100);
        assert!(caps.configuration(CodecKind::FastStream, 48000, 2, 16).is_err());

        // Voice only, no rate, too short: ignored; aptX LL (same vendor) is not FastStream
        for bad in [
            &[0x0A, 0, 0, 0, 0x01, 0x00, 0x02, 0x20][..],
            &[0x0A, 0, 0, 0, 0x01, 0x00, 0x01, 0x20],
            &[0x0A, 0, 0, 0, 0x01, 0x00, 0x01],
        ] {
            let mut caps = RemoteCaps::default();
            assert!(matches!(caps.add_vendor(5, bad), VendorCapability::Ignored(CodecKind::FastStream, _)));
            assert!(!caps.has(CodecKind::FastStream));
        }
        let mut caps = RemoteCaps::default();
        assert_eq!(
            caps.add_vendor(6, &[0x0A, 0, 0, 0, 0x02, 0x00, 0x32, 0x00]),
            VendorCapability::Taken(CodecKind::AptxLl)
        );
        assert!(!caps.has(CodecKind::FastStream));

        // Fallback from FastStream goes to the best codec
        let mut caps = RemoteCaps::default();
        caps.add_sbc(1);
        let c = choose(&caps, Some(CodecKind::FastStream), true).unwrap();
        assert_eq!((c.kind, c.replaced), (CodecKind::Sbc, Some((CodecKind::FastStream, Unavailable::NotSupported))));

        // The local SEP: vendor header, music direction, 44.1 + 48 kHz
        let ep = local_endpoints().into_iter().find(|e| e.kind == CodecKind::FastStream).unwrap();
        assert_eq!(ep.caps, vec![0x0A, 0, 0, 0, 0x01, 0x00, 0x01, 0x03]);
        assert_eq!(ep.config, vec![0x0A, 0, 0, 0, 0x01, 0x00, 0x01, 0x01]);
        assert_eq!(CodecKind::from_key("faststream"), Some(CodecKind::FastStream));
    }

    #[test]
    fn opus_caps_and_configuration() {
        let mut caps = RemoteCaps::default();
        caps.add_sbc(1);
        caps.add_aac(2);
        // Android's sink capabilities: 48 kHz, 20 ms, stereo
        let r = caps.add_vendor(5, &[0xE0, 0, 0, 0, 0x01, 0x00, 0x92]);
        assert_eq!(r, VendorCapability::Taken(CodecKind::Opus));
        if CodecKind::Opus.available() {
            assert_eq!(caps.best(), Some(CodecKind::Opus));
        }
        assert_eq!(caps.opus_stream(2), (20, 2));
        // No mono on the sink: mono input goes out as stereo
        assert_eq!(caps.opus_stream(1), (20, 2));
        let c = caps.configuration(CodecKind::Opus, 48000, 2, 16).unwrap();
        assert_eq!(c.remote_seid, 5);
        assert_eq!(c.request, ConfigRequest::Vendor(vec![0xE0, 0, 0, 0, 0x01, 0x00, 0x92]));
        assert_eq!(
            caps.configuration(CodecKind::Opus, 44100, 2, 16),
            Err(ConfigError::SampleRate(CodecKind::Opus, 44100))
        );
        // Opus is above the aptX family in Auto's order (issue #86)
        caps.add_vendor(3, &[0x4F, 0, 0, 0, 0x01, 0x00, 0x22]);
        if CodecKind::Opus.available() {
            assert_eq!(caps.best(), Some(CodecKind::Opus));
        }

        // PipeWire's capabilities: 10 + 20 ms, mono / stereo / dual mono
        let mut pw = RemoteCaps::default();
        pw.add_vendor(3, &[0xE0, 0, 0, 0, 0x01, 0x00, 0x9F]);
        assert_eq!(pw.opus_stream(1), (20, 1));
        let c = pw.configuration(CodecKind::Opus, 48000, 1, 16).unwrap();
        assert_eq!(c.request, ConfigRequest::Vendor(vec![0xE0, 0, 0, 0, 0x01, 0x00, 0x91]));
        // 10 ms only
        let mut short = RemoteCaps::default();
        short.add_vendor(3, &[0xE0, 0, 0, 0, 0x01, 0x00, 0x8A]);
        assert_eq!(short.opus_stream(2), (10, 2));
        let c = short.configuration(CodecKind::Opus, 48000, 2, 16).unwrap();
        assert_eq!(c.request, ConfigRequest::Vendor(vec![0xE0, 0, 0, 0, 0x01, 0x00, 0x8A]));

        // Unusable: no 48 kHz, no duration, dual mono only, too short
        let bad: [&[u8]; 4] = [
            &[0xE0, 0, 0, 0, 0x01, 0x00, 0x12],
            &[0xE0, 0, 0, 0, 0x01, 0x00, 0x82],
            &[0xE0, 0, 0, 0, 0x01, 0x00, 0x94],
            &[0xE0, 0, 0, 0, 0x01, 0x00],
        ];
        for info in bad {
            let mut c = RemoteCaps::default();
            assert!(matches!(c.add_vendor(3, info), VendorCapability::Ignored(CodecKind::Opus, _)), "{info:02X?}");
            assert!(!c.has(CodecKind::Opus));
        }
    }

    #[test]
    fn opus_local_endpoint() {
        let eps = local_endpoints();
        let Some(ep) = eps.iter().find(|e| e.kind == CodecKind::Opus) else {
            assert!(!CodecKind::Opus.available());
            return;
        };
        assert_eq!(ep.codec_type, CODEC_TYPE_VENDOR);
        assert_eq!(ep.caps, vec![0xE0, 0, 0, 0, 0x01, 0x00, 0x9B]);
        assert_eq!(ep.config, vec![0xE0, 0, 0, 0, 0x01, 0x00, 0x92]);
        // BTstack's static endpoint pool (MAX_NR_AVDTP_STREAM_ENDPOINTS)
        assert!(eps.len() <= 12);
    }

    #[test]
    fn sink_endpoints_fit_beside_the_source_and_have_decoders_only() {
        // The codecs with a sink endpoint are the tool's
        for kind in CodecKind::ALL {
            assert_eq!(negotiation(kind).sink_endpoint().is_some(), SINK_CODECS.contains(&kind), "{kind}");
        }
        let sinks = sink_endpoints();
        // MAX_NR_AVDTP_STREAM_ENDPOINTS: 12 source slots, then the sink's
        assert!(local_endpoints().len() <= 12 && sinks.len() <= 11);
        for ep in &sinks {
            assert!(SINK_CODECS.contains(&ep.kind), "{}", ep.kind);
            assert!(ep.caps.len() <= 40 && ep.config.is_empty());
        }
        for kind in [CodecKind::AptxAdaptive, CodecKind::SbcXq] {
            assert!(!sinks.iter().any(|e| e.kind == kind), "{kind}");
        }
        let sbc = &sinks[0];
        assert_eq!((sbc.kind, sbc.caps.as_slice()), (CodecKind::Sbc, &[0xFF, 0xFF, 2, 250][..]));
    }

    #[test]
    fn the_sink_tool_offers_all_but_googles_opus_by_default_and_sbc_always() {
        let default = sink_default_codecs();
        assert!(!default.contains(&CodecKind::Opus));
        assert!(default.contains(&CodecKind::Opus05) && default.contains(&CodecKind::Sbc));
        assert_eq!(default.len(), SINK_CODECS.len() - 1);
        // Keys in any order and case, repeats: SINK_CODECS' order, SBC added
        assert_eq!(
            sink_codecs_from_keys(&["aptxhd", "OPUS", " aac ", "aptxhd", ""]).unwrap(),
            vec![CodecKind::Sbc, CodecKind::Aac, CodecKind::AptxHd, CodecKind::Opus]
        );
        assert_eq!(sink_codecs_from_keys::<&str>(&[]).unwrap(), vec![CodecKind::Sbc]);
        // Not a codec the tool decodes, or none at all
        assert_eq!(sink_codecs_from_keys(&["sbc", "aptxad"]), Err("aptxad".to_string()));
        assert_eq!(sink_codecs_from_keys(&["sbcxq"]), Err("sbcxq".to_string()));
        assert_eq!(sink_codecs_from_keys(&["mp3"]), Err("mp3".to_string()));
        assert_eq!(
            sink_codecs(&[CodecKind::Ldac, CodecKind::Ssc]),
            vec![CodecKind::Sbc, CodecKind::Ssc, CodecKind::Ldac]
        );
    }

    /// PipeWire's opus_05 sink SEP (codec_fill_caps): stereo at front left +
    /// right, every frame duration, no bit rate limit, no return channel
    fn pipewire_opus05(main_channels: u8, frames: u8, bitrate: u16, bidi_channels: u8) -> Vec<u8> {
        use codec_opus::a2dp::opus05_direction;
        let mut info = vec![0xF1, 0x05, 0, 0, 0x05, 0x10];
        info.extend_from_slice(&opus05_direction(main_channels, 0, 0x3, frames, bitrate));
        info.extend_from_slice(&opus05_direction(bidi_channels, 0, if bidi_channels > 0 { 0x3 } else { 0 }, 0x1F, 0));
        info
    }

    #[test]
    fn opus05_caps_and_configuration() {
        let mut caps = RemoteCaps::default();
        caps.add_sbc_caps(1, sbc_all());
        let r = caps.add_vendor(6, &pipewire_opus05(2, 0x1F, 0, 0));
        assert_eq!(r, VendorCapability::Taken(CodecKind::Opus05));
        assert!(caps.has(CodecKind::Opus05));
        // Never Auto's choice
        assert_eq!(caps.best(), Some(CodecKind::SbcXq));
        let mut only = RemoteCaps::default();
        only.add_vendor(6, &pipewire_opus05(2, 0x1F, 0, 0));
        assert_eq!(only.best(), None);
        if CodecKind::Opus05.available() {
            assert_eq!(choose(&only, Some(CodecKind::Opus05), false).unwrap().kind, CodecKind::Opus05);
        }

        // 10 ms, stereo (mono input too), 312 * 1024 bps, no return channel
        assert_eq!(caps.opus05_stream(), (10, 2));
        assert_eq!(caps.opus_params(CodecKind::Opus05, 1), (10, 2, 312 * 1024));
        let mut want = vec![0xF1, 0x05, 0, 0, 0x05, 0x10, 2, 1, 0x03, 0, 0, 0, 0x04, 0x38, 0x01];
        want.resize(24, 0);
        for ch in [2, 1] {
            let c = caps.configuration(CodecKind::Opus05, 48000, ch, 16).unwrap();
            assert_eq!(c.remote_seid, 6);
            assert_eq!(c.request, ConfigRequest::Vendor(want.clone()));
        }
        assert_eq!(
            caps.configuration(CodecKind::Opus05, 44100, 2, 16),
            Err(ConfigError::SampleRate(CodecKind::Opus05, 44100))
        );

        // 20 ms only with a 128-unit limit; a mono-only sink
        let vendor_info = |caps: &RemoteCaps| match caps.configuration(CodecKind::Opus05, 48000, 2, 16).unwrap().request
        {
            ConfigRequest::Vendor(v) => v,
            r => panic!("{r:?}"),
        };
        let mut c20 = RemoteCaps::default();
        c20.add_vendor(6, &pipewire_opus05(2, 0x08, 128, 0));
        assert_eq!(c20.opus_params(CodecKind::Opus05, 2), (20, 2, 128 * 1024));
        let v = vendor_info(&c20);
        assert_eq!((v[12], u16::from_le_bytes([v[13], v[14]])), (0x08, 128));
        let mut mono = RemoteCaps::default();
        mono.add_vendor(6, &pipewire_opus05(1, 0x04, 1000, 0));
        assert_eq!(&vendor_info(&mono)[6..15], &[1, 0, 0, 0, 0, 0, 0x04, 0x38, 0x01]);

        // PipeWire's duplex SEP is taken only when there is no other
        let mut both = RemoteCaps::default();
        both.add_vendor(7, &pipewire_opus05(2, 0x1F, 0, 2));
        assert_eq!(both.sep(CodecKind::Opus05), Some(RemoteSep { seid: 7 }));
        both.add_vendor(6, &pipewire_opus05(8, 0x1F, 0, 0));
        both.add_vendor(8, &pipewire_opus05(2, 0x1F, 0, 2));
        assert_eq!(both.sep(CodecKind::Opus05), Some(RemoteSep { seid: 6 }));
        let v = vendor_info(&both);
        assert_eq!((v[6], v[15]), (2, 0));

        // Unusable: no channel, no 10 / 20 ms, too short; Android's Opus is not Opus 05
        let bad = [
            pipewire_opus05(0, 0x1F, 0, 0),
            pipewire_opus05(2, 0x13, 0, 0),
            pipewire_opus05(2, 0x1F, 0, 0)[..15].to_vec(),
        ];
        for info in bad {
            let mut c = RemoteCaps::default();
            assert!(matches!(c.add_vendor(3, &info), VendorCapability::Ignored(CodecKind::Opus05, _)), "{info:02X?}");
            assert!(!c.has(CodecKind::Opus05));
        }
        let mut android = RemoteCaps::default();
        android.add_vendor(5, &[0xE0, 0, 0, 0, 0x01, 0x00, 0x92]);
        assert!(android.has(CodecKind::Opus) && !android.has(CodecKind::Opus05));
        assert_eq!(android.opus_params(CodecKind::Opus, 2), (20, 2, 0));
        assert_eq!(CodecKind::from_key("opus05"), Some(CodecKind::Opus05));
        assert_eq!(CodecKind::Opus05.name(), "Opus 05");
        assert!(CodecKind::Opus05.is_opus());
    }

    #[test]
    fn opus05_local_endpoint() {
        let eps = local_endpoints();
        let Some(ep) = eps.iter().find(|e| e.kind == CodecKind::Opus05) else {
            assert!(!CodecKind::Opus05.available());
            return;
        };
        assert_eq!(ep.codec_type, CODEC_TYPE_VENDOR);
        let mut caps = vec![0xF1, 0x05, 0, 0, 0x05, 0x10, 2, 0, 0x03, 0, 0, 0, 0x0C, 0, 0];
        caps.resize(24, 0);
        assert_eq!(ep.caps, caps);
        let mut config = vec![0xF1, 0x05, 0, 0, 0x05, 0x10, 2, 1, 0x03, 0, 0, 0, 0x04, 0x38, 0x01];
        config.resize(24, 0);
        assert_eq!(ep.config, config);
        // BTstack's static endpoint pool (MAX_NR_AVDTP_STREAM_ENDPOINTS)
        assert!(eps.len() <= 12);
    }

    #[test]
    fn aptx_rates() {
        let mut caps = RemoteCaps::default();
        caps.add_vendor(3, &[0x4F, 0, 0, 0, 0x01, 0x00, 0x22]);
        assert_eq!(caps.pick_aptx_sample_rate(CodecKind::Aptx, 48000), 44100);
        assert_eq!(caps.pick_aptx_sample_rate(CodecKind::Aptx, 96000), 44100);
        assert!(caps.configuration(CodecKind::Aptx, 48000, 2, 16).is_err());
    }

    /// The B&W Px7 S2e's aptX Adaptive capabilities (upstream's
    /// spec/px7s2e-a2dp-caps.md): an R1 sink, 48 + 44.1 kHz, stereo + joint
    /// stereo, vendor-tuned target latencies with HQ 0
    const PX7_S2E_APTXAD: [u8; 40] = [
        0xD7, 0, 0, 0, 0xAD, 0, 0x19, 0x0A, 0x37, 0x6A, 0, 0xAF, 0x64, 0x4B, 0, 0, 0xAA, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];

    /// An R2 sink's capabilities with features `features`
    fn r2_aptxad(features: u32) -> Vec<u8> {
        let mut info = PX7_S2E_APTXAD.to_vec();
        info[6] = 0x18 | 0x20;
        info[15] = 1;
        info[16..20].copy_from_slice(&features.to_le_bytes());
        info[20..24].copy_from_slice(&[0x02, 0x03, 0x03, 0x03]);
        info[24..26].copy_from_slice(&[0x00, 0xAA]);
        info
    }

    #[test]
    fn aptx_adaptive_caps_and_configuration() {
        use codec_aptx_adaptive::a2dp::{APTXAD_R2_DATA, APTXAD_RATE, APTXAD_RATE_48000};
        if !CodecKind::AptxAdaptive.available() {
            let mut caps = RemoteCaps::default();
            assert_eq!(caps.add_vendor(9, &PX7_S2E_APTXAD), VendorCapability::AptxAdaptive);
            assert!(caps.aptx_adaptive() && !caps.has(CodecKind::AptxAdaptive));
            // Not read: not a SEP to ask either
            assert!(caps.ignored.is_empty() && !caps.offered(CodecKind::AptxAdaptive));
            return;
        }
        // BTstack cuts the 40 bytes to 30: all that is used is there
        for info in [&PX7_S2E_APTXAD[..], &PX7_S2E_APTXAD[..30]] {
            let mut caps = RemoteCaps::default();
            caps.add_sbc(1);
            assert_eq!(caps.add_vendor(9, info), VendorCapability::Taken(CodecKind::AptxAdaptive));
            assert!(caps.aptx_adaptive() && caps.has(CodecKind::AptxAdaptive));
            assert!(!caps.aptxad_r2());
            // Auto's choice above SBC (issue #86)
            assert_eq!(caps.best(), Some(CodecKind::AptxAdaptive));
            // Upstream's verified configuration for the Px7 S2e: 48 kHz from
            // a host encoder (0x12), stereo, the sink's latencies with LL0
            // raised to 80 ms and the zero HQ byte to 200 ms
            let c = caps.configuration(CodecKind::AptxAdaptive, 48000, 2, 24).unwrap();
            assert_eq!(c.remote_seid, 9);
            let mut want = vec![0xD7, 0, 0, 0, 0xAD, 0, 0x12, 0x02, 0x50, 0x6A, 0x64, 0xAF, 0x64, 0x4B, 0, 0, 0xAA];
            want.resize(40, 0);
            assert_eq!(c.request, ConfigRequest::Vendor(want));
            assert_eq!(
                caps.configuration(CodecKind::AptxAdaptive, 44100, 2, 24),
                Err(ConfigError::SampleRate(CodecKind::AptxAdaptive, 44100))
            );
        }

        // Source-timed when asked for: without the host source type
        let mut r2 = RemoteCaps::default();
        r2.add_vendor(9, &r2_aptxad(0x0F00_0000)[..30]);
        let host = r2.configuration(CodecKind::AptxAdaptive, 48000, 2, 24).unwrap();
        assert!(!host.aptxad_source_timed());
        let asks = Asks { aptxad_source_timed: true, ..Asks::default() };
        let source =
            r2.configuration_with(CodecKind::AptxAdaptive, 48000, 2, 24, asks, sbc::SbcParams::default()).unwrap();
        assert!(source.aptxad_source_timed());
        let ConfigRequest::Vendor(info) = source.request else { panic!("not a vendor configuration") };
        assert_eq!(info[APTXAD_RATE], APTXAD_RATE_48000);

        // R2 sinks get the source's own R2 block, whatever their features
        for features in [0x0F00_0000, 0x0F00_0003, 0x0F00_0017] {
            let mut caps = RemoteCaps::default();
            caps.add_vendor(4, &r2_aptxad(features)[..30]);
            assert!(caps.aptxad_r2());
            let ConfigRequest::Vendor(info) =
                caps.configuration(CodecKind::AptxAdaptive, 48000, 2, 24).unwrap().request
            else {
                panic!("not a vendor configuration")
            };
            assert_eq!(info.len(), 40);
            assert_eq!(info[6..8], [0x12, 0x02]);
            assert_eq!(info[8..27], APTXAD_R2_DATA);
            assert!(info[27..].iter().all(|&b| b == 0));
        }

        // 96 kHz: an R2 sink that lists it, asked for by the profile, high
        // quality; 0xA2 in the configuration (both rate bits, as a
        // Snapdragon phone sends it). Else 48 kHz.
        let mut r2 = RemoteCaps::default();
        r2.add_vendor(4, &r2_aptxad(0x0F00_0000)[..30]);
        assert!(r2.aptxad_96k());
        assert_eq!(r2.pick_aptxad_sample_rate(96000, Quality::High), 96000);
        assert_eq!(r2.pick_aptxad_sample_rate(96000, Quality::Mobile), 96000);
        assert_eq!(r2.pick_aptxad_sample_rate(96000, Quality::LowLatency), 48000);
        for wanted in [44100, 48000, 88200, 192000] {
            assert_eq!(r2.pick_aptxad_sample_rate(wanted, Quality::High), 48000, "{wanted}");
        }
        let ConfigRequest::Vendor(info) = r2.configuration(CodecKind::AptxAdaptive, 96000, 2, 24).unwrap().request
        else {
            panic!("not a vendor configuration")
        };
        assert_eq!(info[6..8], [0xA2, 0x02]);
        assert_eq!(info[8..27], APTXAD_R2_DATA);
        // Real sinks (issue #86): an EarFun Air Pro 4+ lists 0xD1 (0x80
        // only), a MOMENTUM 5 0x71 (0x20 only): both take 96 kHz, configured
        // 0xA2 either way, as Android does
        for byte6 in [0xD1, 0x71, 0xB1] {
            let mut info = r2_aptxad(0x0F00_0087);
            info[6] = byte6;
            let mut caps = RemoteCaps::default();
            caps.add_vendor(4, &info[..30]);
            assert!(caps.aptxad_96k(), "{byte6:#x}");
            assert_eq!(caps.listed_sample_rates(CodecKind::AptxAdaptive), [48000, 96000], "{byte6:#x}");
            assert_eq!(caps.aptxad_no_96k(Quality::High), None, "{byte6:#x}");
            assert_eq!(caps.pick_aptxad_sample_rate(96000, Quality::High), 96000, "{byte6:#x}");
            let ConfigRequest::Vendor(c) = caps.configuration(CodecKind::AptxAdaptive, 96000, 2, 24).unwrap().request
            else {
                panic!("not a vendor configuration")
            };
            assert_eq!(c[6..8], [0xA2, 0x02], "{byte6:#x}");
        }
        // An R2 sink without 96 kHz (a Bose QC Ultra's 0x51: 44.1 and 48 kHz
        // only), an R1 sink that lists it anyway: 48 kHz
        let mut no96 = r2_aptxad(0x0F00_0000);
        no96[6] = 0x51;
        let mut r1_96 = PX7_S2E_APTXAD;
        r1_96[6] |= 0xA0;
        assert_eq!(r2.aptxad_no_96k(Quality::High), None);
        assert!(r2.aptxad_no_96k(Quality::LowLatency).is_some_and(|w| w.contains("low latency")));
        for (info, why) in [(&no96[..30], "does not list"), (&r1_96[..], "R1")] {
            let mut caps = RemoteCaps::default();
            caps.add_vendor(4, info);
            assert!(!caps.aptxad_96k());
            // Not offered in the codec's settings either
            assert_eq!(caps.listed_sample_rates(CodecKind::AptxAdaptive), [48000], "{why}");
            assert!(caps.aptxad_no_96k(Quality::High).is_some_and(|w| w.contains(why)), "{why}");
            assert_eq!(caps.pick_aptxad_sample_rate(96000, Quality::High), 48000);
            assert_eq!(
                caps.configuration(CodecKind::AptxAdaptive, 96000, 2, 24),
                Err(ConfigError::SampleRate(CodecKind::AptxAdaptive, 96000))
            );
        }

        // Joint stereo only: configured as such
        let mut joint = RemoteCaps::default();
        let mut info = PX7_S2E_APTXAD;
        info[7] = 0x08;
        joint.add_vendor(2, &info);
        let ConfigRequest::Vendor(c) = joint.configuration(CodecKind::AptxAdaptive, 48000, 2, 24).unwrap().request
        else {
            panic!("not a vendor configuration")
        };
        assert_eq!(c[7], 0x08);

        // Unusable: no 48 kHz, mono / TWS only, shorter than the R1 layout
        let mut no48 = PX7_S2E_APTXAD;
        no48[6] = 0x09;
        let mut mono = PX7_S2E_APTXAD;
        mono[7] = 0x01;
        for info in [&no48[..], &mono[..], &PX7_S2E_APTXAD[..16]] {
            let mut c = RemoteCaps::default();
            assert!(
                matches!(c.add_vendor(3, info), VendorCapability::Ignored(CodecKind::AptxAdaptive, _)),
                "{info:02X?}"
            );
            assert!(c.aptx_adaptive() && !c.has(CodecKind::AptxAdaptive));
        }

        // aptX asked for, aptX Adaptive the only aptX: said so
        let mut only = RemoteCaps::default();
        only.add_sbc(1);
        only.add_vendor(9, &PX7_S2E_APTXAD);
        assert_eq!(
            choose(&only, Some(CodecKind::Aptx), false),
            Err(Some((CodecKind::Aptx, Unavailable::AdaptiveOnly)))
        );
        assert_eq!(choose(&only, Some(CodecKind::AptxAdaptive), false).unwrap().kind, CodecKind::AptxAdaptive);
        assert_eq!(CodecKind::from_key("aptxad"), Some(CodecKind::AptxAdaptive));
    }

    /// SSC codec information with `flags`
    fn ssc_info(flags: u8) -> Vec<u8> {
        vec![0x75, 0, 0, 0, 0x03, 0x01, flags]
    }

    #[test]
    fn ssc_caps_and_configuration() {
        let kind = CodecKind::Ssc;
        if !kind.available() {
            return;
        }
        let request = |caps: &RemoteCaps, rate, bits| caps.configuration(kind, rate, 2, bits).map(|c| c.request);
        let vendor = |flags| Ok(ConfigRequest::Vendor(ssc_info(flags)));
        // A sink with every mode
        let mut all = RemoteCaps::default();
        all.add_sbc(1);
        assert_eq!(all.add_vendor(5, &ssc_info(0x3E)), VendorCapability::Taken(kind));
        assert_eq!(all.sep(kind), Some(RemoteSep { seid: 5 }));
        assert_eq!(all.listed_sample_rates(kind), vec![44100, 48000, 96000]);
        assert_eq!(all.listed_bit_depths(kind), vec![16, 24]);
        assert!(all.ssc_unlimited());
        // One mode per configuration, the unlimited flag echoed
        assert_eq!(request(&all, 44100, 16), vendor(0x28));
        assert_eq!(request(&all, 48000, 16), vendor(0x18));
        assert_eq!(request(&all, 48000, 24), vendor(0x0C));
        assert_eq!(request(&all, 96000, 24), vendor(0x0A));
        assert_eq!(request(&all, 44100, 24), Err(ConfigError::BitDepth(kind, 24)));
        assert_eq!(request(&all, 96000, 16), Err(ConfigError::BitDepth(kind, 16)));
        assert_eq!(request(&all, 88200, 24), Err(ConfigError::SampleRate(kind, 88200)));
        // 48 kHz is HiFi unless 16-bit is asked for
        assert_eq!((all.ssc_bits(48000, false), all.ssc_bits(48000, true)), (24, 16));
        assert_eq!((all.ssc_bits(44100, false), all.ssc_bits(96000, true)), (16, 24));
        for rate in [44100, 48000, 96000] {
            assert_eq!(all.pick_ssc_sample_rate(rate), rate);
        }
        assert_eq!(all.pick_ssc_sample_rate(88200), 48000);

        // 44.1 kHz only, without the unlimited flag
        let mut plain = RemoteCaps::default();
        plain.add_vendor(2, &ssc_info(0x20));
        assert_eq!(plain.listed_sample_rates(kind), vec![44100]);
        assert_eq!(plain.listed_bit_depths(kind), vec![16]);
        assert!(!plain.ssc_unlimited());
        assert_eq!(plain.pick_ssc_sample_rate(48000), 44100);
        assert_eq!(request(&plain, 44100, 16), vendor(0x20));
        assert_eq!(request(&plain, 48000, 16), Err(ConfigError::SampleRate(kind, 48000)));
        // Its settings not held to the list: every mode
        assert_eq!(plain.unlisted(kind).listed_sample_rates(kind), vec![44100, 48000, 96000]);

        // HiFi only: 48 kHz is 24-bit even when 16-bit is asked for
        let mut hifi = RemoteCaps::default();
        hifi.add_vendor(2, &ssc_info(0x0C));
        assert_eq!((hifi.listed_sample_rates(kind), hifi.ssc_bits(48000, true)), (vec![48000], 24));
        assert_eq!(request(&hifi, 48000, 16), Err(ConfigError::BitDepth(kind, 16)));
        // UHQ listed with the flag that asks not to be sent it
        let mut no_uhq = RemoteCaps::default();
        no_uhq.add_vendor(2, &ssc_info(0x2F));
        assert_eq!(no_uhq.listed_sample_rates(kind), vec![44100, 48000]);
        assert_eq!(request(&no_uhq, 96000, 24), Err(ConfigError::SampleRate(kind, 96000)));
        assert_eq!(no_uhq.unlisted(kind).listed_sample_rates(kind), vec![44100, 48000, 96000]);

        // Unusable: no mode BlueCaster streams (the old 96 kHz mode alone), too short
        for info in [ssc_info(0x80), ssc_info(0x09), ssc_info(0x3E)[..6].to_vec()] {
            let mut c = RemoteCaps::default();
            assert!(matches!(c.add_vendor(3, &info), VendorCapability::Ignored(CodecKind::Ssc, _)), "{info:02X?}");
            assert!(!c.has(kind));
        }
        assert_eq!(CodecKind::from_key("ssc"), Some(kind));
        assert_eq!(kind.name(), "SSC");
        assert!(!CodecKind::AUTO_PRIORITY.contains(&kind));
    }

    /// A codec whose encoder is not built in is read as it was before its
    /// family read it (`cargo test -p codec --no-default-features`)
    #[test]
    fn codecs_not_built_in_are_read_as_before() {
        use CodecKind::*;
        // SSC: ignored, its SEP the one to ask
        let mut caps = RemoteCaps::default();
        let taken = caps.add_vendor(5, &ssc_info(0x3E));
        if Ssc.available() {
            assert_eq!(taken, VendorCapability::Taken(Ssc));
        } else {
            assert_eq!(taken, VendorCapability::Ignored(Ssc, "no 44.1 / 48 / 96 kHz mode"));
            assert_eq!(caps.ignored, [(Ssc, RemoteSep { seid: 5 })]);
            assert!(!caps.has(Ssc) && caps.listed_sample_rates(Ssc).is_empty());
            assert_eq!(caps.forcing(Ssc), None);
        }
        // The aptX family: taken (or ignored when mono) and listed whether
        // built in or not, never chosen when not
        let mut caps = RemoteCaps::default();
        caps.add_sbc(1);
        assert_eq!(caps.add_vendor(2, &[0x4F, 0, 0, 0, 0x01, 0x00, 0x22]), VendorCapability::Taken(Aptx));
        assert_eq!(
            caps.add_vendor(3, &[0xD7, 0, 0, 0, 0x24, 0x00, 0x21]),
            VendorCapability::Ignored(AptxHd, "no stereo")
        );
        assert_eq!(caps.add_vendor(4, &[0xD7, 0, 0, 0, 0x02, 0x00, 0x12, 0x00]), VendorCapability::Taken(AptxLl));
        assert!(caps.has(Aptx) && !caps.has(AptxHd) && caps.has(AptxLl));
        assert_eq!((caps.listed_sample_rates(Aptx), caps.listed_sample_rates(AptxLl)), (vec![44100], vec![48000]));
        if !Aptx.available() {
            assert_eq!(caps.best(), Some(Sbc));
            assert_eq!((caps.forcing(Aptx), caps.forcing(AptxHd)), (None, None));
            let aptx = |e: &LocalEndpoint| matches!(e.kind, Aptx | AptxHd | AptxLl);
            assert!(!local_endpoints().iter().chain(&sink_endpoints()).any(aptx));
        }
        // AAC: taken and listed whether built in or not, never chosen when
        // not
        let mut caps = RemoteCaps::default();
        caps.add_sbc(1);
        caps.add_raw(2, CODEC_TYPE_AAC, &[0xC0, 0x01, 0x8C, 0x84, 0xE2, 0x00]);
        assert!(caps.has(Aac) && caps.aac_caps().is_some());
        assert_eq!(caps.listed_sample_rates(Aac), [44100, 48000]);
        if !Aac.available() {
            assert_eq!(caps.best(), Some(Sbc));
            assert_eq!(caps.forcing(Aac), None);
            assert!(local_endpoints().iter().chain(&sink_endpoints()).all(|e| e.kind != Aac));
        }
        // LDAC: taken and listed whether built in or not, never chosen when
        // not
        let mut caps = RemoteCaps::default();
        caps.add_sbc(1);
        assert_eq!(caps.add_vendor(4, &[0x2D, 0x01, 0, 0, 0xAA, 0x00, 0x30, 0x07]), VendorCapability::Taken(Ldac));
        assert!(caps.has(Ldac));
        assert_eq!(caps.listed_sample_rates(Ldac), [44100, 48000]);
        assert_eq!(caps.pick_ldac_sample_rate(96000), 48000);
        if !Ldac.available() {
            assert_eq!(caps.best(), Some(Sbc));
            assert_eq!(caps.forcing(Ldac), None);
            assert!(local_endpoints().iter().all(|e| e.kind != Ldac));
        }
        // LHDC V5: ignored, as SSC
        let mut caps = RemoteCaps::default();
        let realme = [0x3A, 0x05, 0x00, 0x00, 0x35, 0x4C, 0x35, 0x06, 0x11, 0xF7, 0x80];
        let taken = caps.add_vendor(4, &realme);
        if LhdcV5.available() {
            assert_eq!(taken, VendorCapability::Taken(LhdcV5));
        } else {
            assert_eq!(taken, VendorCapability::Ignored(LhdcV5, "version / frame length / rates"));
            assert_eq!(caps.ignored, [(LhdcV5, RemoteSep { seid: 4 })]);
            assert!(!caps.has(LhdcV5) && caps.listed_sample_rates(LhdcV5).is_empty());
            assert_eq!((caps.lhdcv5_rates(), caps.lhdcv5_lists_low_latency()), (0, false));
            assert_eq!(caps.forcing(LhdcV5), None);
        }
        // Opus and Opus 05: taken and listed whether built in or not, never
        // chosen when not
        let mut caps = RemoteCaps::default();
        caps.add_sbc(1);
        assert_eq!(caps.add_vendor(5, &[0xE0, 0, 0, 0, 0x01, 0x00, 0x92]), VendorCapability::Taken(Opus));
        assert_eq!(caps.add_vendor(6, &pipewire_opus05(2, 0x1F, 0, 0)), VendorCapability::Taken(Opus05));
        assert!(caps.has(Opus) && caps.has(Opus05));
        assert_eq!((caps.listed_sample_rates(Opus), caps.listed_sample_rates(Opus05)), (vec![48000], vec![48000]));
        assert_eq!(caps.opus_params(Opus05, 2), (10, 2, 312 * 1024));
        if !Opus.available() {
            assert_eq!(caps.best(), Some(Sbc));
            assert_eq!((caps.forcing(Opus), caps.forcing(Opus05)), (None, None));
            assert!(local_endpoints().iter().chain(&sink_endpoints()).all(|e| !e.kind.is_opus()));
        }
    }

    #[test]
    fn ssc_local_endpoint() {
        let eps = local_endpoints();
        let Some(ep) = eps.iter().find(|e| e.kind == CodecKind::Ssc) else {
            assert!(!CodecKind::Ssc.available());
            return;
        };
        assert_eq!(ep.codec_type, CODEC_TYPE_VENDOR);
        assert_eq!(ep.caps, ssc_info(0x3E));
        assert_eq!(ep.config, ssc_info(0x28));
    }

    #[test]
    fn developer_codecs_left_out_as_not_offered() {
        use CodecKind::*;
        let developer: Vec<_> = CodecKind::ALL.into_iter().filter(|k| k.developer_only()).collect();
        assert_eq!(developer, [Opus05]);
        let mut caps = RemoteCaps::default();
        caps.add_sbc(1);
        caps.add_vendor(2, &pipewire_opus05(2, 0x1F, 0, 0));
        let ignored = RemoteCaps { ignored: vec![(Opus05, RemoteSep { seid: 3 })], ..caps.clone() };
        let without = ignored.without_developer_codecs();
        assert!(!without.has(Opus05) && without.has(Sbc));
        let mut buds = RemoteCaps::default();
        buds.add_sbc(1);
        buds.add_vendor(2, &ssc_info(0x3E));
        // SSC: never Auto's choice, and kept outside developer mode (taken
        // only with its encoder built in)
        assert_eq!(choose(&buds, None, true).unwrap().kind, Sbc);
        let buds = buds.without_developer_codecs();
        assert_eq!(buds.has(Ssc), Ssc.available());
        assert_eq!(buds.offer(Ssc).is_some(), Ssc.available());
        assert!(buds.has(Sbc));
        assert!(without.ignored.is_empty());
        assert_eq!(choose(&without, None, true).unwrap().kind, Sbc);
    }

    #[test]
    fn aptx_adaptive_local_endpoint() {
        let eps = local_endpoints();
        let ep = eps.iter().find(|e| e.kind == CodecKind::AptxAdaptive);
        if !CodecKind::AptxAdaptive.available() {
            assert!(ep.is_none());
            return;
        }
        let ep = ep.unwrap();
        assert_eq!(ep.codec_type, CODEC_TYPE_VENDOR);
        // 48 kHz host source, stereo + joint stereo, the R1 block
        let mut caps = vec![0xD7, 0, 0, 0, 0xAD, 0, 0x12, 0x0A, 0x50, 0x64, 0x64, 0x64, 0xFF, 0xFF, 0, 0, 0xAA];
        caps.resize(40, 0);
        assert_eq!(ep.caps, caps);
        assert_eq!(ep.config[6..8], [0x12, 0x02]);
        assert_eq!(ep.config.len(), 40);
        // BTstack's endpoint pool and the shim's buffers (btstack_config.h,
        // shim.c) hold them all
        assert!(eps.len() <= 12);
        assert!(eps.iter().all(|e| e.caps.len() <= 40 && e.config.len() <= 40));
    }
}
