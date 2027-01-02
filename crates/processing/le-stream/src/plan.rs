//! The configuration of a running or planned LE Audio stream: its CIS (or
//! BIS), their channels and where each channel's audio comes from.
//!
//! le-audio plans it from what the devices offer (`plan::plan_stream`, and
//! `broadcast` for a broadcast). The encode thread and the stack read it. The
//! `StreamRequest` the comments name is le-audio's.

use crate::presets::StreamPreset;

/// Where an output channel's audio comes from
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChannelSource {
    /// The left side: of the stereo downmix, or the front speakers (with
    /// the centre) when the stream also carries the rear ones
    Left,
    Right,
    #[default]
    Mono,
    /// The rear left speaker of a multichannel source (back and side
    /// channels; the front left if the source has no rear)
    RearLeft,
    RearRight,
    /// The subwoofer's left / right of a 2.1 broadcast: the low end of the
    /// left / right (the broadcast mixer's third and fourth outputs, low
    /// passed by its crossover)
    SubLeft,
    SubRight,
    /// The subwoofer of a 2.1 or 3.1 broadcast as one mono channel: the
    /// low end of left and right together (the mixer's fourth output)
    SubMono,
    /// The centre speaker of a 3.1 broadcast (the mixer's third output)
    Center,
}

impl ChannelSource {
    /// A rear speaker: the stream takes the source's speakers one by one
    /// instead of the stereo downmix
    pub fn is_rear(self) -> bool {
        matches!(self, ChannelSource::RearLeft | ChannelSource::RearRight)
    }

    /// The subwoofer of a 2.1 broadcast
    pub fn is_sub(self) -> bool {
        matches!(self, ChannelSource::SubLeft | ChannelSource::SubRight | ChannelSource::SubMono)
    }

    /// Fed by the third or fourth lane (the rear's, the subwoofer's or the
    /// centre's): the stream mixes four lanes instead of the stereo downmix
    pub fn is_third_lane_on(self) -> bool {
        self.is_rear() || self.is_sub() || self == ChannelSource::Center
    }
}

/// One LC3 channel of a CIS
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ChannelPlan {
    /// Audio location bit, 0 = mono
    pub allocation: u32,
    pub source: ChannelSource,
}

/// The source direction (P->C, the microphone) of a CIS: one source ASE
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceDir {
    pub ase_id: u8,
    /// LC3 channels in the SDU (1: mono)
    pub channels: u8,
    /// Audio location bits of the channels, 0 = mono (no
    /// Audio_Channel_Allocation)
    pub allocation: u32,
    /// Per codec frame and channel (the source preset's)
    pub octets: u16,
}

impl SourceDir {
    /// SDU length: `octets` per channel
    pub fn sdu_len(&self) -> u16 {
        self.octets * u16::from(self.channels)
    }
}

/// One CIS of the plan: a sink ASE (C->P) and / or a source ASE (P->C)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CisPlan {
    /// bt-host's LeDeviceId value
    pub device_id: u32,
    /// The sink ASE; meaningless (0) on a source-only CIS (no `channels`)
    pub ase_id: u8,
    pub cis_id: u8,
    /// ACL handle of the device
    pub acl: u16,
    /// From GAP_SUBEVENT_CIG_CREATED (0xFFFF until then)
    pub cis_handle: u16,
    /// In SDU order (ascending location bit); empty: no sink direction
    pub channels: Vec<ChannelPlan>,
    /// The microphone direction on this CIS
    pub source_ase: Option<SourceDir>,
    /// Its own codec configuration (a broadcast whose front and rear run
    /// at different rates, same frame duration); None: the plan's
    pub preset: Option<StreamPreset>,
}

impl CisPlan {
    /// All audio location bits of the channels
    pub fn allocation(&self) -> u32 {
        self.channels.iter().fold(0, |a, c| a | c.allocation)
    }

    /// SDU length: `octets` per channel
    pub fn sdu_len(&self, octets: u16) -> u16 {
        octets * self.channels.len() as u16
    }

    /// Has a sink ASE: the encode thread fills an SDU for it and the sender
    /// sends on it
    pub fn has_sink(&self) -> bool {
        !self.channels.is_empty()
    }
}

/// One planned ASE (sink or source) of a [`StreamPlan`]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlannedAse {
    pub device_id: u32,
    pub ase_id: u8,
    /// Index into [`StreamPlan::cis`]
    pub cis: usize,
    pub sink: bool,
}

/// The source direction of a [`StreamPlan`]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourcePlan {
    pub preset: StreamPreset,
    /// StreamRequest::source_contexts
    pub requested_contexts: u16,
    /// Streaming Audio Contexts in the source ASEs' Enable (0: none
    /// available yet)
    pub contexts: u16,
    /// Finalized after Config Codec (clamped into every source ASE's range)
    pub presentation_delay_us: u32,
    /// The sampling rates (Hz) of the source presets every device allows,
    /// in the order they are tried (the first is the one taken without a
    /// `StreamRequest::source_rate`): what may be chosen
    pub rates: Vec<u32>,
}

/// The configuration of a unicast stream (v1 struct StreamPlan)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamPlan {
    pub preset: StreamPreset,
    pub cig_id: u8,
    pub phy: u8,
    /// StreamRequest::contexts
    pub requested_contexts: u16,
    /// Streaming Audio Contexts sent in Enable (`choose_streaming_contexts`;
    /// 0 = none available yet, the BAP procedure waits for one before Enable)
    pub contexts: u16,
    /// Finalized after Config Codec (clamped into every ASE's range)
    pub presentation_delay_us: u32,
    pub cis: Vec<CisPlan>,
    /// The microphone direction (conversational configuration)
    pub source: Option<SourcePlan>,
    /// Why a requested source direction is missing (empty otherwise)
    pub source_note: String,
}

impl StreamPlan {
    /// A vendor-codec sink with the microphone planned next to it: the Game
    /// Mode duplex a module leaves to the planner (game_48 with game_mic),
    /// which carries no `StreamRequest::duplex_sinks`, so
    /// `StreamRequest::planned_duplex` does not see it. A stream of this that
    /// fails or stays silent is still worth retrying without the vendor
    /// duplex (the LC3 game duplex), so the caller tracks it apart.
    pub fn is_vendor_duplex(&self) -> bool {
        self.preset.vendor.is_some() && self.source.is_some()
    }

    /// The highest LC3 rate of the CIS with a sink direction (the encode
    /// thread works at it; a CIS of a lower rate gets its audio decimated)
    pub fn top_sampling_hz(&self) -> u32 {
        self.sink_cis().map(|c| self.preset_of(c).sampling_hz).max().unwrap_or(self.preset.sampling_hz)
    }

    /// The largest LC3 frame of the CIS (octets per channel)
    pub fn max_octets(&self) -> u16 {
        self.cis.iter().map(|c| self.preset_of(c).octets).max().unwrap_or(self.preset.octets)
    }

    /// The codec configuration of `cis`: its own, else the plan's
    pub fn preset_of<'a>(&'a self, cis: &'a CisPlan) -> &'a StreamPreset {
        cis.preset.as_ref().unwrap_or(&self.preset)
    }

    /// Audio channels of all CIS: one per LC3 channel (mono included); a
    /// frame that carries both sides (Game Mode's joint stereo) counts
    /// each of its locations
    pub fn channel_count(&self) -> usize {
        self.cis.iter().flat_map(|c| &c.channels).map(|c| (c.allocation.count_ones() as usize).max(1)).sum()
    }

    /// The sink bit rate of all CIS (kbps): each channel's frames, a
    /// frame that carries both sides (Game Mode's joint stereo) once
    pub fn sink_kbps(&self) -> u32 {
        self.sink_cis()
            .map(|c| {
                let p = self.preset_of(c);
                let joint = p.vendor.is_some_and(|v| v.joint_stereo);
                c.channels.iter().map(|ch| if joint { 1 } else { ch.allocation.count_ones().max(1) }).sum::<u32>()
                    * p.kbps_per_channel()
            })
            .sum()
    }

    /// The CIS with a sink direction, in plan order: the encode thread's
    /// SDU set has one SDU for each, the ISO sender sends on them
    pub fn sink_cis(&self) -> impl Iterator<Item = &CisPlan> {
        self.cis.iter().filter(|c| c.has_sink())
    }

    /// A device gets its channels over more than one CIS
    pub fn splits_a_device(&self) -> bool {
        self.sink_cis().any(|a| self.sink_cis().any(|b| b.device_id == a.device_id && b.cis_id != a.cis_id))
    }

    /// The CIS with a source direction, in plan order
    pub fn source_cis(&self) -> impl Iterator<Item = &CisPlan> {
        self.cis.iter().filter(|c| c.source_ase.is_some())
    }

    /// Every planned ASE: per CIS its sink ASE, then its source ASE
    pub fn ases(&self) -> Vec<PlannedAse> {
        let mut v = Vec::with_capacity(self.cis.len() * 2);
        for (i, c) in self.cis.iter().enumerate() {
            if c.has_sink() {
                v.push(PlannedAse { device_id: c.device_id, ase_id: c.ase_id, cis: i, sink: true });
            }
            if let Some(s) = c.source_ase {
                v.push(PlannedAse { device_id: c.device_id, ase_id: s.ase_id, cis: i, sink: false });
            }
        }
        v
    }

    /// Is this ASE of this device in the plan?
    pub fn has_ase(&self, device_id: u32, ase_id: u8) -> bool {
        self.ases().iter().any(|a| a.device_id == device_id && a.ase_id == ase_id)
    }

    /// The source direction for the log and the UI, e.g. "microphone: LC3 32
    /// kHz 10 ms 80 octets (64 kbps), 1 ch over 1 CIS, 32_2_1"; None without
    /// one
    pub fn describe_source(&self) -> Option<String> {
        let s = self.source.as_ref()?;
        let p = &s.preset;
        let channels: usize = self.source_cis().map(|c| c.source_ase.map_or(0, |d| usize::from(d.channels))).sum();
        Some(format!(
            "microphone: {} {} kHz {} ms {} octets ({} kbps), {} ch over {} CIS, {}",
            p.codec_name(),
            p.sampling_hz / 1000,
            p.frame_ms(),
            p.octets,
            p.kbps_per_channel(),
            channels,
            self.source_cis().count(),
            p.name
        ))
    }

    /// One line for the log and the UI, e.g. "LC3 48 kHz 10 ms 155 octets
    /// (124 kbps/ch), 2 ch over 1 CIS, 48_6_2" (v1 StreamPlan::describe;
    /// the emulator tests read it after "Streaming LE Audio:")
    pub fn describe(&self) -> String {
        let p = &self.preset;
        format!(
            "{} {} kHz {} ms {} octets ({}), {} ch over {} CIS, {}",
            p.codec_name(),
            p.sampling_hz / 1000,
            p.frame_ms(),
            p.octets,
            if p.vendor.is_some_and(|v| v.joint_stereo) {
                format!("{} kbps for both ch", p.kbps_per_channel())
            } else {
                format!("{} kbps/ch", p.kbps_per_channel())
            },
            self.channel_count(),
            self.cis.len(),
            p.name
        )
    }
}
