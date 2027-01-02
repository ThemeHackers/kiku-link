//! The server of a unicast sink (this PC as an LE Audio speaker, a developer
//! tool): the values of PACS and ASCS, two Sink ASEs and what a source does
//! with them. Neither stack nor thread is in here: each call gives back what
//! is to be done, in order ([`SinkAct`]), so both Bluetooth stacks run the
//! same server.
//!
//! LC3 at 16, 24, 32 and 48 kHz, 7.5 and 10 ms, 1 or 2 channels, 26 to 155
//! octets. The writes of the ASE Control Point (Config Codec, Config QoS,
//! Enable, Update Metadata, Disable, Release) move the ASEs; the source's CIS
//! is taken for an ASE that is Enabling.

use crate::defs::{
    AD_APPEARANCE, AD_FLAGS, AD_NAME_COMPLETE, AD_SERVICE_DATA_UUID16, AD_UUID16_COMPLETE, ASE_REASON_CODEC_ID,
    ASE_REASON_CODEC_SPECIFIC_CONFIGURATION, ASE_REASON_FRAMING, ASE_REASON_INVALID_ASE_CIS_MAPPING,
    ASE_REASON_MAX_SDU_SIZE, ASE_REASON_MAX_TRANSPORT_LATENCY, ASE_REASON_NONE, ASE_REASON_PHY,
    ASE_REASON_PRESENTATION_DELAY, ASE_REASON_SDU_INTERVAL, ASE_RESP_INVALID_ASE_ID, ASE_RESP_INVALID_ASE_STATE,
    ASE_RESP_INVALID_CONFIG_PARAMETER, ASE_RESP_REJECTED_METADATA, ASE_RESP_SUCCESS,
    ASE_RESP_UNSUPPORTED_AUDIO_CAPABILITIES, ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_RESP_UNSUPPORTED_METADATA,
    AseState, CFG_CHANNEL_ALLOCATION, CFG_FRAME_BLOCKS_PER_SDU, CFG_FRAME_DURATION, CFG_OCTETS_PER_FRAME,
    CFG_SAMPLING_FREQUENCY, CODING_FORMAT_LC3, CONTEXT_CONVERSATIONAL, CONTEXT_GAME, CONTEXT_MEDIA,
    CONTEXT_UNSPECIFIED, LOCATION_FRONT_LEFT, LOCATION_FRONT_RIGHT, META_STREAMING_CONTEXTS, PHY_1M, PHY_2M,
    UUID_SERVICE_ASCS, UUID_SERVICE_CAS, UUID_SERVICE_PACS, sf_code_to_hz,
};
use crate::ltv;
use crate::pacs_ascs::{
    ConfigCodec, ConfigQos, CpOperation, CpResponseEntry, cp_refusal, cp_response_bytes, parse_cp_operation,
    sink_pac_value,
};

/// The sink's advertising name: the same as the Classic name, so a phone
/// shows one dual-mode device with LE Audio rather than two (BlueCaster and
/// BlueCaster LE), and the name fits with flags and ASCS/CAS service data in
/// the 31-byte legacy advertising data
pub const SINK_NAME: &str = "BlueCaster";

/// GAP Appearance while the tool is on: Generic Wearable Audio Device.
/// Android maps it to an Audio CoD with its LE Audio service bit, so the
/// phone treats the PC as an LE Audio device, not as a computer.
pub const SINK_APPEARANCE: u16 = 0x0940;

/// The Sink ASEs of the server
pub const SINK_ASES: usize = 2;

/// The audio contexts the sink supports (and advertises)
const SUPPORTED_CONTEXTS: u16 = CONTEXT_MEDIA | CONTEXT_UNSPECIFIED | CONTEXT_CONVERSATIONAL | CONTEXT_GAME;

/// Octets per LC3 frame the PAC lists
const MIN_OCTETS: u16 = 26;
const MAX_OCTETS: u16 = 155;

/// The longest presentation delay the ASEs list
const PRESENTATION_DELAY_MAX_US: u32 = 40_000;

/// ATT error codes: not a value of this server, or not to be written
const READ_NOT_PERMITTED: u8 = 0x02;
const WRITE_NOT_PERMITTED: u8 = 0x03;

/// One ASE (one stream) of the configured sink
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeSinkStream {
    /// Channels of the ASE (1 or 2)
    pub channels: u8,
    /// Audio locations of the channels, channel n = bit n
    pub allocation: u32,
    /// Octets per codec frame and channel
    pub octets: u16,
}

/// The codec configuration of the sink's ASEs
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeSinkConfig {
    pub sample_rate: u32,
    /// 7500 or 10000
    pub frame_us: u32,
    /// One entry per ASE, in ASE id order (stream index = position)
    pub streams: Vec<LeSinkStream>,
}

/// One Sink ASE of the module
#[derive(Debug, Clone)]
struct SinkAse {
    id: u8,
    state: AseState,
    // Codec Configured
    sample_rate: u32,
    frame_us: u32,
    channels: u8,
    allocation: u32,
    octets: u16,
    config: Vec<u8>,
    // QoS Configured
    cig_id: u8,
    cis_id: u8,
    sdu_interval_us: u32,
    framing: u8,
    phy: u8,
    max_sdu: u16,
    rtn: u8,
    max_latency_ms: u16,
    presentation_delay_us: u32,
    // Enabling / Streaming / Disabling
    metadata: Vec<u8>,
    cis_handle: Option<u16>,
    /// The CIS this ASE used, until its disconnection is reported
    closing_cis: Option<u16>,
}

impl SinkAse {
    fn new(id: u8) -> SinkAse {
        SinkAse {
            id,
            state: AseState::Idle,
            sample_rate: 0,
            frame_us: 0,
            channels: 0,
            allocation: 0,
            octets: 0,
            config: Vec::new(),
            cig_id: 0,
            cis_id: 0,
            sdu_interval_us: 0,
            framing: 0,
            phy: 0,
            max_sdu: 0,
            rtn: 0,
            max_latency_ms: 0,
            presentation_delay_us: 0,
            metadata: Vec::new(),
            cis_handle: None,
            closing_cis: None,
        }
    }

    fn configured(&self) -> bool {
        self.sample_rate != 0 && self.channels != 0 && self.octets != 0
    }

    fn active(&self) -> bool {
        matches!(self.state, AseState::Enabling | AseState::Streaming)
    }

    fn streaming(&self) -> bool {
        self.state == AseState::Streaming
    }

    fn configure_codec(&mut self, cc: &ConfigCodec) -> Result<(), (u8, u8)> {
        if !matches!(self.state, AseState::Idle | AseState::CodecConfigured | AseState::QosConfigured) {
            return Err((ASE_RESP_INVALID_ASE_STATE, ASE_REASON_NONE));
        }
        if cc.codec_id != [CODING_FORMAT_LC3, 0, 0, 0, 0] {
            return Err((ASE_RESP_UNSUPPORTED_AUDIO_CAPABILITIES, ASE_REASON_CODEC_ID));
        }
        let bad = || (ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_CODEC_SPECIFIC_CONFIGURATION);
        let cfg = cc.config.as_slice();
        let sf = ltv::find(cfg, CFG_SAMPLING_FREQUENCY).filter(|v| !v.is_empty()).map(|v| v[0]).ok_or_else(bad)?;
        let sample_rate = sf_code_to_hz(sf);
        if !matches!(sample_rate, 16000 | 24000 | 32000 | 48000) {
            return Err(bad());
        }
        let fd = ltv::find(cfg, CFG_FRAME_DURATION).filter(|v| !v.is_empty()).map(|v| v[0]).ok_or_else(bad)?;
        let frame_us = match fd {
            0x00 => 7500,
            0x01 => 10000,
            _ => return Err(bad()),
        };
        let allocation = match ltv::find(cfg, CFG_CHANNEL_ALLOCATION) {
            Some(v) if v.len() == 4 => u32::from_le_bytes([v[0], v[1], v[2], v[3]]),
            Some(_) => return Err(bad()),
            None => 0,
        };
        if allocation & !(LOCATION_FRONT_LEFT | LOCATION_FRONT_RIGHT) != 0 {
            return Err(bad());
        }
        let channels = if allocation == 0 { 1 } else { allocation.count_ones() };
        if channels == 0 || channels > 2 {
            return Err(bad());
        }
        let octets = ltv::find(cfg, CFG_OCTETS_PER_FRAME)
            .filter(|v| v.len() >= 2)
            .map(|v| u16::from_le_bytes([v[0], v[1]]))
            .ok_or_else(bad)?;
        if !(MIN_OCTETS..=MAX_OCTETS).contains(&octets) {
            return Err(bad());
        }
        if let Some(v) = ltv::find(cfg, CFG_FRAME_BLOCKS_PER_SDU).filter(|v| !v.is_empty())
            && v[0] != 1
        {
            return Err(bad());
        }
        self.sample_rate = sample_rate;
        self.frame_us = frame_us;
        self.channels = channels as u8;
        self.allocation = allocation;
        self.octets = octets;
        self.config = cfg.to_vec();
        self.cig_id = 0;
        self.cis_id = 0;
        self.metadata.clear();
        self.cis_handle = None;
        self.state = AseState::CodecConfigured;
        Ok(())
    }

    fn configure_qos(&mut self, q: &ConfigQos) -> Result<(), (u8, u8)> {
        if !matches!(self.state, AseState::CodecConfigured | AseState::QosConfigured) {
            return Err((ASE_RESP_INVALID_ASE_STATE, ASE_REASON_NONE));
        }
        if q.sdu_interval_us != self.frame_us {
            return Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_SDU_INTERVAL));
        }
        if q.framing != 0 {
            return Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_FRAMING));
        }
        if q.phy & (PHY_1M | PHY_2M) == 0 {
            return Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_PHY));
        }
        let need = self.octets * u16::from(self.channels);
        if q.max_sdu < need {
            return Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_MAX_SDU_SIZE));
        }
        if !(5..=200).contains(&q.max_transport_latency_ms) {
            return Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_MAX_TRANSPORT_LATENCY));
        }
        if q.presentation_delay_us > 1_000_000 {
            return Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_PRESENTATION_DELAY));
        }
        self.cig_id = q.cig_id;
        self.cis_id = q.cis_id;
        self.sdu_interval_us = q.sdu_interval_us;
        self.framing = q.framing;
        self.phy = q.phy;
        self.max_sdu = q.max_sdu;
        self.rtn = q.rtn;
        self.max_latency_ms = q.max_transport_latency_ms;
        self.presentation_delay_us = q.presentation_delay_us;
        self.state = AseState::QosConfigured;
        Ok(())
    }

    /// The Release operation: Releasing until the CIS is down ([`Self::released`])
    fn release(&mut self) -> Result<(), (u8, u8)> {
        if matches!(self.state, AseState::Idle | AseState::Releasing) {
            return Err((ASE_RESP_INVALID_ASE_STATE, ASE_REASON_NONE));
        }
        self.state = AseState::Releasing;
        Ok(())
    }

    /// The Released operation, the server's own: Releasing ends in Idle once
    /// no CIS is left (nothing of the configuration is kept). True when it did.
    fn released(&mut self) -> bool {
        if self.state != AseState::Releasing || self.cis_handle.is_some() || self.closing_cis.is_some() {
            return false;
        }
        *self = SinkAse::new(self.id);
        true
    }

    fn enable(&mut self, metadata: &[u8]) -> Result<(), (u8, u8)> {
        if self.state != AseState::QosConfigured {
            return Err((ASE_RESP_INVALID_ASE_STATE, ASE_REASON_NONE));
        }
        validate_metadata(metadata, true)?;
        self.metadata = metadata.to_vec();
        self.state = AseState::Enabling;
        Ok(())
    }

    fn update_metadata(&mut self, metadata: &[u8]) -> Result<(), (u8, u8)> {
        if !matches!(self.state, AseState::Enabling | AseState::Streaming) {
            return Err((ASE_RESP_INVALID_ASE_STATE, ASE_REASON_NONE));
        }
        validate_metadata(metadata, false)?;
        self.metadata = metadata.to_vec();
        Ok(())
    }
}

/// Checks the Enable / Update Metadata metadata: Streaming Audio Contexts
/// (0x02) with a context the sink supports; the CCID list and other
/// metadata are accepted as they come
fn validate_metadata(metadata: &[u8], required: bool) -> Result<(), (u8, u8)> {
    let mut pos = 0usize;
    let mut contexts = None;
    while pos < metadata.len() {
        let len = usize::from(metadata[pos]);
        if len == 0 {
            pos += 1;
            continue;
        }
        if pos + 1 + len > metadata.len() {
            return Err((ASE_RESP_REJECTED_METADATA, ASE_REASON_NONE));
        }
        let ty = metadata[pos + 1];
        let v = &metadata[pos + 2..pos + 1 + len];
        if ty == META_STREAMING_CONTEXTS {
            if v.len() < 2 {
                return Err((ASE_RESP_REJECTED_METADATA, ASE_REASON_NONE));
            }
            contexts = Some(u16::from_le_bytes([v[0], v[1]]));
        }
        pos += 1 + len;
    }
    let Some(c) = contexts else {
        return if required { Err((ASE_RESP_UNSUPPORTED_METADATA, ASE_REASON_NONE)) } else { Ok(()) };
    };
    if c & SUPPORTED_CONTEXTS == 0 {
        return Err((ASE_RESP_UNSUPPORTED_METADATA, ASE_REASON_NONE));
    }
    Ok(())
}

/// What the stack is to do after a call, one after the other
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SinkAct {
    /// Tell the source a new value, if it asked for notifications of it
    Notify { con: u16, handle: u16, value: Vec<u8> },
    /// The SDUs from now on are coded like this
    Config { generation: u32, config: LeSinkConfig },
    /// No ASE is active any more: nothing is decoded
    Stopped,
    /// Whether every active ASE streams
    Streaming(bool),
    /// Disconnect this CIS; its SDUs go nowhere from now on.
    /// [`SinkServer::on_cis_down`] still wants to hear of it.
    CloseCis(u16),
}

/// The value handles of the server's characteristics
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SinkHandles {
    pub sink_pac: u16,
    pub locations: u16,
    pub available_contexts: u16,
    pub supported_contexts: u16,
    pub ases: [u16; SINK_ASES],
    pub control_point: u16,
}

/// The server's state. One source at a time.
#[derive(Debug)]
pub struct SinkServer {
    pub handles: SinkHandles,
    enabled: bool,
    ases: [SinkAse; SINK_ASES],
    /// The connection whose source configured the ASEs
    client: Option<u16>,
    /// Counts configurations
    generation: u32,
    /// The one told last, until [`SinkAct::Stopped`]
    config: Option<LeSinkConfig>,
    /// CIS handles the source asked for, by ASE index
    pending_cis: [Option<u16>; SINK_ASES],
    acts: Vec<SinkAct>,
}

impl Default for SinkServer {
    fn default() -> SinkServer {
        SinkServer {
            handles: SinkHandles::default(),
            enabled: false,
            ases: [SinkAse::new(1), SinkAse::new(2)],
            client: None,
            generation: 0,
            config: None,
            pending_cis: [None; SINK_ASES],
            acts: Vec::new(),
        }
    }
}

impl SinkServer {
    fn reset(&mut self) {
        self.ases = [SinkAse::new(1), SinkAse::new(2)];
        self.client = None;
        self.config = None;
        self.pending_cis = [None; SINK_ASES];
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// The tool is on: the values may be read and written
    pub fn enable(&mut self) {
        self.reset();
        self.enabled = true;
    }

    /// The tool is off
    pub fn disable(&mut self) -> Vec<SinkAct> {
        for idx in 0..SINK_ASES {
            self.stop_cis(idx);
        }
        self.reset();
        self.enabled = false;
        std::mem::take(&mut self.acts)
    }

    /// A source connected: nothing is left of the last one
    pub fn on_connected(&mut self) {
        self.reset();
    }

    /// The source's link is down, and its streams with it: their CIS handles
    pub fn on_disconnected(&mut self) -> (Vec<u16>, Vec<SinkAct>) {
        let cis = self.ases.iter().filter_map(|a| a.cis_handle).collect();
        self.acts.push(SinkAct::Streaming(false));
        if self.config.is_some() {
            self.acts.push(SinkAct::Stopped);
        }
        self.reset();
        (cis, std::mem::take(&mut self.acts))
    }

    fn index(&self, ase_id: u8) -> Option<usize> {
        self.ases.iter().position(|a| a.id == ase_id)
    }

    /// The ASE characteristic value of ASE `idx` (ASCS 1.0 3.2)
    fn ase_value(&self, idx: usize) -> Vec<u8> {
        let a = &self.ases[idx];
        let mut v = vec![a.id, a.state as u8];
        match a.state {
            AseState::CodecConfigured => {
                v.push(0); // preferred framing: unframed
                v.push(PHY_2M); // preferred PHY
                v.push(2); // preferred retransmission number
                v.extend_from_slice(&40u16.to_le_bytes()); // preferred max transport latency
                v.extend_from_slice(&[0; 3]); // supported presentation delay min
                // supported presentation delay max: BAP wants 40 ms in the range
                v.extend_from_slice(&PRESENTATION_DELAY_MAX_US.to_le_bytes()[..3]);
                v.extend_from_slice(&[0; 3]); // preferred presentation delay min: none
                v.extend_from_slice(&[0; 3]); // preferred presentation delay max: none
                v.extend_from_slice(&[CODING_FORMAT_LC3, 0, 0, 0, 0]);
                v.push(a.config.len() as u8);
                v.extend_from_slice(&a.config);
            }
            AseState::QosConfigured => {
                v.extend_from_slice(&[a.cig_id, a.cis_id]);
                v.extend_from_slice(&a.sdu_interval_us.to_le_bytes()[..3]);
                v.extend_from_slice(&[a.framing, a.phy]);
                v.extend_from_slice(&a.max_sdu.to_le_bytes());
                v.push(a.rtn);
                v.extend_from_slice(&a.max_latency_ms.to_le_bytes());
                v.extend_from_slice(&a.presentation_delay_us.to_le_bytes()[..3]);
            }
            AseState::Enabling | AseState::Streaming | AseState::Disabling => {
                v.extend_from_slice(&[a.cig_id, a.cis_id, a.metadata.len() as u8]);
                v.extend_from_slice(&a.metadata);
            }
            _ => {}
        }
        v
    }

    /// The configuration of every active ASE, for the decoder
    fn emit_config(&mut self) {
        let Some(config) = self.sink_config() else { return };
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        tracing::info!(
            "LE Audio sink: configured {} Hz, {} us, ASEs {:?} (generation {generation})",
            config.sample_rate,
            config.frame_us,
            self.ases.iter().filter(|a| a.active()).map(|a| a.id).collect::<Vec<_>>()
        );
        self.config = Some(config.clone());
        self.acts.push(SinkAct::Config { generation, config });
    }

    /// The decoder configuration of the active ASEs, None while none is
    /// configured or they do not share a sampling rate / frame duration
    fn sink_config(&self) -> Option<LeSinkConfig> {
        let active: Vec<usize> = self.ases.iter().enumerate().filter(|(_, a)| a.active()).map(|(i, _)| i).collect();
        if active.is_empty() {
            return None;
        }
        let first = &self.ases[active[0]];
        if !first.configured() {
            return None;
        }
        let (sample_rate, frame_us) = (first.sample_rate, first.frame_us);
        if active.iter().any(|&i| {
            let a = &self.ases[i];
            !a.configured() || a.sample_rate != sample_rate || a.frame_us != frame_us
        }) {
            tracing::warn!("LE Audio sink: the enabled ASEs do not share a sampling rate / frame duration");
            return None;
        }
        let mut streams = Vec::with_capacity(2);
        for (i, a) in self.ases.iter().enumerate() {
            if active.contains(&i) && a.configured() {
                streams.push(LeSinkStream { channels: a.channels, allocation: a.allocation, octets: a.octets });
            } else {
                streams.push(LeSinkStream { channels: 0, allocation: 0, octets: 0 });
            }
        }
        Some(LeSinkConfig { sample_rate, frame_us, streams })
    }

    fn update_streaming(&mut self) {
        let mut active = self.ases.iter().filter(|a| a.active()).peekable();
        let streaming = active.peek().is_some() && active.all(SinkAse::streaming);
        self.acts.push(SinkAct::Streaming(streaming));
    }

    fn notify_ase(&mut self, con: u16, idx: usize) {
        let value = self.ase_value(idx);
        self.acts.push(SinkAct::Notify { con, handle: self.handles.ases[idx], value });
    }

    fn qos_conflict(&self, idx: usize, q: &ConfigQos) -> bool {
        self.ases.iter().enumerate().any(|(i, a)| {
            i != idx
                && a.configured()
                && !matches!(a.state, AseState::Idle | AseState::CodecConfigured)
                && a.cig_id == q.cig_id
                && a.cis_id == q.cis_id
        })
    }

    fn stop_cis(&mut self, idx: usize) {
        if let Some(cis) = self.ases[idx].cis_handle.take() {
            self.ases[idx].closing_cis = Some(cis);
            self.acts.push(SinkAct::CloseCis(cis));
        }
        self.pending_cis[idx] = None;
    }

    /// After an ASE stopped: the decoder gets the configuration of those
    /// still active (one of a left / right pair plays on alone), or the end
    /// of the stream
    fn active_changed(&mut self) {
        let Some(had) = &self.config else { return };
        match self.sink_config() {
            Some(config) if config == *had => {}
            Some(_) => self.emit_config(),
            None => {
                self.config = None;
                self.acts.push(SinkAct::Stopped);
            }
        }
    }

    // ---- streams ----

    /// The source asks for a CIS over the link `acl`, which is `encrypted`.
    /// True: it is to be accepted, and [`SinkServer::on_cis_up`] or
    /// [`SinkServer::on_cis_failed`] tells what came of it.
    pub fn on_cis_request(&mut self, acl: u16, encrypted: bool, cis: u16, cig_id: u8, cis_id: u8) -> bool {
        let allowed = self.enabled && encrypted && self.client.is_none_or(|c| c == acl);
        let idx = (0..SINK_ASES).filter(|_| allowed).find(|&i| {
            let a = &self.ases[i];
            a.state == AseState::Enabling
                && (a.cig_id, a.cis_id) == (cig_id, cis_id)
                && a.cis_handle.is_none()
                && self.pending_cis[i].is_none()
        });
        let Some(idx) = idx else {
            tracing::warn!(
                "LE Audio sink: CIS request 0x{cis:04X} (CIG {cig_id}, CIS {cis_id}) refused: no matching ASE in Enabling"
            );
            return false;
        };
        self.pending_cis[idx] = Some(cis);
        tracing::info!(
            "LE Audio sink: accepting CIS 0x{cis:04X} for ASE {} (CIG {cig_id}, CIS {cis_id})",
            self.ases[idx].id
        );
        true
    }

    /// An accepted CIS did not come up
    pub fn on_cis_failed(&mut self, cis: u16) {
        for p in self.pending_cis.iter_mut().filter(|p| **p == Some(cis)) {
            *p = None;
        }
    }

    /// An accepted CIS is up: which stream its SDUs are. None: nobody waits
    /// for it any more, it is closed.
    pub fn on_cis_up(&mut self, cis: u16, cig_id: u8, cis_id: u8) -> (Option<u8>, Vec<SinkAct>) {
        // An ASE disabled and enabled again meanwhile takes it too
        let waits = |a: &SinkAse| a.state == AseState::Enabling && (a.cig_id, a.cis_id) == (cig_id, cis_id);
        let pending = self.pending_cis.iter().position(|&p| p == Some(cis));
        let Some(idx) = pending.or_else(|| self.ases.iter().position(waits)) else {
            tracing::debug!("LE Audio sink: CIS 0x{cis:04X} established for no pending ASE");
            return (None, vec![SinkAct::CloseCis(cis)]);
        };
        self.pending_cis[idx] = None;
        let a = &mut self.ases[idx];
        a.cis_handle = Some(cis);
        if a.state == AseState::Enabling {
            a.state = AseState::Streaming;
        }
        tracing::info!("LE Audio sink: CIS 0x{cis:04X} established, ASE {} {}", a.id, a.state.name());
        if let Some(con) = self.client {
            self.notify_ase(con, idx);
        }
        self.update_streaming();
        (Some(idx as u8), std::mem::take(&mut self.acts))
    }

    /// A CIS that was up is down
    pub fn on_cis_down(&mut self, cis: u16) -> Vec<SinkAct> {
        if let Some(idx) = self.ases.iter().position(|a| a.closing_cis == Some(cis)) {
            // Disconnected by a Disable or Release
            self.ases[idx].closing_cis = None;
            if self.ases[idx].released()
                && let Some(con) = self.client
            {
                self.notify_ase(con, idx);
            }
        } else if let Some(idx) = self.ases.iter().position(|a| a.cis_handle == Some(cis)) {
            tracing::info!("LE Audio sink: CIS 0x{cis:04X} down (ASE {})", self.ases[idx].id);
            self.ases[idx].cis_handle = None;
            self.pending_cis[idx] = None;
            if self.ases[idx].active() {
                self.ases[idx].state = AseState::QosConfigured;
            }
            if let Some(con) = self.client {
                self.notify_ase(con, idx);
            }
            self.active_changed();
            self.update_streaming();
        }
        std::mem::take(&mut self.acts)
    }

    // ---- GATT ----

    /// The value of a characteristic, or an ATT error
    pub fn read(&self, handle: u16) -> Result<Vec<u8>, u8> {
        let h = &self.handles;
        if !self.enabled {
            return Err(READ_NOT_PERMITTED);
        }
        if handle == h.sink_pac {
            Ok(sink_pac_value())
        } else if handle == h.locations {
            Ok((LOCATION_FRONT_LEFT | LOCATION_FRONT_RIGHT).to_le_bytes().to_vec())
        } else if handle == h.available_contexts || handle == h.supported_contexts {
            // For sinks, then for sources
            Ok([SUPPORTED_CONTEXTS.to_le_bytes(), [0; 2]].concat())
        } else if let Some(idx) = h.ases.iter().position(|x| *x == handle) {
            Ok(self.ase_value(idx))
        } else {
            Err(READ_NOT_PERMITTED)
        }
    }

    /// The source of the encrypted link `con` writes the ASE Control Point;
    /// else an ATT error
    pub fn write(&mut self, con: u16, handle: u16, value: &[u8]) -> Result<Vec<SinkAct>, u8> {
        if handle != self.handles.control_point || !self.enabled {
            return Err(WRITE_NOT_PERMITTED);
        }
        let control_point = |value| SinkAct::Notify { con, handle, value };
        let op = match parse_cp_operation(value) {
            Ok(op) => op,
            Err(code) => {
                let opcode = value.first().copied().unwrap_or(0);
                tracing::debug!("LE Audio sink: ASE Control Point refused as a whole (0x{code:02X})");
                return Ok(vec![control_point(cp_refusal(opcode, code, ASE_REASON_NONE))]);
            }
        };
        let opcode = op.opcode();
        let mut changed = Vec::new();
        let stops = matches!(op, CpOperation::Disable(_) | CpOperation::Release(_));
        let entries = self.operate(con, op, &mut changed);
        tracing::debug!(
            "LE Audio sink: ASE Control Point 0x{opcode:02X}: {:?}",
            entries.iter().map(|e| (e.ase_id, e.code, e.reason)).collect::<Vec<_>>()
        );
        self.acts.push(control_point(cp_response_bytes(opcode, &entries)));
        changed.sort_unstable();
        changed.dedup();
        let any = !changed.is_empty();
        for idx in changed {
            self.notify_ase(con, idx);
            // Released without a CIS: Idle follows Releasing at once
            if self.ases[idx].released() {
                self.notify_ase(con, idx);
            }
        }
        if stops && any {
            self.active_changed();
        }
        self.update_streaming();
        Ok(std::mem::take(&mut self.acts))
    }

    /// Does an operation to each of its ASEs: what is answered for them, and
    /// in `changed` those with a new value
    fn operate(&mut self, con: u16, op: CpOperation, changed: &mut Vec<usize>) -> Vec<CpResponseEntry> {
        let mut entries = Vec::new();
        let mut each = |server: &mut SinkServer, id: u8, f: &mut dyn FnMut(&mut SinkServer, usize) -> Answer| {
            let answer = match server.index(id) {
                Some(idx) => f(server, idx).inspect(|()| changed.push(idx)),
                None => Err((ASE_RESP_INVALID_ASE_ID, ASE_REASON_NONE)),
            };
            let (code, reason) = answer.err().unwrap_or((ASE_RESP_SUCCESS, ASE_REASON_NONE));
            entries.push(CpResponseEntry { ase_id: id, code, reason });
            answer.is_ok()
        };
        match op {
            CpOperation::ConfigCodec(list) => {
                for c in list {
                    each(self, c.ase_id, &mut |s, idx| s.ases[idx].configure_codec(&c));
                }
            }
            CpOperation::ConfigQos(list) => {
                for q in list {
                    each(self, q.ase_id, &mut |s, idx| {
                        if s.qos_conflict(idx, &q) {
                            return Err((ASE_RESP_INVALID_CONFIG_PARAMETER, ASE_REASON_INVALID_ASE_CIS_MAPPING));
                        }
                        s.ases[idx].configure_qos(&q)
                    });
                }
            }
            CpOperation::Enable(list) => {
                let mut any = false;
                for (id, metadata) in list {
                    any |= each(self, id, &mut |s, idx| {
                        let a = &s.ases[idx];
                        let other = |b: &SinkAse| (b.sample_rate, b.frame_us) != (a.sample_rate, a.frame_us);
                        if s.ases.iter().any(|b| b.id != a.id && b.active() && other(b)) {
                            let reason = ASE_REASON_CODEC_SPECIFIC_CONFIGURATION;
                            return Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, reason));
                        }
                        s.ases[idx].enable(&metadata)
                    });
                }
                if any {
                    self.client.get_or_insert(con);
                    self.emit_config();
                }
            }
            CpOperation::UpdateMetadata(list) => {
                for (id, metadata) in list {
                    each(self, id, &mut |s, idx| s.ases[idx].update_metadata(&metadata));
                }
            }
            CpOperation::Disable(ids) => {
                for id in ids {
                    each(self, id, &mut |s, idx| {
                        if !s.ases[idx].active() {
                            return Err((ASE_RESP_INVALID_ASE_STATE, ASE_REASON_NONE));
                        }
                        s.stop_cis(idx);
                        s.ases[idx].state = AseState::QosConfigured;
                        Ok(())
                    });
                }
            }
            CpOperation::Release(ids) => {
                for id in ids {
                    each(self, id, &mut |s, idx| {
                        s.ases[idx].release()?;
                        s.stop_cis(idx);
                        Ok(())
                    });
                }
            }
            // The server is the sink; these are for Source ASEs only
            CpOperation::ReceiverStartReady(ids) | CpOperation::ReceiverStopReady(ids) => {
                for id in ids {
                    each(self, id, &mut |_, _| Err((ASE_RESP_INVALID_ASE_STATE, ASE_REASON_NONE)));
                }
            }
        }
        entries
    }
}

/// Response code and reason of an ASE an operation failed on
type Answer = Result<(), (u8, u8)>;

/// The sink's static random address, made from the adapter's own: the phone
/// sees an LE-only identity other than the classic address, so that a cached
/// classic pairing cannot send it down the classic path (where page scan is
/// off while the tool runs). The same with either Bluetooth stack: phones
/// know the PC by it. (shim.c has it for BTstack.)
pub fn sink_address(adapter: [u8; 6]) -> [u8; 6] {
    let mut addr = adapter;
    for (i, b) in addr.iter_mut().enumerate() {
        *b ^= 0x5A + i as u8 * 0x1D;
    }
    addr[0] |= 0xC0;
    addr
}

/// Advertising data of the sink: flags, ASCS service data (targeted
/// announcement, available sink contexts, no source contexts), CAS service
/// data (targeted) and the audio appearance. The complete name and the LE
/// Audio service UUIDs go in the scan response.
pub fn sink_adv_data() -> Vec<u8> {
    let mut v = Vec::new();
    // Flags: LE General Discoverable, BR/EDR not supported. While the LE
    // sink tool runs, the stack turns Classic page scan off,
    // so the PC really is reachable over LE only and a phone must not pick
    // the Classic A2DP path. The name matches the Classic name anyway.
    v.extend_from_slice(&[0x02, AD_FLAGS, 0x06]);
    // ASCS service data: announcement 0x01, sink contexts, source contexts 0,
    // metadata length 0
    let mut asc = Vec::new();
    asc.extend_from_slice(&UUID_SERVICE_ASCS.to_le_bytes());
    asc.push(0x01);
    asc.extend_from_slice(&SUPPORTED_CONTEXTS.to_le_bytes());
    asc.extend_from_slice(&0u16.to_le_bytes());
    asc.push(0);
    v.push(1 + asc.len() as u8);
    v.push(AD_SERVICE_DATA_UUID16);
    v.extend_from_slice(&asc);
    // CAS service data: targeted announcement (Android's LE Audio scanner
    // looks for CAP service data 0x01)
    v.extend_from_slice(&[4, AD_SERVICE_DATA_UUID16, UUID_SERVICE_CAS as u8, (UUID_SERVICE_CAS >> 8) as u8, 0x01]);
    // Appearance: Generic Wearable Audio Device (0x0940). Android maps it to
    // an Audio CoD with its LE Audio service bit, so the phone treats the PC
    // as an LE Audio device, not as a computer; the GATT Appearance
    // characteristic carries the same value while the tool is on.
    let [low, high] = SINK_APPEARANCE.to_le_bytes();
    v.extend_from_slice(&[3, AD_APPEARANCE, low, high]);
    v
}

pub fn sink_scan_response() -> Vec<u8> {
    let mut v = Vec::new();
    let name = SINK_NAME.as_bytes();
    v.push(1 + name.len() as u8);
    v.push(AD_NAME_COMPLETE);
    v.extend_from_slice(name);
    // Service UUIDs (ASCS, PACS, CAS) for scanners that filter on them
    v.push(1 + 6);
    v.push(AD_UUID16_COMPLETE);
    for u in [UUID_SERVICE_ASCS, UUID_SERVICE_PACS, UUID_SERVICE_CAS] {
        v.extend_from_slice(&u.to_le_bytes());
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pacs_ascs::{cp_ase_ids, cp_config_codec, cp_config_qos, cp_with_metadata, enable_metadata};

    fn cc(config: Vec<u8>) -> ConfigCodec {
        ConfigCodec {
            ase_id: 1,
            target_latency: 3,
            target_phy: PHY_2M,
            codec_id: [CODING_FORMAT_LC3, 0, 0, 0, 0],
            config,
        }
    }

    fn lc3_config(rate_code: u8, fd: u8, alloc: Option<u32>, octets: u16) -> Vec<u8> {
        let mut v = Vec::new();
        ltv::put(&mut v, CFG_SAMPLING_FREQUENCY, &[rate_code]);
        ltv::put(&mut v, CFG_FRAME_DURATION, &[fd]);
        if let Some(a) = alloc {
            ltv::put(&mut v, CFG_CHANNEL_ALLOCATION, &a.to_le_bytes());
        }
        ltv::put(&mut v, CFG_OCTETS_PER_FRAME, &octets.to_le_bytes());
        ltv::put(&mut v, CFG_FRAME_BLOCKS_PER_SDU, &[1]);
        v
    }

    #[test]
    fn codec_configuration_parses_stereo_and_mono() {
        let mut a = SinkAse::new(1);
        let cfg = lc3_config(0x08, 0x01, Some(0x03), 100);
        a.configure_codec(&cc(cfg.clone())).unwrap();
        assert_eq!(a.state, AseState::CodecConfigured);
        assert_eq!((a.sample_rate, a.frame_us, a.channels, a.allocation, a.octets), (48000, 10000, 2, 3, 100));
        assert_eq!(a.config, cfg);

        let mut m = SinkAse::new(1);
        m.configure_codec(&cc(lc3_config(0x06, 0x00, None, 60))).unwrap();
        assert_eq!((m.sample_rate, m.frame_us, m.channels, m.allocation, m.octets), (32000, 7500, 1, 0, 60));
    }

    #[test]
    fn bad_codec_configurations_are_refused() {
        let mut a = SinkAse::new(1);
        // Not LC3
        let mut c = cc(lc3_config(0x08, 0x01, Some(3), 100));
        c.codec_id = [0xFF, 0, 0, 0, 0];
        assert_eq!(a.configure_codec(&c), Err((ASE_RESP_UNSUPPORTED_AUDIO_CAPABILITIES, ASE_REASON_CODEC_ID)));
        // 44.1 kHz is not in the PAC
        assert_eq!(
            a.configure_codec(&cc(lc3_config(0x07, 0x01, Some(3), 100))),
            Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_CODEC_SPECIFIC_CONFIGURATION))
        );
        // Octets outside the PAC range
        assert_eq!(
            a.configure_codec(&cc(lc3_config(0x08, 0x01, Some(3), 200))),
            Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_CODEC_SPECIFIC_CONFIGURATION))
        );
        // Three channels
        assert_eq!(
            a.configure_codec(&cc(lc3_config(0x08, 0x01, Some(0x07), 100))),
            Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_CODEC_SPECIFIC_CONFIGURATION))
        );
        assert_eq!(a.state, AseState::Idle);
    }

    #[test]
    fn qos_and_enable_move_through_the_states() {
        let mut a = SinkAse::new(1);
        a.configure_codec(&cc(lc3_config(0x08, 0x01, Some(3), 100))).unwrap();
        let q = ConfigQos {
            ase_id: 1,
            cig_id: 1,
            cis_id: 0,
            sdu_interval_us: 10000,
            framing: 0,
            phy: PHY_2M,
            max_sdu: 200,
            rtn: 2,
            max_transport_latency_ms: 20,
            presentation_delay_us: 40000,
        };
        a.configure_qos(&q).unwrap();
        assert_eq!(a.state, AseState::QosConfigured);
        let mut meta = Vec::new();
        ltv::put(&mut meta, META_STREAMING_CONTEXTS, &CONTEXT_MEDIA.to_le_bytes());
        ltv::put(&mut meta, 0x05, &[1]);
        a.enable(&meta).unwrap();
        assert_eq!(a.state, AseState::Enabling);
        // Another QoS with a different SDU interval is refused
        let mut b = SinkAse::new(2);
        b.configure_codec(&cc(lc3_config(0x08, 0x01, Some(3), 100))).unwrap();
        let mut bad = q.clone();
        bad.sdu_interval_us = 7500;
        assert_eq!(b.configure_qos(&bad), Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_SDU_INTERVAL)));
        let mut bad = q.clone();
        bad.max_sdu = 100;
        assert_eq!(b.configure_qos(&bad), Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_MAX_SDU_SIZE)));
        let mut bad = q.clone();
        bad.phy = 0x04;
        assert_eq!(b.configure_qos(&bad), Err((ASE_RESP_UNSUPPORTED_CONFIG_PARAMETER, ASE_REASON_PHY)));
        let mut one_m = q;
        one_m.phy = PHY_1M;
        assert_eq!(b.configure_qos(&one_m), Ok(()));
        // Metadata without Streaming Audio Contexts is refused
        assert_eq!(a.update_metadata(&[0x03, 0x05, 0x01, 0x02]), Ok(()));
        assert_eq!(
            validate_metadata(&[0x03, 0x05, 0x01, 0x02], true),
            Err((ASE_RESP_UNSUPPORTED_METADATA, ASE_REASON_NONE))
        );
        assert_eq!(validate_metadata(&[0x03, 0x05, 0x01, 0x02], false), Ok(()));
        let mut meta = Vec::new();
        ltv::put(&mut meta, META_STREAMING_CONTEXTS, &0x0100u16.to_le_bytes());
        assert_eq!(validate_metadata(&meta, true), Err((ASE_RESP_UNSUPPORTED_METADATA, ASE_REASON_NONE)));
    }

    #[test]
    fn ase_values_carry_the_state_parameters() {
        let mut m = SinkServer::default();
        assert_eq!(m.ase_value(0), [1, 0]);
        let cfg = lc3_config(0x08, 0x01, Some(3), 100);
        m.ases[0].configure_codec(&cc(cfg.clone())).unwrap();
        let v = m.ase_value(0);
        assert_eq!(&v[..2], [1, 1]);
        assert_eq!(&v[19..24], &[CODING_FORMAT_LC3, 0, 0, 0, 0]);
        assert_eq!(&v[25..], cfg.as_slice());
        let q = ConfigQos {
            ase_id: 1,
            cig_id: 1,
            cis_id: 2,
            sdu_interval_us: 10000,
            framing: 0,
            phy: PHY_2M,
            max_sdu: 200,
            rtn: 2,
            max_transport_latency_ms: 20,
            presentation_delay_us: 40000,
        };
        m.ases[0].configure_qos(&q).unwrap();
        let v = m.ase_value(0);
        assert_eq!(v[..2], [1, 2]);
        assert_eq!(v[2..4], [1, 2]);
        let mut meta = Vec::new();
        ltv::put(&mut meta, META_STREAMING_CONTEXTS, &CONTEXT_MEDIA.to_le_bytes());
        m.ases[0].enable(&meta).unwrap();
        let v = m.ase_value(0);
        assert_eq!(v[..2], [1, 3]);
        assert_eq!(v[4], meta.len() as u8);
        assert_eq!(&v[5..], meta.as_slice());
    }

    #[test]
    fn advertising_data_fits_legacy_packets() {
        let adv = sink_adv_data();
        let scan = sink_scan_response();
        assert!(adv.len() <= 31, "{}", adv.len());
        assert!(scan.len() <= 31);
        // ASCS service data: UUID 0x184E, targeted announcement, contexts, 0, 0
        let at = adv.windows(2).position(|w| w == [0x4E, 0x18]).unwrap();
        assert_eq!(adv[at - 2], 9);
        assert_eq!(adv[at - 1], AD_SERVICE_DATA_UUID16);
        assert_eq!(adv[at + 2], 1);
        assert_eq!(u16::from_le_bytes([adv[at + 3], adv[at + 4]]), SUPPORTED_CONTEXTS);
        // Appearance 0x0940 (Wearable Audio Device) is in the advertising data
        let ap = adv.windows(3).position(|w| w[0] == 3 && w[1] == AD_APPEARANCE).unwrap();
        assert_eq!(u16::from_le_bytes([adv[ap + 2], adv[ap + 3]]), 0x0940);
        // The scan response carries the complete name and LE Audio UUIDs
        let name = SINK_NAME.as_bytes();
        assert_eq!(scan[0], 1 + name.len() as u8);
        assert_eq!(&scan[2..2 + name.len()], name);
        assert_eq!(scan[1], AD_NAME_COMPLETE);
        let at = 2 + name.len();
        assert_eq!(&scan[at..], [7, AD_UUID16_COMPLETE, 0x4E, 0x18, 0x50, 0x18, 0x53, 0x18]);
    }

    #[test]
    fn split_one_channel_ases_build_a_two_stream_config() {
        let mut m = SinkServer::default();
        // Left on ASE 1, right on ASE 2: one channel each, same rate / timing
        m.ases[0].configure_codec(&cc(lc3_config(0x08, 0x01, Some(LOCATION_FRONT_LEFT), 100))).unwrap();
        let mut right = cc(lc3_config(0x08, 0x01, Some(LOCATION_FRONT_RIGHT), 100));
        right.ase_id = 2;
        m.ases[1].configure_codec(&right).unwrap();
        let qos = |id, cis_id| ConfigQos {
            ase_id: id,
            cig_id: 1,
            cis_id,
            sdu_interval_us: 10000,
            framing: 0,
            phy: PHY_2M,
            max_sdu: 100,
            rtn: 2,
            max_transport_latency_ms: 40,
            presentation_delay_us: 40000,
        };
        assert!(!m.qos_conflict(0, &qos(1, 0)));
        m.ases[0].configure_qos(&qos(1, 0)).unwrap();
        // The same CIG / CIS ID on the other ASE is a conflict
        assert!(m.qos_conflict(1, &qos(2, 0)));
        m.ases[1].configure_qos(&qos(2, 1)).unwrap();
        let mut meta = Vec::new();
        ltv::put(&mut meta, META_STREAMING_CONTEXTS, &CONTEXT_MEDIA.to_le_bytes());
        m.ases[0].enable(&meta).unwrap();
        m.ases[1].enable(&meta).unwrap();
        let both = m.sink_config().expect("both ASEs active");
        let cfg = both.clone();
        assert_eq!((cfg.sample_rate, cfg.frame_us), (48000, 10000));
        assert_eq!(
            cfg.streams,
            [
                LeSinkStream { channels: 1, allocation: LOCATION_FRONT_LEFT, octets: 100 },
                LeSinkStream { channels: 1, allocation: LOCATION_FRONT_RIGHT, octets: 100 },
            ]
        );
        // The right one stops: the left one's configuration is another one
        // (the decoder gets it and plays left alone), at the same place
        m.ases[1].state = AseState::QosConfigured;
        let left = m.sink_config().expect("the left ASE is active");
        assert_ne!(left, both);
        assert_eq!(left.streams[0], both.streams[0]);
        assert_eq!(left.streams[1].channels, 0);
        m.ases[0].state = AseState::QosConfigured;
        assert_eq!(m.sink_config(), None);
    }

    #[test]
    fn a_released_ase_is_idle_once_its_cis_is_down() {
        let mut a = SinkAse::new(2);
        assert_eq!(a.release(), Err((ASE_RESP_INVALID_ASE_STATE, ASE_REASON_NONE)));
        a.configure_codec(&cc(lc3_config(0x08, 0x01, Some(3), 100))).unwrap();
        a.closing_cis = Some(0x60);
        a.release().unwrap();
        assert_eq!(a.state, AseState::Releasing);
        assert!(!a.active());
        // Neither released twice nor configured meanwhile
        assert!(a.release().is_err());
        assert!(a.configure_codec(&cc(lc3_config(0x08, 0x01, Some(3), 100))).is_err());
        assert!(!a.released());
        assert_eq!(a.state, AseState::Releasing);
        a.closing_cis = None;
        assert!(a.released());
        assert_eq!((a.id, a.state, a.configured()), (2, AseState::Idle, false));
        assert!(!a.released());
    }

    const CON: u16 = 0x40;
    const CP: u16 = 30;

    fn server() -> SinkServer {
        let mut s = SinkServer {
            handles: SinkHandles {
                sink_pac: 3,
                locations: 6,
                available_contexts: 9,
                supported_contexts: 12,
                ases: [20, 23],
                control_point: CP,
            },
            ..SinkServer::default()
        };
        s.enable();
        s.on_connected();
        s
    }

    fn qos(id: u8, cis_id: u8) -> ConfigQos {
        ConfigQos {
            ase_id: id,
            cig_id: 1,
            cis_id,
            sdu_interval_us: 10000,
            framing: 0,
            phy: PHY_2M,
            max_sdu: 100,
            rtn: 2,
            max_transport_latency_ms: 40,
            presentation_delay_us: 40000,
        }
    }

    /// The ASE states told, with what else is to be done as text
    fn told(acts: &[SinkAct]) -> Vec<String> {
        acts.iter()
            .map(|a| match a {
                SinkAct::Notify { con, handle: CP, value } => format!("{con:x} cp {value:?}"),
                SinkAct::Notify { value, .. } => format!("ase {} {}", value[0], value[1]),
                SinkAct::Config { generation, config } => {
                    let channels: Vec<_> = config.streams.iter().map(|s| s.channels).collect();
                    format!("config {generation} {channels:?}")
                }
                other => format!("{other:?}"),
            })
            .collect()
    }

    /// A left / right pair, enabled
    fn enabled() -> SinkServer {
        let mut s = server();
        let side = |id, location| ConfigCodec { ase_id: id, ..cc(lc3_config(0x08, 0x01, Some(location), 100)) };
        let both = [side(1, LOCATION_FRONT_LEFT), side(2, LOCATION_FRONT_RIGHT)];
        let acts = s.write(CON, CP, &cp_config_codec(&both)).unwrap();
        assert_eq!(told(&acts), ["40 cp [1, 2, 1, 0, 0, 2, 0, 0]", "ase 1 1", "ase 2 1", "Streaming(false)"]);
        let acts = s.write(CON, CP, &cp_config_qos(&[qos(1, 1), qos(2, 2)])).unwrap();
        assert_eq!(told(&acts)[1..3], ["ase 1 2", "ase 2 2"]);
        let metadata = enable_metadata(CONTEXT_MEDIA, &[]);
        let acts = s.write(CON, CP, &cp_with_metadata(3, &[(1, metadata.clone()), (2, metadata)])).unwrap();
        let expected = ["config 1 [1, 1]", "40 cp [3, 2, 1, 0, 0, 2, 0, 0]", "ase 1 3", "ase 2 3", "Streaming(false)"];
        assert_eq!(told(&acts), expected);
        s
    }

    fn streaming() -> SinkServer {
        let mut s = enabled();
        assert!(s.on_cis_request(CON, true, 0x60, 1, 1) && s.on_cis_request(CON, true, 0x61, 1, 2));
        let (stream, acts) = s.on_cis_up(0x60, 1, 1);
        assert_eq!((stream, told(&acts)), (Some(0), vec!["ase 1 4".into(), "Streaming(false)".into()]));
        let (stream, acts) = s.on_cis_up(0x61, 1, 2);
        assert_eq!((stream, told(&acts)), (Some(1), vec!["ase 2 4".into(), "Streaming(true)".into()]));
        s
    }

    #[test]
    fn a_source_sets_up_a_pair_and_releases_it() {
        let mut s = streaming();
        // Right is disabled: left plays on alone
        let acts = s.write(CON, CP, &cp_ase_ids(5, &[2])).unwrap();
        let expected = ["CloseCis(97)", "40 cp [5, 1, 2, 0, 0]", "ase 2 2", "config 2 [1, 0]", "Streaming(true)"];
        assert_eq!(told(&acts), expected);
        assert!(s.on_cis_down(0x61).is_empty());
        let acts = s.write(CON, CP, &cp_ase_ids(8, &[1, 2])).unwrap();
        assert_eq!(told(&acts)[2..], ["ase 1 6", "ase 2 6", "ase 2 0", "Stopped", "Streaming(false)"]);
        // Idle once its CIS is down
        assert_eq!(told(&s.on_cis_down(0x60)), ["ase 1 0"]);
        assert!(s.on_cis_down(0x60).is_empty());
    }

    #[test]
    fn a_stream_ends_with_its_cis_or_its_link() {
        let mut s = streaming();
        assert_eq!(told(&s.on_cis_down(0x60)), ["ase 1 2", "config 2 [0, 1]", "Streaming(true)"]);
        let (cis, acts) = s.on_disconnected();
        assert_eq!((cis, told(&acts)), (vec![0x61], vec!["Streaming(false)".into(), "Stopped".into()]));
        assert_eq!(s.read(20), Ok(vec![1, 0]));
        // Turned off while it plays
        let mut s = streaming();
        assert_eq!(told(&s.disable()), ["CloseCis(96)", "CloseCis(97)"]);
        assert_eq!((s.read(20), s.write(CON, CP, &[1])), (Err(READ_NOT_PERMITTED), Err(WRITE_NOT_PERMITTED)));
    }

    #[test]
    fn only_a_cis_of_an_enabling_ase_is_taken() {
        let mut s = enabled();
        // In the clear, another link's, of no ASE
        assert!(!s.on_cis_request(CON, false, 0x60, 1, 1));
        assert!(!s.on_cis_request(0x41, true, 0x60, 1, 1));
        assert!(!s.on_cis_request(CON, true, 0x60, 1, 3));
        assert!(s.on_cis_request(CON, true, 0x60, 1, 1));
        assert!(!s.on_cis_request(CON, true, 0x62, 1, 1));
        // Another try after one that failed
        s.on_cis_failed(0x60);
        assert!(s.on_cis_request(CON, true, 0x62, 1, 1));
        // Disabled before it is up
        s.write(CON, CP, &cp_ase_ids(5, &[1])).unwrap();
        let (stream, acts) = s.on_cis_up(0x62, 1, 1);
        assert_eq!((stream, told(&acts)), (None, vec!["CloseCis(98)".into()]));
        assert!(!SinkServer::default().on_cis_request(CON, true, 0x60, 0, 0));
    }

    #[test]
    fn each_ase_of_an_operation_is_answered() {
        let mut s = server();
        let answer = |s: &mut SinkServer, pdu: &[u8]| told(&s.write(CON, CP, pdu).unwrap())[0].clone();
        assert_eq!(answer(&mut s, &cp_ase_ids(5, &[1, 9])), "40 cp [5, 2, 1, 4, 0, 9, 3, 0]");
        assert_eq!(answer(&mut s, &cp_ase_ids(4, &[1])), "40 cp [4, 1, 1, 4, 0]");
        // As a whole: an unknown operation, one cut short
        for pdu in [&[0x55, 1, 1][..], &[5], &[]] {
            assert!(answer(&mut s, pdu).contains(", 255, 0, "));
        }
        for h in [3, 6, 9, 12, 20, 23] {
            assert!(!s.read(h).unwrap().is_empty());
        }
        assert_eq!((s.read(CP), s.write(CON, 20, &[1])), (Err(READ_NOT_PERMITTED), Err(WRITE_NOT_PERMITTED)));
    }

    /// Phones know the PC by it: it must not change
    #[test]
    fn the_address_is_static_random_and_the_adapters_own() {
        assert_eq!(sink_address([0, 0xA2, 0xD0, 0, 0, 4]), [0xDA, 0xD5, 0x44, 0xB1, 0xCE, 0xEF]);
    }
}
