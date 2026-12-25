//! The codecs' side of the stack's A2DP boundary. The stack (bt-host)
//! knows no codec: it takes its endpoints ([`setup`]) and each
//! SET_CONFIGURATION ([`set_configuration`]) as raw codec information, and
//! hands a device's stream endpoints up the same way ([`RemoteSeps`]).
//! This reads them into [`RemoteCaps`] and tells the stack what to log and
//! ask for while the discovery runs ([`Observer`]).
//!
//! An endpoint's tag is its codec's place in [`CodecKind::ALL`]
//! ([`tag`], [`kind_of`]).
//!
//! The info lines written here keep their text: the diagnostics and the
//! emulator test read them ("remote supports …", "capability discovery
//! complete (…)"). The stack logs them where it was before, under its own
//! target.

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use bt_api::a2dp::{A2dpSetup, CapsObserver, EndpointDef, RawSep, RemoteSeps, SepHint, SetConfiguration};
use bt_api::{A2dpSource, ReconnectError};
use codec::CodecKind;
use codec::caps::{
    AacCapabilities, CODEC_TYPE_AAC, CODEC_TYPE_SBC, Configuration, LocalEndpoint, RemoteCaps, SbcCapabilities,
    VendorCapability,
};

/// What the stack takes from the codecs when it starts: the source
/// endpoints of the codecs built in (in v1's slot order) and the sink
/// tool's
pub fn setup() -> A2dpSetup {
    A2dpSetup {
        source: codec::caps::local_endpoints().iter().map(endpoint).collect(),
        sink: codec::caps::sink_endpoints().iter().map(endpoint).collect(),
        observer: Arc::new(Observer),
    }
}

fn endpoint(ep: &LocalEndpoint) -> EndpointDef {
    EndpointDef {
        tag: tag(ep.kind),
        label: ep.kind.name(),
        codec_type: ep.codec_type,
        caps: ep.caps.clone(),
        config: ep.config.clone(),
    }
}

/// The tag of the endpoint of `kind`'s own codec
pub fn tag(kind: CodecKind) -> u16 {
    CodecKind::ALL.iter().position(|&k| k == kind).unwrap_or(usize::MAX) as u16
}

/// The codec whose endpoint has `tag`
pub fn kind_of(tag: u16) -> Option<CodecKind> {
    CodecKind::ALL.get(usize::from(tag)).copied()
}

/// The sink tool's endpoints a source sees when `chosen` are offered
/// ([`codec::caps::sink_codecs`]), by tag
pub fn sink_listed(chosen: &[CodecKind]) -> Vec<u16> {
    codec::caps::sink_codecs(chosen).into_iter().map(tag).collect()
}

/// `config` as the stack sends it: from the endpoint the codec streams on
/// (SBC XQ: SBC's)
pub fn set_configuration(config: &Configuration) -> SetConfiguration {
    let (codec_type, info) = config.request.codec_info();
    SetConfiguration {
        tag: tag(codec::caps::endpoint_kind(config.kind)),
        label: config.kind.name(),
        remote_seid: config.remote_seid,
        codec_type,
        info,
    }
}

/// A stream set up again ([`bt_api::Reconnected`]), with the
/// configuration as the codecs built it
#[derive(Debug, Clone)]
pub struct Reconnected {
    pub remote: RemoteSeps,
    pub config: Configuration,
    pub mtu: u16,
}

/// `rebuild` as the stack calls it, and what it built: the stack streams
/// with the last one it got back
struct Rebuild<'a> {
    rebuild: &'a dyn Fn(&RemoteCaps) -> Option<Configuration>,
    built: RefCell<Vec<Configuration>>,
}

impl<'a> Rebuild<'a> {
    fn new(rebuild: &'a dyn Fn(&RemoteCaps) -> Option<Configuration>) -> Rebuild<'a> {
        Rebuild { rebuild, built: RefCell::new(Vec::new()) }
    }

    fn call(&self, seps: &RemoteSeps) -> Option<SetConfiguration> {
        let config = (self.rebuild)(&remote_caps(seps))?;
        let raw = set_configuration(&config);
        self.built.borrow_mut().push(config);
        Some(raw)
    }

    /// The stack streams only with a configuration it got from here
    fn done(self, r: bt_api::Reconnected) -> Result<Reconnected, ReconnectError> {
        let built = self.built.into_inner();
        let Some(config) = built.into_iter().rev().find(|c| set_configuration(c) == r.config) else {
            tracing::warn!("reconnect: the stack streams with a configuration not built here");
            return Err(ReconnectError::Failed);
        };
        Ok(Reconnected { remote: r.remote, config, mtu: r.mtu })
    }
}

/// [`BtHost::reconnect`] with the configuration built from [`RemoteCaps`]
pub fn reconnect(
    host: &dyn A2dpSource,
    rebuild: &dyn Fn(&RemoteCaps) -> Option<Configuration>,
) -> Result<Reconnected, ReconnectError> {
    let r = Rebuild::new(rebuild);
    let up = host.reconnect(&|seps| r.call(seps))?;
    r.done(up)
}

/// [`BtHost::configure_and_start`] with the configuration built from
/// [`RemoteCaps`]
pub fn configure_and_start(
    host: &dyn A2dpSource,
    remote: RemoteSeps,
    before: &Configuration,
    rebuild: &dyn Fn(&RemoteCaps) -> Option<Configuration>,
) -> Result<Reconnected, ReconnectError> {
    let r = Rebuild::new(rebuild);
    let up = host.configure_and_start(remote, &set_configuration(before), &|seps| r.call(seps))?;
    r.done(up)
}

/// The last endpoints read and what was read from them: the discovery's
/// summary and the connect that follows it read the same ones
static LAST: Mutex<Option<(RemoteSeps, RemoteCaps)>> = Mutex::new(None);

/// What a device's endpoints offer, read in the order they arrived
pub fn remote_caps(seps: &RemoteSeps) -> RemoteCaps {
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((s, caps)) = last.as_ref()
        && s == seps
    {
        return caps.clone();
    }
    let caps = read(seps);
    *last = Some((seps.clone(), caps.clone()));
    caps
}

fn read(seps: &RemoteSeps) -> RemoteCaps {
    let mut caps = RemoteCaps::default();
    for sep in &seps.seps {
        caps.add_raw(sep.seid, sep.codec_type, &sep.info);
    }
    caps.audio_sinks = seps.audio_sinks;
    caps.audio_sinks_in_use = seps.audio_sinks_in_use;
    caps
}

/// Tells the stack what a device's endpoints are while it discovers them
pub struct Observer;

impl CapsObserver for Observer {
    fn sep(&self, sep: &RawSep) -> SepHint {
        let seid = sep.seid;
        let info = sep.info.as_slice();
        match sep.codec_type {
            CODEC_TYPE_SBC => {
                let log = SbcCapabilities::from_info(info).map(|sbc| {
                    format!(
                        "remote supports SBC (SEID {seid}, frequencies 0x{:X}, channel modes 0x{:X}, blocks 0x{:X}, \
                         subbands 0x{:X}, allocation 0x{:X}, bitpool {}-{}){}",
                        sbc.sampling_frequency,
                        sbc.channel_mode,
                        sbc.block_length,
                        sbc.subbands,
                        sbc.allocation_method,
                        sbc.min_bitpool,
                        sbc.max_bitpool,
                        match codec::caps::sbc_xq_refusal(&sbc) {
                            None => " - SBC XQ possible".to_string(),
                            Some(why) => format!(" - no SBC XQ: {why}"),
                        }
                    )
                });
                SepHint { wants_link_clock: false, log }
            }
            CODEC_TYPE_AAC => {
                let log = AacCapabilities::from_info(info).map(|aac| {
                    format!(
                        "remote supports AAC (SEID {seid}, object types 0x{:X}, frequencies 0x{:X}, channels 0x{:X}, \
                         bit rate {}, VBR {}){}",
                        aac.object_types,
                        aac.sampling_frequency,
                        aac.channels,
                        aac.bit_rate,
                        aac.vbr,
                        if codec::caps::aac_usable(&aac) { "" } else { " - not usable" }
                    )
                });
                SepHint { wants_link_clock: false, log }
            }
            // Whether a vendor codec is taken does not depend on the
            // endpoints before it
            _ => match RemoteCaps::default().add_vendor(seid, info) {
                VendorCapability::Taken(kind) => SepHint {
                    wants_link_clock: codec::descriptor(kind).is_some_and(|c| c.wants_link_clock()),
                    log: Some(format!("remote supports {kind} (SEID {seid}, {info:02X?})")),
                },
                VendorCapability::Ignored(kind, why) => SepHint {
                    wants_link_clock: false,
                    log: Some(format!("remote supports {kind} (SEID {seid}) - {why}, ignored")),
                },
                VendorCapability::AptxAdaptive => SepHint {
                    wants_link_clock: false,
                    log: Some(format!(
                        "remote supports aptX Adaptive (SEID {seid}) - not built in; classic aptX is used only \
                         if the remote lists it"
                    )),
                },
                VendorCapability::Unknown { vendor_id, codec_id } => SepHint {
                    wants_link_clock: false,
                    log: Some(format!(
                        "remote vendor codec 0x{vendor_id:08X}/0x{codec_id:04X} (SEID {seid}) - unsupported"
                    )),
                },
                VendorCapability::TooShort => SepHint::default(),
            },
        }
    }

    fn summary(&self, seps: &RemoteSeps) -> String {
        let c = remote_caps(seps);
        format!(
            "LDAC={} aptX HD={} aptX LL={} aptX={} aptX Adaptive={}{} SBC={} SBC XQ={} AAC={} LHDC V5={} Opus={} \
             Opus 05={} SSC={} FastStream={}{}",
            c.offered(CodecKind::Ldac),
            c.offered(CodecKind::AptxHd),
            c.offered(CodecKind::AptxLl),
            c.offered(CodecKind::Aptx),
            c.aptx_adaptive(),
            if c.aptx_adaptive() && !c.offered(CodecKind::AptxAdaptive) { " [not usable]" } else { "" },
            c.offered(CodecKind::Sbc),
            c.has(CodecKind::SbcXq),
            c.offered(CodecKind::Aac),
            c.offered(CodecKind::LhdcV5),
            c.offered(CodecKind::Opus),
            c.offered(CodecKind::Opus05),
            c.offered(CodecKind::Ssc),
            c.offered(CodecKind::FastStream),
            if c.audio_sinks_in_use > 0 {
                format!(", {} of {} audio sink SEP(s) in use", c.audio_sinks_in_use, c.audio_sinks)
            } else {
                String::new()
            }
        )
    }

    fn output_summary(&self, seps: &RemoteSeps) -> String {
        format!("best: {:?}", remote_caps(seps).best())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sep(seid: u8, codec_type: u8, info: &[u8]) -> RawSep {
        RawSep { seid, codec_type, info: info.to_vec() }
    }

    const LDAC: [u8; 8] = [0x2D, 0x01, 0x00, 0x00, 0xAA, 0x00, 0x3C, 0x07];

    fn emulator_sink() -> RemoteSeps {
        RemoteSeps {
            seps: vec![
                sep(1, CODEC_TYPE_SBC, &[0xFF, 0xFF, 2, 53]),
                sep(2, CODEC_TYPE_AAC, &[0xC0, 0x01, 0x8C, 0x84, 0xE2, 0x00]),
                sep(6, 0xFF, &LDAC),
                // Mono-only aptX: ignored
                sep(7, 0xFF, &[0x4F, 0x00, 0x00, 0x00, 0x01, 0x00, 0x21]),
                sep(8, 0xFF, &[0x34, 0x12, 0x00, 0x00, 0x78, 0x56, 0x00]),
            ],
            audio_sinks: 6,
            audio_sinks_in_use: 1,
        }
    }

    #[test]
    fn endpoints_read_as_the_stack_read_them_before() {
        let seps = emulator_sink();
        let mut before = RemoteCaps::default();
        before.add_sbc_caps(
            1,
            SbcCapabilities {
                sampling_frequency: 0x0F,
                channel_mode: 0x0F,
                block_length: 0x0F,
                subbands: 0x03,
                allocation_method: 0x03,
                min_bitpool: 2,
                max_bitpool: 53,
            },
        );
        before.add_aac_caps(
            2,
            AacCapabilities {
                object_types: 0x60,
                sampling_frequency: 0x018,
                channels: 0x0C,
                bit_rate: 320_000,
                vbr: true,
            },
        );
        before.add_vendor(6, &LDAC);
        before.add_vendor(7, &seps.seps[3].info);
        before.add_vendor(8, &seps.seps[4].info);
        before.audio_sinks = 6;
        before.audio_sinks_in_use = 1;
        assert_eq!(read(&seps), before);
        assert_eq!(remote_caps(&seps), before);
        // The second read is the first's
        assert_eq!(remote_caps(&seps), before);
    }

    #[test]
    fn the_log_lines_keep_their_text() {
        let seps = emulator_sink();
        let lines: Vec<_> = seps.seps.iter().map(|s| Observer.sep(s)).collect();
        assert_eq!(
            lines[0].log.as_deref(),
            Some(
                "remote supports SBC (SEID 1, frequencies 0xF, channel modes 0xF, blocks 0xF, subbands 0x3, \
                 allocation 0x3, bitpool 2-53) - SBC XQ possible"
            )
        );
        assert_eq!(
            lines[1].log.as_deref(),
            Some(
                "remote supports AAC (SEID 2, object types 0x60, frequencies 0x18, channels 0xC, bit rate 320000, \
                 VBR true)"
            )
        );
        assert_eq!(lines[2].log.as_deref(), Some("remote supports LDAC (SEID 6, [2D, 01, 00, 00, AA, 00, 3C, 07])"));
        assert_eq!(lines[3].log.as_deref(), Some("remote supports aptX (SEID 7) - no stereo, ignored"));
        assert_eq!(lines[4].log.as_deref(), Some("remote vendor codec 0x00001234/0x5678 (SEID 8) - unsupported"));
        assert!(lines.iter().all(|h| !h.wants_link_clock));
        assert_eq!(
            Observer.summary(&seps),
            "LDAC=true aptX HD=false aptX LL=false aptX=false aptX Adaptive=false SBC=true SBC XQ=true AAC=true \
             LHDC V5=false Opus=false Opus 05=false SSC=false FastStream=false, 1 of 6 audio sink SEP(s) in use"
        );
        assert_eq!(Observer.output_summary(&seps), "best: Some(Ldac)");
        // No SBC XQ, an AAC that is not usable, too short to read
        let odd = Observer.sep(&sep(1, CODEC_TYPE_SBC, &[0x21, 0x15, 2, 35])).log.unwrap();
        assert!(odd.ends_with("bitpool 2-35) - no SBC XQ: no dual channel"), "{odd}");
        let he = Observer.sep(&sep(2, CODEC_TYPE_AAC, &[0x04, 0x01, 0x88, 0x00, 0x00, 0x00])).log.unwrap();
        assert!(he.ends_with("bit rate 0, VBR false) - not usable"), "{he}");
        assert_eq!(Observer.sep(&sep(1, CODEC_TYPE_SBC, &[0xFF])), SepHint::default());
        assert_eq!(Observer.sep(&sep(9, 0xFF, &[0x4F, 0x00])), SepHint::default());
    }

    #[test]
    fn aptx_adaptive_asks_for_the_piconet_clock_when_built_in() {
        let mut info = vec![0xD7, 0x00, 0x00, 0x00, 0xAD, 0x00];
        info.extend_from_slice(&[0x10, 0x02]);
        info.resize(30, 0);
        let hint = Observer.sep(&sep(4, 0xFF, &info));
        assert_eq!(hint.wants_link_clock, codec::descriptor(CodecKind::AptxAdaptive).is_some());
        assert!(hint.log.unwrap().starts_with("remote supports aptX Adaptive (SEID 4"));
    }

    #[test]
    fn the_stack_registers_the_endpoints_it_did_before_in_their_order() {
        let a2dp = setup();
        let source = codec::caps::local_endpoints();
        assert_eq!(a2dp.source.len(), source.len());
        assert!(source.len() <= 12);
        for (def, ep) in a2dp.source.iter().zip(&source) {
            assert_eq!((def.codec_type, &def.caps, &def.config), (ep.codec_type, &ep.caps, &ep.config));
            assert_eq!((kind_of(def.tag), def.label), (Some(ep.kind), ep.kind.name()));
        }
        let sink = codec::caps::sink_endpoints();
        assert_eq!(a2dp.sink.len(), sink.len());
        for (def, ep) in a2dp.sink.iter().zip(&sink) {
            assert_eq!((def.codec_type, &def.caps, &def.config), (ep.codec_type, &ep.caps, &ep.config));
            assert_eq!(kind_of(def.tag), Some(ep.kind));
        }
        for kind in CodecKind::ALL {
            assert_eq!(kind_of(tag(kind)), Some(kind));
        }
        assert_eq!(kind_of(u16::MAX), None);
        // The sink tool lists SBC always, the chosen in its order
        assert_eq!(sink_listed(&[CodecKind::Aac]), [tag(CodecKind::Sbc), tag(CodecKind::Aac)]);
    }

    #[test]
    fn a_configuration_goes_from_the_endpoint_its_codec_streams_on() {
        let mut remote = RemoteCaps::default();
        remote.add_raw(1, CODEC_TYPE_SBC, &[0xFF, 0xFF, 2, 53]);
        remote.add_raw(6, 0xFF, &LDAC);
        let xq = remote.configuration(CodecKind::SbcXq, 48000, 2, 16).unwrap();
        let raw = set_configuration(&xq);
        assert_eq!((kind_of(raw.tag), raw.label, raw.remote_seid), (Some(CodecKind::Sbc), "SBC XQ", 1));
        assert_eq!((raw.codec_type, raw.info.as_slice()), (CODEC_TYPE_SBC, &[0x14, 0x15, 2, 43][..]));
        let ldac = remote.configuration(CodecKind::Ldac, 96000, 2, 24).unwrap();
        let raw = set_configuration(&ldac);
        assert_eq!((kind_of(raw.tag), raw.label, raw.remote_seid), (Some(CodecKind::Ldac), "LDAC", 6));
        let codec::caps::ConfigRequest::Vendor(info) = &ldac.request else { panic!() };
        assert_eq!((raw.codec_type, &raw.info), (0xFF, info));
    }

    #[test]
    fn a_reconnect_streams_with_the_configuration_built_last() {
        let seps = emulator_sink();
        let rates = std::cell::Cell::new([48000, 44100].into_iter());
        let next = |r: &RemoteCaps| {
            let mut it = rates.take();
            let rate = it.next();
            rates.set(it);
            r.configuration(CodecKind::Sbc, rate?, 2, 16).ok()
        };
        let r = Rebuild::new(&next);
        let first = r.call(&seps).unwrap();
        let second = r.call(&seps).unwrap();
        assert_ne!(first, second);
        assert!(r.call(&seps).is_none());
        let up = bt_api::Reconnected { remote: seps.clone(), config: second, mtu: 600 };
        let done = r.done(up).unwrap();
        assert_eq!(done.config, emulator_caps().configuration(CodecKind::Sbc, 44100, 2, 16).unwrap());
        assert_eq!(done.mtu, 600);
        // A configuration not built here
        let r = Rebuild::new(&next);
        let up = bt_api::Reconnected { remote: seps, config: first, mtu: 600 };
        assert_eq!(r.done(up).unwrap_err(), ReconnectError::Failed);
    }

    fn emulator_caps() -> RemoteCaps {
        read(&emulator_sink())
    }
}
