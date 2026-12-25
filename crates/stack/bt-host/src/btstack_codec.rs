//! BTstack's A2DP codec calls and events as raw codec information
//! (BTstack only).
//!
//! The stack hands every codec up as its raw codec information
//! ([`bt_api::RawSep`]) and takes each SET_CONFIGURATION the same way
//! ([`bt_api::SetConfiguration`]). BTstack does so for vendor codecs, but
//! takes SBC and AAC apart:
//!
//! - Capabilities: BTstack parses SBC's and AAC's into fields. Their codec
//!   information elements are rebuilt here (A2DP 4.3.2 and 4.5.2), bit for
//!   bit as the device sent them. Other codec types BTstack parses
//!   (MPEG-1,2 Audio, ATRAC, MPEG-D USAC) are not handed up, as before.
//! - Configuration: BTstack configures SBC and AAC from fields and stores
//!   their bytes itself. The bytes from above are read back into those
//!   fields ([`SbcArgs`], [`AacArgs`]), so BTstack sends the same bytes.
//! - The configuration a device set itself: BTstack's events give the
//!   bytes only for codecs other than SBC and AAC ([`configured_info`]).
//!   For the sink tool's endpoints SBC's and AAC's are rebuilt here from
//!   the event's fields ([`sink_configured`]).
//!
//! This is the only place in the stack that knows a codec's layout, and
//! only because BTstack takes it apart. An own stack hands the bytes up as
//! they come.

use bt_api::{RawSep, SetConfiguration};
use btstack_sys::Stack;
use btstack_sys::consts::*;

use crate::events::{le16, le24, subevent, u8_at};

/// AVDTP media codec types of the codecs BTstack parses itself
pub(crate) const CODEC_TYPE_SBC: u8 = 0x00;
pub(crate) const CODEC_TYPE_AAC: u8 = 0x02;

/// The fields of BTstack's SBC capability event
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct SbcFields {
    pub sampling_frequency: u8,
    pub channel_mode: u8,
    pub block_length: u8,
    pub subbands: u8,
    pub allocation_method: u8,
    pub min_bitpool: u8,
    pub max_bitpool: u8,
}

impl SbcFields {
    /// The SBC codec information BTstack split into these fields
    pub fn info(&self) -> Vec<u8> {
        vec![
            (self.sampling_frequency << 4) | (self.channel_mode & 0x0F),
            (self.block_length << 4) | ((self.subbands & 0x03) << 2) | (self.allocation_method & 0x03),
            self.min_bitpool,
            self.max_bitpool,
        ]
    }
}

/// The fields of BTstack's AAC capability event
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct AacFields {
    pub object_types: u8,
    pub sampling_frequency: u16,
    pub channels: u8,
    pub bit_rate: u32,
    pub vbr: bool,
    pub drc: bool,
}

impl AacFields {
    /// The AAC codec information BTstack split into these fields
    pub fn info(&self) -> Vec<u8> {
        let freq = self.sampling_frequency & 0x0FFF;
        let rate = self.bit_rate & 0x7F_FFFF;
        vec![
            (self.object_types << 1) | u8::from(self.drc),
            (freq >> 4) as u8,
            (((freq & 0x0F) as u8) << 4) | (self.channels & 0x0F),
            (u8::from(self.vbr) << 7) | (rate >> 16) as u8,
            (rate >> 8) as u8,
            rate as u8,
        ]
    }
}

/// The SBC capability event's fields: subevent, cid, SEID, media type,
/// then the bitmaps and the bitpool range (12111111111)
pub(crate) fn sbc_fields(p: &[u8]) -> SbcFields {
    let at = |i: usize| u8_at(p, i).unwrap_or(0);
    SbcFields {
        sampling_frequency: at(7),
        channel_mode: at(8),
        block_length: at(9),
        subbands: at(10),
        allocation_method: at(11),
        min_bitpool: at(12),
        max_bitpool: at(13),
    }
}

/// The AAC capability event's fields: subevent, cid, SEID, media type,
/// object types, frequencies, channels, bit rate, VBR, DRC (1211121311)
pub(crate) fn aac_fields(p: &[u8]) -> AacFields {
    let at = |i: usize| u8_at(p, i).unwrap_or(0);
    AacFields {
        object_types: at(7),
        sampling_frequency: le16(p, 8).unwrap_or(0),
        channels: at(10),
        bit_rate: le24(p, 11).unwrap_or(0),
        vbr: at(14) != 0,
        drc: at(15) != 0,
    }
}

/// The raw codec capability in an A2DP capability event of BTstack's (SBC,
/// AAC or another codec); None for any other event, or one without its
/// codec information
pub(crate) fn raw_sep(p: &[u8]) -> Option<RawSep> {
    let seid = u8_at(p, 5).unwrap_or(0);
    match subevent(p)? {
        A2DP_SUBEVENT_SIGNALING_MEDIA_CODEC_SBC_CAPABILITY => {
            Some(RawSep { seid, codec_type: CODEC_TYPE_SBC, info: sbc_fields(p).info() })
        }
        A2DP_SUBEVENT_SIGNALING_MEDIA_CODEC_MPEG_AAC_CAPABILITY => {
            Some(RawSep { seid, codec_type: CODEC_TYPE_AAC, info: aac_fields(p).info() })
        }
        A2DP_SUBEVENT_SIGNALING_MEDIA_CODEC_OTHER_CAPABILITY => {
            // 12112LV: ... media type, codec type, length, information. The
            // length is the remote's; BTstack copies at most 30 bytes
            // (AVDTP_MAX_MEDIA_CODEC_INFORMATION_LENGTH): aptX Adaptive's
            // 40 arrive cut to 30, which still hold all it uses
            let len = le16(p, 9).unwrap_or(0) as usize;
            let info = p.get(11..).map(|rest| &rest[..len.min(rest.len())])?;
            Some(RawSep { seid, codec_type: u8_at(p, 7).unwrap_or(0xFF), info: info.to_vec() })
        }
        _ => None,
    }
}

/// AAC's sampling frequencies, from bit 0 of its codec information's 12
const AAC_RATES: [u32; 12] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000];

/// BTstack's arguments of an SBC SET_CONFIGURATION
/// (a2dp_source_set_config_sbc)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SbcArgs {
    pub sampling_frequency: u16,
    pub channel_mode: i32,
    pub block_length: i32,
    pub subbands: i32,
    pub allocation_method: i32,
    pub min_bitpool: u8,
    pub max_bitpool: u8,
}

impl SbcArgs {
    /// What BTstack takes to store `info` again (avdtp_config_sbc_store).
    /// A field without one choice set gives a value BTstack refuses. None:
    /// shorter than SBC's 4 bytes.
    pub fn from_info(info: &[u8]) -> Option<SbcArgs> {
        let &[b0, b1, min_bitpool, max_bitpool, ..] = info else { return None };
        Some(SbcArgs {
            sampling_frequency: match b0 >> 4 {
                0x08 => 16000,
                0x04 => 32000,
                0x02 => 44100,
                0x01 => 48000,
                _ => 0,
            },
            channel_mode: match b0 & 0x0F {
                0x08 => AVDTP_CHANNEL_MODE_MONO,
                0x04 => AVDTP_CHANNEL_MODE_DUAL_CHANNEL,
                0x02 => AVDTP_CHANNEL_MODE_STEREO,
                0x01 => AVDTP_CHANNEL_MODE_JOINT_STEREO,
                _ => AVDTP_CHANNEL_MODE_JOINT_STEREO + 1,
            },
            // BTstack's values are the bits
            block_length: i32::from(b1 >> 4),
            subbands: i32::from((b1 >> 2) & 0x03),
            allocation_method: i32::from(b1 & 0x03),
            min_bitpool,
            max_bitpool,
        })
    }
}

/// BTstack's arguments of an AAC SET_CONFIGURATION
/// (a2dp_source_set_config_mpeg_aac; DRC is always off)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AacArgs {
    pub object_type: i32,
    pub sampling_frequency: u32,
    pub channels: u8,
    pub bit_rate: u32,
    pub vbr: bool,
}

impl AacArgs {
    /// What BTstack takes to store `info` again
    /// (avdtp_config_mpeg_aac_store). A field without one choice set gives
    /// a value BTstack refuses. None: shorter than AAC's 6 bytes.
    pub fn from_info(info: &[u8]) -> Option<AacArgs> {
        let &[b0, b1, b2, b3, b4, b5, ..] = info else { return None };
        // MPEG-2 AAC-LC (bit 7) is BTstack's 1, then one up per bit
        let object = b0 & 0xFE;
        let object_type = if object.count_ones() == 1 { 8 - object.trailing_zeros() as i32 } else { 0 };
        let freq = (u16::from(b1) << 4) | u16::from(b2 >> 4);
        let sampling_frequency = if freq.count_ones() == 1 {
            AAC_RATES.get(freq.trailing_zeros() as usize).copied().unwrap_or(0)
        } else {
            0
        };
        Some(AacArgs {
            object_type,
            sampling_frequency,
            channels: match b2 & 0x0F {
                0x08 => 1,
                0x04 => 2,
                0x02 => 6,
                0x01 => 8,
                _ => 0,
            },
            bit_rate: (u32::from(b3 & 0x7F) << 16) | (u32::from(b4) << 8) | u32::from(b5),
            vbr: b3 & 0x80 != 0,
        })
    }
}

/// SET_CONFIGURATION of `config` from the local endpoint `local` on the
/// A2DP connection `cid`; BTstack's request status. SBC and AAC go through
/// BTstack's own calls, which take the fields and store the same bytes
/// again; every other codec type goes as its codec information.
pub(crate) fn set_configuration(stack: &Stack, cid: u16, local: u8, config: &SetConfiguration) -> u8 {
    let remote = config.remote_seid;
    match config.codec_type {
        CODEC_TYPE_SBC => match SbcArgs::from_info(&config.info) {
            Some(a) => stack.a2dp_set_config_sbc(
                cid,
                local,
                remote,
                a.sampling_frequency,
                a.channel_mode,
                a.block_length,
                a.subbands,
                a.allocation_method,
                a.min_bitpool,
                a.max_bitpool,
            ),
            None => ERROR_CODE_INVALID_HCI_COMMAND_PARAMETERS,
        },
        CODEC_TYPE_AAC => match AacArgs::from_info(&config.info) {
            Some(a) => stack.a2dp_set_config_aac(
                cid,
                local,
                remote,
                a.object_type,
                a.sampling_frequency,
                a.channels,
                a.bit_rate,
                a.vbr,
            ),
            None => ERROR_CODE_INVALID_HCI_COMMAND_PARAMETERS,
        },
        _ => stack.a2dp_set_config_other(cid, local, remote, &config.info),
    }
}

/// The codec information of the stream a device configured on one of our
/// endpoints, as BTstack's configuration event gives it: only for codecs
/// other than SBC and AAC (those BTstack hands as fields)
pub(crate) fn configured_info(p: &[u8]) -> Option<Vec<u8>> {
    (subevent(p) == Some(A2DP_SUBEVENT_SIGNALING_MEDIA_CODEC_OTHER_CONFIGURATION))
        .then(|| le16(p, 11).and_then(|n| p.get(13..13 + n as usize)).map(<[u8]>::to_vec))
        .flatten()
}

/// The configuration a source set on one of the sink tool's endpoints
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SinkConfigured {
    /// The local endpoint
    pub seid: u8,
    /// The codec information the source set
    pub info: Vec<u8>,
    /// SBC and AAC: the sample rate and channels of BTstack's event (for
    /// the log)
    pub format: Option<(u32, u8)>,
}

/// The configuration in an AVDTP configuration event of BTstack's sink
/// role; None for any other event
pub(crate) fn sink_configured(p: &[u8]) -> Option<SinkConfigured> {
    let at = |i: usize| u8_at(p, i).unwrap_or(0);
    let seid = at(5);
    match subevent(p)? {
        // 12111121111111: ... media type, frequency (Hz), channel mode,
        // channels, block length, subbands, allocation, bitpool range
        AVDTP_SUBEVENT_SIGNALING_MEDIA_CODEC_SBC_CONFIGURATION => {
            let rate = le16(p, 9).unwrap_or(0);
            let info = SbcFields {
                sampling_frequency: match rate {
                    16000 => 0x08,
                    32000 => 0x04,
                    44100 => 0x02,
                    48000 => 0x01,
                    _ => 0,
                },
                channel_mode: match i32::from(at(11)) {
                    AVDTP_CHANNEL_MODE_MONO => 0x08,
                    AVDTP_CHANNEL_MODE_DUAL_CHANNEL => 0x04,
                    AVDTP_CHANNEL_MODE_STEREO => 0x02,
                    AVDTP_CHANNEL_MODE_JOINT_STEREO => 0x01,
                    _ => 0,
                },
                block_length: match at(13) {
                    4 => 0x08,
                    8 => 0x04,
                    12 => 0x02,
                    16 => 0x01,
                    _ => 0,
                },
                subbands: match at(14) {
                    4 => 0x02,
                    8 => 0x01,
                    _ => 0,
                },
                // Its bits as they are
                allocation_method: at(15),
                min_bitpool: at(16),
                max_bitpool: at(17),
            }
            .info();
            Some(SinkConfigured { seid, info, format: Some((u32::from(rate), at(12))) })
        }
        // 121111131311: ... media type, object type, frequency (Hz, 24
        // bits), channels, bit rate, VBR, DRC
        AVDTP_SUBEVENT_SIGNALING_MEDIA_CODEC_MPEG_AAC_CONFIGURATION => {
            let rate = le24(p, 10).unwrap_or(0);
            let info = AacFields {
                // MPEG-2 AAC-LC is BTstack's 1 and the highest of 7 bits
                object_types: match at(9) {
                    t @ 1..=7 => 1 << (7 - t),
                    _ => 0,
                },
                sampling_frequency: AAC_RATES.iter().position(|&r| r == rate).map_or(0, |i| 1 << i),
                channels: match at(13) {
                    1 => 0x08,
                    2 => 0x04,
                    6 => 0x02,
                    8 => 0x01,
                    _ => 0,
                },
                bit_rate: le24(p, 14).unwrap_or(0),
                vbr: at(17) != 0,
                drc: at(18) != 0,
            }
            .info();
            Some(SinkConfigured { seid, info, format: Some((rate, at(13))) })
        }
        // 1211112LV: ... codec type, length, information
        AVDTP_SUBEVENT_SIGNALING_MEDIA_CODEC_OTHER_CONFIGURATION => {
            let len = le16(p, 11).unwrap_or(0) as usize;
            let info = p.get(13..13 + len).map(<[u8]>::to_vec).unwrap_or_default();
            Some(SinkConfigured { seid, info, format: None })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use a2dp_caps::caps::{AacCapabilities, AacObjectType, ConfigRequest, SbcCapabilities};
    use a2dp_caps::sbc::{Allocation, ChannelMode};

    use super::*;

    /// BTstack's SBC capability event of `info` (avdtp_util.c, as A2DP
    /// re-emits it)
    fn sbc_event(seid: u8, info: [u8; 4]) -> Vec<u8> {
        let mut e = vec![HCI_EVENT_A2DP_META, 12, A2DP_SUBEVENT_SIGNALING_MEDIA_CODEC_SBC_CAPABILITY, 0x41, 0x00];
        e.extend_from_slice(&[seid, 0x00]);
        e.extend_from_slice(&[info[0] >> 4, info[0] & 0x0F, info[1] >> 4, (info[1] & 0x0F) >> 2, info[1] & 0x03]);
        e.extend_from_slice(&[info[2], info[3]]);
        e
    }

    /// BTstack's AAC capability event of `info`
    fn aac_event(seid: u8, info: [u8; 6]) -> Vec<u8> {
        let freq = (u16::from(info[1]) << 4) | u16::from(info[2] >> 4);
        let rate = (u32::from(info[3] & 0x7F) << 16) | (u32::from(info[4]) << 8) | u32::from(info[5]);
        let mut e = vec![HCI_EVENT_A2DP_META, 14, A2DP_SUBEVENT_SIGNALING_MEDIA_CODEC_MPEG_AAC_CAPABILITY, 0x41, 0x00];
        e.extend_from_slice(&[seid, 0x00, info[0] >> 1]);
        e.extend_from_slice(&freq.to_le_bytes());
        e.push(info[2] & 0x0F);
        e.extend_from_slice(&rate.to_le_bytes()[..3]);
        e.extend_from_slice(&[info[3] >> 7, info[0] & 0x01]);
        e
    }

    /// The capabilities as the stack read them before: the event's fields
    fn old_sbc(p: &[u8]) -> SbcCapabilities {
        let f = sbc_fields(p);
        SbcCapabilities {
            sampling_frequency: f.sampling_frequency,
            channel_mode: f.channel_mode,
            block_length: f.block_length,
            subbands: f.subbands,
            allocation_method: f.allocation_method,
            min_bitpool: f.min_bitpool,
            max_bitpool: f.max_bitpool,
        }
    }

    fn old_aac(p: &[u8]) -> AacCapabilities {
        let f = aac_fields(p);
        AacCapabilities {
            object_types: f.object_types,
            sampling_frequency: f.sampling_frequency,
            channels: f.channels,
            bit_rate: f.bit_rate,
            vbr: f.vbr,
        }
    }

    #[test]
    fn sbc_capabilities_come_back_as_the_device_sent_them() {
        // Every first and second byte (all bits set, none set and all
        // between), with odd bitpool ranges
        for (min, max) in [(2, 53), (0, 255), (250, 2), (2, 250), (29, 29)] {
            for b0 in 0..=255u8 {
                for b1 in 0..=255u8 {
                    let info = [b0, b1, min, max];
                    let event = sbc_event(3, info);
                    let sep = raw_sep(&event).expect("an SBC capability");
                    assert_eq!((sep.seid, sep.codec_type, sep.info.as_slice()), (3, CODEC_TYPE_SBC, &info[..]));
                    assert_eq!(SbcCapabilities::from_info(&sep.info), Some(old_sbc(&event)), "{info:02X?}");
                }
            }
        }
    }

    #[test]
    fn aac_capabilities_come_back_as_the_device_sent_them() {
        let check = |info: [u8; 6]| {
            let event = aac_event(2, info);
            let sep = raw_sep(&event).expect("an AAC capability");
            assert_eq!((sep.seid, sep.codec_type, sep.info.as_slice()), (2, CODEC_TYPE_AAC, &info[..]));
            assert_eq!(AacCapabilities::from_info(&sep.info), Some(old_aac(&event)), "{info:02X?}");
        };
        // Each object type set (with and without DRC), all and none
        for b0 in 0..=255u8 {
            check([b0, 0x01, 0x8C, 0x84, 0xE2, 0x00]);
        }
        // Every sampling frequency bitmap with every channel bitmap
        for freq in 0..0x1000u16 {
            for channels in 0..16u8 {
                check([0x80, (freq >> 4) as u8, ((freq & 0x0F) as u8) << 4 | channels, 0x00, 0x00, 0x00]);
            }
        }
        // Bit rates (0 = not given, the largest of 23 bits), VBR or not,
        // MPEG-2 and MPEG-4 AAC-LC
        for rate in [0u32, 1, 128_000, 256_000, 320_000, 0x40_0000, 0x7F_FFFF] {
            for vbr in [false, true] {
                for object in [0x80, 0x40, 0xC0] {
                    let b3 = (u8::from(vbr) << 7) | (rate >> 16) as u8;
                    check([object, 0x01, 0x8C, b3, (rate >> 8) as u8, rate as u8]);
                }
            }
        }
        // Spread over everything else
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        for _ in 0..200_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let b = x.to_le_bytes();
            check([b[0], b[1], b[2], b[3], b[4], b[5]]);
        }
    }

    /// BTstack's SBC configuration event of `info`
    /// (avdtp_signaling_setup_media_codec_sbc_config_event)
    fn sbc_configured_event(seid: u8, info: [u8; 4]) -> Vec<u8> {
        let one = |bits: u8, values: [u16; 4]| values[bits.trailing_zeros() as usize];
        let mut e = vec![HCI_EVENT_AVDTP_META, 16, AVDTP_SUBEVENT_SIGNALING_MEDIA_CODEC_SBC_CONFIGURATION, 0x41, 0x00];
        e.extend_from_slice(&[seid, 1, 0, CODEC_TYPE_SBC]);
        e.extend_from_slice(&one(info[0] >> 4, [48000, 44100, 32000, 16000]).to_le_bytes());
        let mode = one(info[0] & 0x0F, [4, 3, 2, 1]) as u8;
        e.extend_from_slice(&[mode, if mode == 1 { 1 } else { 2 }]);
        e.push(one(info[1] >> 4, [16, 12, 8, 4]) as u8);
        e.push(if (info[1] >> 2) & 0x03 == 1 { 8 } else { 4 });
        e.extend_from_slice(&[info[1] & 0x03, info[2], info[3]]);
        e
    }

    /// BTstack's AAC configuration event of `info`
    /// (avdtp_signaling_setup_media_codec_mpec_aac_config_event)
    fn aac_configured_event(seid: u8, info: [u8; 6]) -> Vec<u8> {
        let freq = (u16::from(info[1]) << 4) | u16::from(info[2] >> 4);
        let mut e =
            vec![HCI_EVENT_AVDTP_META, 17, AVDTP_SUBEVENT_SIGNALING_MEDIA_CODEC_MPEG_AAC_CONFIGURATION, 0x41, 0x00];
        e.extend_from_slice(&[seid, 1, 0, CODEC_TYPE_AAC, 7 - (info[0] >> 1).trailing_zeros() as u8]);
        e.extend_from_slice(&AAC_RATES[freq.trailing_zeros() as usize].to_le_bytes()[..3]);
        e.push([8, 6, 2, 1][(info[2] & 0x0F).trailing_zeros() as usize]);
        e.extend_from_slice(&[info[5], info[4], info[3] & 0x7F, info[3] >> 7, info[0] & 0x01]);
        e
    }

    /// Every configuration BTstack takes (one bit of each field) comes back
    /// as the source sent it
    #[test]
    fn a_sources_configuration_comes_back_as_it_was_sent() {
        for freq in 0..4 {
            for mode in 0..4 {
                for blocks in 0..4 {
                    for subbands in 0..2 {
                        for allocation in 0..2 {
                            for (min, max) in [(2, 53), (2, 250), (29, 29)] {
                                let b0 = (0x10 << freq) | (1 << mode);
                                let b1 = (0x10 << blocks) | (0x04 << subbands) | (1 << allocation);
                                let info = [b0, b1, min, max];
                                let c = sink_configured(&sbc_configured_event(3, info)).unwrap();
                                assert_eq!((c.seid, c.info.as_slice()), (3, &info[..]));
                                let caps = SbcCapabilities::from_info(&info).unwrap();
                                let channels = if mode == 3 { 1 } else { 2 };
                                assert_eq!(c.format, Some((caps.sample_rates()[0], channels)));
                            }
                        }
                    }
                }
            }
        }
        for object in 1..8 {
            for freq in 0..12 {
                for channels in 0..4 {
                    for rate in [0u32, 1, 128_000, 320_000, 0x7F_FFFF] {
                        for (vbr, drc) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                            let f = 1u16 << freq;
                            let info = [
                                (1 << object) | drc,
                                (f >> 4) as u8,
                                ((f as u8 & 0x0F) << 4) | (1 << channels),
                                (vbr << 7) | (rate >> 16) as u8,
                                (rate >> 8) as u8,
                                rate as u8,
                            ];
                            let c = sink_configured(&aac_configured_event(2, info)).unwrap();
                            assert_eq!((c.seid, c.info.as_slice()), (2, &info[..]));
                            let caps = AacCapabilities::from_info(&info).unwrap();
                            let count = [8, 6, 2, 1][channels];
                            assert_eq!(c.format, Some((caps.sample_rates()[0], count)));
                        }
                    }
                }
            }
        }
        let aptx = [0x4F, 0, 0, 0, 1, 0, 0x12];
        let mut e =
            vec![HCI_EVENT_AVDTP_META, 18, AVDTP_SUBEVENT_SIGNALING_MEDIA_CODEC_OTHER_CONFIGURATION, 0x41, 0x00];
        e.extend_from_slice(&[4, 1, 0, 0, 0xFF, 0, 7, 0]);
        e.extend_from_slice(&aptx);
        assert_eq!(sink_configured(&e), Some(SinkConfigured { seid: 4, info: aptx.to_vec(), format: None }));
        assert_eq!(sink_configured(&[HCI_EVENT_AVDTP_META, 3, AVDTP_SUBEVENT_SIGNALING_ACCEPT, 0x41, 0]), None);
    }

    #[test]
    fn a_vendor_capability_is_handed_up_as_btstack_copied_it() {
        // 12112LV: ... media type, codec type, length (the remote's), the
        // information BTstack kept (at most 30 bytes)
        let ldac = [0x2D, 0x01, 0x00, 0x00, 0xAA, 0x00, 0x3C, 0x07];
        let mut event = vec![HCI_EVENT_A2DP_META, 0, A2DP_SUBEVENT_SIGNALING_MEDIA_CODEC_OTHER_CAPABILITY, 0x41, 0x00];
        event.extend_from_slice(&[6, 0x00, 0xFF, 0x00, ldac.len() as u8, 0x00]);
        event.extend_from_slice(&ldac);
        let sep = raw_sep(&event).unwrap();
        assert_eq!((sep.seid, sep.codec_type, sep.info.as_slice()), (6, 0xFF, &ldac[..]));
        // aptX Adaptive's 40 bytes, cut to 30
        let mut long = vec![HCI_EVENT_A2DP_META, 0, A2DP_SUBEVENT_SIGNALING_MEDIA_CODEC_OTHER_CAPABILITY, 0x41, 0x00];
        long.extend_from_slice(&[4, 0x00, 0xFF, 0x00, 40, 0x00]);
        long.extend_from_slice(&[0xD7; 30]);
        assert_eq!(raw_sep(&long).unwrap().info.len(), 30);
        // Other events carry no capability
        assert_eq!(raw_sep(&[HCI_EVENT_A2DP_META, 3, A2DP_SUBEVENT_SIGNALING_CAPABILITIES_COMPLETE, 0x41, 0]), None);
    }

    /// The arguments bt-host gave BTstack for a configuration before
    /// (app::send_config)
    fn old_sbc_args(req: &ConfigRequest) -> SbcArgs {
        let ConfigRequest::Sbc {
            sampling_frequency,
            channel_mode,
            blocks,
            subbands,
            allocation,
            min_bitpool,
            max_bitpool,
        } = req
        else {
            unreachable!()
        };
        SbcArgs {
            sampling_frequency: *sampling_frequency,
            channel_mode: match channel_mode {
                ChannelMode::Mono => AVDTP_CHANNEL_MODE_MONO,
                ChannelMode::DualChannel => AVDTP_CHANNEL_MODE_DUAL_CHANNEL,
                ChannelMode::Stereo => AVDTP_CHANNEL_MODE_STEREO,
                ChannelMode::JointStereo => AVDTP_CHANNEL_MODE_JOINT_STEREO,
            },
            block_length: match blocks {
                4 => AVDTP_SBC_BLOCK_LENGTH_4,
                8 => AVDTP_SBC_BLOCK_LENGTH_8,
                12 => AVDTP_SBC_BLOCK_LENGTH_12,
                _ => AVDTP_SBC_BLOCK_LENGTH_16,
            },
            subbands: if *subbands == 4 { AVDTP_SBC_SUBBANDS_4 } else { AVDTP_SBC_SUBBANDS_8 },
            allocation_method: match allocation {
                Allocation::Loudness => AVDTP_SBC_ALLOCATION_METHOD_LOUDNESS,
                Allocation::Snr => AVDTP_SBC_ALLOCATION_METHOD_SNR,
            },
            min_bitpool: *min_bitpool,
            max_bitpool: *max_bitpool,
        }
    }

    fn old_aac_args(req: &ConfigRequest) -> AacArgs {
        let ConfigRequest::Aac { object_type, sampling_frequency, channels, bit_rate, vbr } = req else {
            unreachable!()
        };
        AacArgs {
            object_type: match object_type {
                AacObjectType::Mpeg2Lc => AVDTP_AAC_MPEG2_LC,
                AacObjectType::Mpeg4Lc => AVDTP_AAC_MPEG4_LC,
            },
            sampling_frequency: *sampling_frequency,
            channels: *channels,
            bit_rate: *bit_rate,
            vbr: *vbr,
        }
    }

    /// The bytes BTstack sends for `a` (avdtp_config_sbc_store), None when
    /// it refuses them
    fn btstack_sbc_store(a: &SbcArgs) -> Option<[u8; 4]> {
        if a.channel_mode > AVDTP_CHANNEL_MODE_JOINT_STEREO || a.allocation_method > AVDTP_SBC_ALLOCATION_METHOD_SNR {
            return None;
        }
        if ![1, 2, 4, 8].contains(&a.block_length) || ![1, 2].contains(&a.subbands) {
            return None;
        }
        if a.min_bitpool < 2 || a.min_bitpool > 250 || a.min_bitpool > a.max_bitpool || a.max_bitpool > 250 {
            return None;
        }
        let freq = [48000u16, 44100, 32000, 16000].iter().position(|&f| f == a.sampling_frequency)?;
        Some([
            ((1u8 << freq) << 4) | (1 << (3 - (a.channel_mode - AVDTP_CHANNEL_MODE_MONO))),
            ((a.block_length as u8) << 4) | ((a.subbands as u8) << 2) | a.allocation_method as u8,
            a.min_bitpool,
            a.max_bitpool,
        ])
    }

    /// The bytes BTstack sends for `a` (avdtp_config_mpeg_aac_store, DRC
    /// off), None when it refuses them
    fn btstack_aac_store(a: &AacArgs) -> Option<[u8; 6]> {
        if !(1..=7).contains(&a.object_type) {
            return None;
        }
        let channels = match a.channels {
            1 => 0x08,
            2 => 0x04,
            6 => 0x02,
            8 => 0x01,
            _ => return None,
        };
        // BTstack's rate parameter is 16 bits
        const RATES: [u32; 12] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000];
        let freq = 1u16 << RATES.iter().position(|&r| r == u32::from(a.sampling_frequency as u16))?;
        Some([
            1 << (7 - (a.object_type - AVDTP_AAC_MPEG2_LC)),
            (freq >> 4) as u8,
            (((freq & 0x0F) as u8) << 4) | channels,
            (u8::from(a.vbr) << 7) | ((a.bit_rate >> 16) & 0x7F) as u8,
            (a.bit_rate >> 8) as u8,
            a.bit_rate as u8,
        ])
    }

    #[test]
    fn sbc_configurations_send_the_same_bytes() {
        let modes = [ChannelMode::Mono, ChannelMode::DualChannel, ChannelMode::Stereo, ChannelMode::JointStereo];
        let mut sent = 0;
        // The rates a2dp-caps configures and the others SBC has; odd values
        // (rates SBC lacks, block and subband counts it lacks)
        for sampling_frequency in [44100, 48000, 16000, 32000, 8000, 22050, 0] {
            for channel_mode in modes {
                for blocks in [4, 8, 12, 16, 5] {
                    for subbands in [4, 8, 6] {
                        for allocation in [Allocation::Loudness, Allocation::Snr] {
                            for min_bitpool in [0, 1, 2, 29, 53, 250, 251, 255] {
                                for max_bitpool in 0..=255 {
                                    let req = ConfigRequest::Sbc {
                                        sampling_frequency,
                                        channel_mode,
                                        blocks,
                                        subbands,
                                        allocation,
                                        min_bitpool,
                                        max_bitpool,
                                    };
                                    let (codec_type, info) = req.codec_info();
                                    assert_eq!(codec_type, CODEC_TYPE_SBC);
                                    let now = SbcArgs::from_info(&info).unwrap();
                                    let before = old_sbc_args(&req);
                                    if [44100, 48000, 16000, 32000].contains(&sampling_frequency) {
                                        assert_eq!(now, before, "{req:?}");
                                    } else {
                                        // A rate SBC lacks: BTstack refused it, and refuses
                                        // the rate's bits left clear
                                        assert_eq!(now, SbcArgs { sampling_frequency: 0, ..before });
                                    }
                                    let bytes = btstack_sbc_store(&before);
                                    assert_eq!(btstack_sbc_store(&now), bytes, "{req:?}");
                                    if let Some(b) = bytes {
                                        assert_eq!(b.as_slice(), info.as_slice(), "{req:?}");
                                        sent += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(sent > 0);
    }

    #[test]
    fn aac_configurations_send_the_same_bytes() {
        let rates = [8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000, 64000, 88200, 96000];
        let mut sent = 0;
        // Every rate AAC has, one that wraps to 44.1 kHz in BTstack's 16
        // bits, and odd ones; channel counts AAC has and lacks
        for sampling_frequency in rates.into_iter().chain([44100 + 65536, 0, 7000]) {
            for object_type in [AacObjectType::Mpeg2Lc, AacObjectType::Mpeg4Lc] {
                for channels in [1, 2, 6, 8, 0, 3] {
                    for bit_rate in [0, 1, 128_000, 256_000, 320_000, 0x7F_FFFF, 0x80_0000, u32::MAX] {
                        for vbr in [false, true] {
                            let req = ConfigRequest::Aac { object_type, sampling_frequency, channels, bit_rate, vbr };
                            let (codec_type, info) = req.codec_info();
                            assert_eq!(codec_type, CODEC_TYPE_AAC);
                            let now = AacArgs::from_info(&info).unwrap();
                            let before = old_aac_args(&req);
                            assert_eq!((now.object_type, now.vbr), (before.object_type, before.vbr));
                            assert_eq!(now.bit_rate, before.bit_rate & 0x7F_FFFF, "BTstack sends 23 bits");
                            let bytes = btstack_aac_store(&before);
                            assert_eq!(btstack_aac_store(&now), bytes, "{req:?}");
                            if let Some(b) = bytes {
                                assert_eq!(b.as_slice(), info.as_slice(), "{req:?}");
                                sent += 1;
                            }
                        }
                    }
                }
            }
        }
        assert!(sent > 0);
    }

    #[test]
    fn short_sbc_or_aac_information_is_not_sent() {
        assert_eq!(SbcArgs::from_info(&[0x21, 0x15, 2]), None);
        assert_eq!(AacArgs::from_info(&[0x80, 0x01, 0x84, 0x83, 0xE8]), None);
    }
}
