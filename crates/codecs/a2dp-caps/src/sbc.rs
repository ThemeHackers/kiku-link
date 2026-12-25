//! The SBC setup that the negotiation (caps) and the encoder (crate
//! codec-sbc) share: channel mode, allocation, the frame setup a profile asks
//! for and the bitpool limits.

use crate::{CodecKind, Quality};

// ChannelMode, Allocation and SbcConfig come from the port of Bluedroid's
// SBC encoder (crate codec-sbc, frame.rs):
//
//   Copyright (C) 1999-2012 Broadcom Corporation
//
//   Licensed under the Apache License, Version 2.0 (the "License");
//   you may not use this file except in compliance with the License.
//   You may obtain a copy of the License at:
//
//   http://www.apache.org/licenses/LICENSE-2.0
//
//   Unless required by applicable law or agreed to in writing, software
//   distributed under the License is distributed on an "AS IS" BASIS,
//   WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
//   See the License for the specific language governing permissions and
//   limitations under the License.

/// SBC channel mode (the values are the 2-bit header field)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChannelMode {
    Mono = 0,
    DualChannel = 1,
    Stereo = 2,
    JointStereo = 3,
}

impl ChannelMode {
    pub const ALL: [ChannelMode; 4] =
        [ChannelMode::Mono, ChannelMode::DualChannel, ChannelMode::Stereo, ChannelMode::JointStereo];

    pub fn channels(self) -> usize {
        if self == ChannelMode::Mono { 1 } else { 2 }
    }

    /// Stereo and joint stereo share the bitpool between the channels
    pub fn shared_bitpool(self) -> bool {
        matches!(self, ChannelMode::Stereo | ChannelMode::JointStereo)
    }
}

/// SBC bit allocation method (the values are the header bit)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Allocation {
    Loudness = 0,
    Snr = 1,
}

/// Configuration of an SBC frame encoder (`codec_sbc::SbcFrameEncoder`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SbcConfig {
    /// 16000, 32000, 44100 or 48000
    pub sample_rate: u32,
    pub channel_mode: ChannelMode,
    /// 4, 8, 12 or 16
    pub blocks: u8,
    /// 4 or 8
    pub subbands: u8,
    pub allocation: Allocation,
    /// Values above what the mode allows (16 * subbands per channel for mono
    /// and dual channel, 32 * subbands for stereo and joint stereo, at most
    /// 255) are lowered to it, as Bluedroid does
    pub bitpool: u8,
}

impl SbcConfig {
    pub fn channels(&self) -> usize {
        self.channel_mode.channels()
    }

    /// PCM frames (samples per channel) of one SBC frame
    pub fn pcm_frames_per_frame(&self) -> usize {
        self.blocks as usize * self.subbands as usize
    }

    /// The bitpool the encoder uses (SBC_Encoder_Init's limits)
    pub fn effective_bitpool(&self) -> u8 {
        let max = if self.channel_mode.shared_bitpool() {
            if self.subbands == 8 { 255 } else { 128 }
        } else {
            16 * self.subbands as u32
        };
        (self.bitpool as u32).min(max) as u8
    }

    /// Frame length in bytes by the formula of the A2DP specification
    /// (12.9), with the effective bitpool. The encoder's frames have this
    /// length (bitpool 0 aside, see `SbcFrameEncoder::max_frame_len`).
    pub fn frame_len(&self) -> usize {
        let ch = self.channels();
        let subbands = self.subbands as usize;
        let blocks = self.blocks as usize;
        let bitpool = self.effective_bitpool() as usize;
        let data_bits = match self.channel_mode {
            ChannelMode::Mono | ChannelMode::DualChannel => blocks * ch * bitpool,
            ChannelMode::Stereo => blocks * bitpool,
            ChannelMode::JointStereo => subbands + blocks * bitpool,
        };
        4 + (4 * subbands * ch) / 8 + data_bits.div_ceil(8)
    }
}

const BLOCKS: u8 = 16;
const SUBBANDS: u8 = 8;
/// The local SEP's largest bitpool
const SBC_MAX_BITPOOL: u8 = 53;
/// A2DP's largest SBC bitpool: what a profile may ask for with its settings
/// not held to the sink's list (issue #839)
pub const SBC_UNLISTED_MAX_BITPOOL: u8 = 250;

/// The largest bitpool a `kind` stream (SBC or SBC XQ) is encoded with: 53
/// for SBC, SBC XQ's largest of the rate; A2DP's 250 for both with the
/// settings not held to the sink's list (issues #86, #839)
pub fn max_bitpool(kind: CodecKind, sample_rate: u32, unlisted: bool) -> u8 {
    if unlisted {
        SBC_UNLISTED_MAX_BITPOOL
    } else if kind == CodecKind::SbcXq {
        xq_max_bitpool(sample_rate)
    } else {
        SBC_MAX_BITPOOL
    }
}

/// The largest bitpool of a `kind` stream's SET_CONFIGURATION: as
/// [`max_bitpool`], except that settings not held to the sink's list go
/// above 53 only when the profile asks for that bitpool (`asked`, 0 =
/// Auto), so a sink that lists 53 is not configured up to 250 (issue #839)
pub fn config_max_bitpool(kind: CodecKind, sample_rate: u32, unlisted: bool, asked: u8) -> u8 {
    if unlisted {
        asked.clamp(SBC_MAX_BITPOOL, SBC_UNLISTED_MAX_BITPOOL)
    } else {
        max_bitpool(kind, sample_rate, false)
    }
}

/// The SBC frame setup a profile asks for: 0 / None is the default (16
/// blocks, 8 subbands, loudness; joint stereo for SBC, while SBC XQ is
/// always dual channel). The SET_CONFIGURATION and the encoder take the
/// same values (`caps::RemoteCaps::sbc_params` drops the ones the sink does
/// not list).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct SbcParams {
    /// 4, 8, 12 or 16
    pub blocks: u8,
    /// 4 or 8
    pub subbands: u8,
    pub allocation: Option<Allocation>,
    /// The channel mode of stereo input (SBC only; mono input is mono).
    /// Mono here mixes stereo input down.
    pub channel_mode: Option<ChannelMode>,
    /// The lowest bitpool the profile asks for (0 = Auto, issue #86): the
    /// SET_CONFIGURATION's minimum bitpool (within the sink's range and the
    /// maximum, [`SbcParams::config_min_bitpool`]), the floor of ABR, and
    /// the stream's bitpool is never below it
    pub min_bitpool: u8,
    /// The highest bitpool the profile asks for (0 = Auto): with settings
    /// not held to the sink's list, the SET_CONFIGURATION's maximum when
    /// above 53 ([`config_max_bitpool`], issue #839)
    pub max_bitpool: u8,
}

impl SbcParams {
    pub fn blocks(&self) -> u8 {
        if matches!(self.blocks, 4 | 8 | 12) { self.blocks } else { BLOCKS }
    }

    pub fn subbands(&self) -> u8 {
        if self.subbands == 4 { 4 } else { SUBBANDS }
    }

    pub fn allocation(&self) -> Allocation {
        self.allocation.unwrap_or(Allocation::Loudness)
    }

    /// The channel mode of a `kind` stream of `channels` input channels
    pub fn channel_mode(&self, kind: CodecKind, channels: u32) -> ChannelMode {
        if channels == 1 {
            ChannelMode::Mono
        } else if kind == CodecKind::SbcXq {
            ChannelMode::DualChannel
        } else {
            self.channel_mode.unwrap_or(ChannelMode::JointStereo)
        }
    }

    /// Nothing asked for: today's setup
    pub fn is_default(&self) -> bool {
        *self == SbcParams::default()
    }

    /// The minimum bitpool of a SET_CONFIGURATION whose range would be
    /// `min..=max` (the sink's range, up to the codec's cap): the profile's
    /// minimum within it, else (Auto) `min`
    pub fn config_min_bitpool(&self, min: u8, max: u8) -> u8 {
        match self.min_bitpool {
            0 => min,
            n => n.clamp(min.min(max), max),
        }
    }
}

impl ChannelMode {
    /// "mono", "dual_channel", "stereo", "joint_stereo" (profiles, IPC)
    pub fn key(self) -> &'static str {
        match self {
            ChannelMode::Mono => "mono",
            ChannelMode::DualChannel => "dual_channel",
            ChannelMode::Stereo => "stereo",
            ChannelMode::JointStereo => "joint_stereo",
        }
    }

    pub fn from_key(key: &str) -> Option<ChannelMode> {
        ChannelMode::ALL.into_iter().find(|m| m.key() == key)
    }
}

impl Allocation {
    /// "loudness", "snr" (profiles, IPC)
    pub fn key(self) -> &'static str {
        match self {
            Allocation::Loudness => "loudness",
            Allocation::Snr => "snr",
        }
    }

    pub fn from_key(key: &str) -> Option<Allocation> {
        [Allocation::Loudness, Allocation::Snr].into_iter().find(|a| a.key() == key)
    }
}

/// SBC XQ bitpool (per channel, dual channel; mono takes the same) for a
/// quality mode and sample rate:
/// - High: 47 at 44.1 kHz (the "SBC XQ" of Android custom ROMs and
///   pulseaudio-modules-bt: 200-byte frames, ~551 kbps), 43 at 48 kHz (the
///   same ~552 kbps). Three frames and the media payload header fill one
///   2-DH5 packet, five one 3-DH5.
/// - Standard: 43 / 39, PipeWire's SBC-XQ default (a2dp-codec-sbc.c,
///   default_bitpool): the ~512 kbps every A2DP 1.2 sink has to take.
/// - Mobile: 32 / 29, PipeWire's dual channel default without XQ (~385 kbps).
pub fn xq_bitpool(quality: Quality, sample_rate: u32) -> u8 {
    let (at_44100, at_48000) = match quality {
        Quality::High | Quality::MediumHigh | Quality::LowLatency => (47, 43),
        Quality::Standard => (43, 39),
        Quality::Mobile => (32, 29),
    };
    if sample_rate == 44100 { at_44100 } else { at_48000 }
}

/// Largest SBC XQ bitpool at a sample rate (any quality): the maximum the
/// SET_CONFIGURATION gives
pub fn xq_max_bitpool(sample_rate: u32) -> u8 {
    xq_bitpool(Quality::High, sample_rate)
}
