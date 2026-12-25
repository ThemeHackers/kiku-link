//! Golden tests of the A2DP codec negotiation: the local and sink endpoint
//! definitions, and for a set of sink capabilities (the emulator's sinks and
//! variants of them) what is taken, listed, picked, chosen and configured.
//!
//! The output is compared with `golden/negotiation.txt`. These tests pin the
//! negotiation while it moves into the codec families: a change of the file
//! is a change of behaviour, not a refactor. `UPDATE_GOLDEN=1` rewrites it.
//!
//! Only with every codec built in (the default features): the endpoints and
//! the choice depend on which are.

#![cfg(all(
    feature = "ldac",
    feature = "aptx",
    feature = "aptx-adaptive",
    feature = "aac",
    feature = "lhdcv5",
    feature = "opus",
    feature = "ssc"
))]

use std::fmt::Write as _;

use codec::caps::{self, AacCapabilities, Asks, ConfigRequest, LocalEndpoint, RemoteCaps, SbcCapabilities, choose_in};
use codec::sbc::{Allocation, ChannelMode, SbcParams};
use codec::{AutoOrder, CodecKind, Quality};

const GOLDEN: &str = "tests/golden/negotiation.txt";

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" ")
}

fn from_hex(s: &str) -> Vec<u8> {
    s.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
}

/// A vendor codec information element: vendor ID and codec ID little-endian,
/// then `value`
fn vendor(vendor_id: u32, codec_id: u16, value: &[u8]) -> Vec<u8> {
    let mut v = vendor_id.to_le_bytes().to_vec();
    v.extend_from_slice(&codec_id.to_le_bytes());
    v.extend_from_slice(value);
    v
}

/// BTstack copies at most 30 bytes of a codec information element
fn as_reported(mut info: Vec<u8>) -> Vec<u8> {
    info.truncate(30);
    info
}

/// The emulator's aptX Adaptive sinks (tools/emu/emu_sink.py APTXAD_R1 /
/// APTXAD_R2), after the vendor header
fn aptxad_r1() -> Vec<u8> {
    let mut v = from_hex("19 0A 37 6A 00 AF 64 4B 00 00 AA");
    v.resize(34, 0);
    v
}

fn aptxad_r2(rates: Option<u8>) -> Vec<u8> {
    let mut v = from_hex("39 0A 37 6A 00 AF 64 4B 00 01 03 00 00 0F 02 03 03 03 00 AA");
    v.resize(34, 0);
    if let Some(r) = rates {
        v[0] = (r & 0xF8) | (v[0] & 0x07);
    }
    v
}

/// One SEP of a sink
enum Sep {
    Sbc(SbcCapabilities),
    SbcUnknown,
    Aac(AacCapabilities),
    AacUnknown,
    Vendor(Vec<u8>),
}

struct Fixture {
    name: &'static str,
    seps: Vec<Sep>,
    audio_sinks: u8,
    in_use: u8,
}

fn sbc_caps(channel_mode: u8, max_bitpool: u8) -> SbcCapabilities {
    SbcCapabilities {
        sampling_frequency: 0x03,
        channel_mode,
        block_length: 0x0F,
        subbands: 0x03,
        allocation_method: 0x03,
        min_bitpool: 2,
        max_bitpool,
    }
}

fn emu_aac() -> AacCapabilities {
    AacCapabilities { object_types: 0xC0, sampling_frequency: 0x018, channels: 0x0C, bit_rate: 320_000, vbr: true }
}

/// The emulator's typical high-end headset (emu_sink.py
/// sink_codec_capabilities with its defaults)
fn emu_full() -> Vec<Sep> {
    vec![
        Sep::Sbc(sbc_caps(0x0F, 53)),
        Sep::Aac(emu_aac()),
        Sep::Vendor(vendor(0x0000_004F, 0x0001, &[0x32])),
        Sep::Vendor(vendor(0x0000_00D7, 0x0024, &[0x32, 0, 0, 0, 0])),
        Sep::Vendor(vendor(0x0000_000A, 0x0002, &[0x32, 0x00])),
        Sep::Vendor(vendor(0x0000_012D, 0x00AA, &[0x3C, 0x07])),
        Sep::Vendor(vendor(0x0000_053A, 0x4C35, &[0x35, 0x06, 0x11, 0x40, 0x00])),
        Sep::Vendor(vendor(0x0000_000A, 0x0001, &[0x03, 0x23])),
        Sep::Vendor(vendor(0x0000_00E0, 0x0001, &[0x92])),
        Sep::Vendor(vendor(0x0000_05F1, 0x1005, &[2, 0, 0x03, 0, 0, 0, 0x1F, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])),
        Sep::Vendor(as_reported(vendor(0x0000_00D7, 0x00AD, &aptxad_r1()))),
        Sep::Vendor(vendor(0x0000_0075, 0x0103, &[0x3E])),
    ]
}

fn fixtures() -> Vec<Fixture> {
    let f = |name, seps| Fixture { name, seps, audio_sinks: 0, in_use: 0 };
    vec![
        f("emu_full", emu_full()),
        // emu_sink.py with sbc_dual=False, sbc_max_bitpool=35, aptxad_r2,
        // aptxad_rates 96 + 48 kHz, lhdcv5_limited, aptxll_ext, ssc_flags
        // 0x31 (44.1, 48 kHz, no UHQ)
        f(
            "emu_variants",
            vec![
                Sep::Sbc(sbc_caps(0x0B, 35)),
                Sep::Aac(emu_aac()),
                Sep::Vendor(vendor(0x0000_00D7, 0x0024, &[0x32, 0, 0, 0, 0])),
                Sep::Vendor(vendor(
                    0x0000_000A,
                    0x0002,
                    &[0x32, 0x02, 0x00, 0xB4, 0x00, 0x68, 0x01, 0x32, 0x01, 0xB4, 0x00],
                )),
                Sep::Vendor(vendor(0x0000_053A, 0x4C35, &[0x30, 0x16, 0x11, 0x40, 0x00])),
                Sep::Vendor(as_reported(vendor(0x0000_00D7, 0x00AD, &aptxad_r2(Some(0xB0))))),
                Sep::Vendor(vendor(0x0000_0075, 0x0103, &[0x31])),
            ],
        ),
        // An R2 aptX Adaptive sink without 96 kHz, aptX LL under Qualcomm's
        // vendor ID, a 48 kHz-only LHDC V5 without low latency or 24-bit
        f(
            "r2_48k",
            vec![
                Sep::Sbc(sbc_caps(0x0F, 53)),
                Sep::Vendor(vendor(0x0000_00D7, 0x0002, &[0x12, 0x00])),
                Sep::Vendor(vendor(0x0000_053A, 0x4C35, &[0x10, 0x04, 0x11, 0x00, 0x00])),
                Sep::Vendor(as_reported(vendor(0x0000_00D7, 0x00AD, &aptxad_r2(None)))),
                Sep::Vendor(vendor(0x0000_0075, 0x0103, &[0x2E])),
            ],
        ),
        // SBC only, 48 kHz joint stereo, bitpool 2..35
        f(
            "sbc_only",
            vec![Sep::Sbc(SbcCapabilities {
                sampling_frequency: 0x01,
                channel_mode: 0x01,
                block_length: 0x01,
                subbands: 0x01,
                allocation_method: 0x01,
                min_bitpool: 2,
                max_bitpool: 35,
            })],
        ),
        // SBC and AAC whose capabilities did not arrive, LDAC at 44.1 / 48
        // kHz stereo only
        f(
            "caps_unknown",
            vec![Sep::SbcUnknown, Sep::AacUnknown, Sep::Vendor(vendor(0x0000_012D, 0x00AA, &[0x30, 0x01]))],
        ),
        // MPEG-4 AAC-LC only, 48 kHz mono, no bit rate; mono-only aptX and
        // aptX HD (ignored); SBC with bitpool 30..60 and SNR only
        f(
            "aac_mpeg4_mono",
            vec![
                Sep::Sbc(SbcCapabilities {
                    sampling_frequency: 0x02,
                    channel_mode: 0x0C,
                    block_length: 0x05,
                    subbands: 0x02,
                    allocation_method: 0x02,
                    min_bitpool: 30,
                    max_bitpool: 60,
                }),
                Sep::Aac(AacCapabilities {
                    object_types: 0x20,
                    sampling_frequency: 0x008,
                    channels: 0x08,
                    bit_rate: 0,
                    vbr: false,
                }),
                Sep::Vendor(vendor(0x0000_004F, 0x0001, &[0x31])),
                Sep::Vendor(vendor(0x0000_00D7, 0x0024, &[0x21, 0, 0, 0, 0])),
            ],
        ),
        // Opus mono at 10 ms; Opus 05's duplex SEP first, then one with a
        // bit rate limit and mono; aptX at 44.1 kHz only
        f(
            "opus_variants",
            vec![
                Sep::Sbc(sbc_caps(0x0F, 53)),
                Sep::Vendor(vendor(0x0000_00E0, 0x0001, &[0x89])),
                Sep::Vendor(vendor(
                    0x0000_05F1,
                    0x1005,
                    &[2, 1, 0x03, 0, 0, 0, 0x0C, 0x40, 0x01, 1, 0, 0, 0, 0, 0, 0x08, 0, 0],
                )),
                Sep::Vendor(vendor(
                    0x0000_05F1,
                    0x1005,
                    &[1, 0, 0x00, 0, 0, 0, 0x08, 0x80, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                )),
                Sep::Vendor(vendor(0x0000_004F, 0x0001, &[0x22])),
            ],
        ),
        // Codecs that are recognised and not taken, unknown vendor codecs,
        // a too-short element: aptX Adaptive at 44.1 kHz only, LHDC V5 with
        // another version, FastStream voice only, Opus without 48 kHz, SSC
        // without a mode, a short Opus 05
        f(
            "ignored",
            vec![
                Sep::Sbc(sbc_caps(0x0F, 53)),
                Sep::Vendor(as_reported(vendor(0x0000_00D7, 0x00AD, &{
                    let mut v = aptxad_r1();
                    v[0] = 0x21;
                    v
                }))),
                Sep::Vendor(vendor(0x0000_053A, 0x4C35, &[0x35, 0x06, 0x12, 0x40, 0x00])),
                Sep::Vendor(vendor(0x0000_000A, 0x0001, &[0x02, 0x20])),
                Sep::Vendor(vendor(0x0000_00E0, 0x0001, &[0x12])),
                Sep::Vendor(vendor(0x0000_0075, 0x0103, &[0x08])),
                Sep::Vendor(vendor(0x0000_05F1, 0x1005, &[2, 0, 3])),
                Sep::Vendor(vendor(0x0000_FFFE, 0x0001, &[0])),
                Sep::Vendor(vec![0x4F, 0x00, 0x00]),
            ],
        ),
        // Multipoint: one of three audio sinks in use; aptX Adaptive (R1)
        // and AAC listed, no classic aptX
        Fixture {
            name: "in_use",
            seps: vec![
                Sep::Sbc(sbc_caps(0x0F, 53)),
                Sep::Aac(emu_aac()),
                Sep::Vendor(as_reported(vendor(0x0000_00D7, 0x00AD, &aptxad_r1()))),
            ],
            audio_sinks: 3,
            in_use: 1,
        },
        f("aptx_adaptive_only", vec![Sep::Vendor(as_reported(vendor(0x0000_00D7, 0x00AD, &aptxad_r1())))]),
    ]
}

fn build(fixture: &Fixture, out: &mut String) -> RemoteCaps {
    let mut caps = RemoteCaps::default();
    for (i, sep) in fixture.seps.iter().enumerate() {
        let seid = i as u8 + 1;
        match sep {
            Sep::Sbc(c) => {
                caps.add_sbc_caps(seid, *c);
                writeln!(out, "  SEID {seid} SBC {c:?} xq {:?}", caps::sbc_xq_refusal(c)).unwrap();
            }
            Sep::SbcUnknown => {
                caps.add_sbc(seid);
                writeln!(out, "  SEID {seid} SBC, capabilities unknown").unwrap();
            }
            Sep::Aac(c) => {
                caps.add_aac_caps(seid, *c);
                writeln!(out, "  SEID {seid} AAC {c:?} usable {}", caps::aac_usable(c)).unwrap();
            }
            Sep::AacUnknown => {
                caps.add_aac(seid);
                writeln!(out, "  SEID {seid} AAC, capabilities unknown").unwrap();
            }
            Sep::Vendor(info) => {
                let taken = caps.add_vendor(seid, info);
                writeln!(out, "  SEID {seid} vendor [{}] -> {taken:?}", hex(info)).unwrap();
            }
        }
    }
    caps.audio_sinks = fixture.audio_sinks.max(fixture.seps.len() as u8);
    caps.audio_sinks_in_use = fixture.in_use;
    caps
}

fn endpoint_lines(name: &str, eps: &[LocalEndpoint], out: &mut String) {
    writeln!(out, "# {name}").unwrap();
    for e in eps {
        writeln!(out, "{:?} type 0x{:02X} caps [{}] config [{}]", e.kind, e.codec_type, hex(&e.caps), hex(&e.config))
            .unwrap();
    }
}

fn request_text(r: &ConfigRequest) -> String {
    match r {
        ConfigRequest::Vendor(info) => format!("Vendor [{}]", hex(info)),
        other => format!("{other:?}"),
    }
}

const RATES: [u32; 5] = [44100, 48000, 88200, 96000, 192000];

fn listed(caps: &RemoteCaps, out: &mut String) {
    for kind in CodecKind::ALL {
        writeln!(
            out,
            "  {kind}: has {} sep {:?} rates {:?} depths {:?} max {} match 44100->{} 48000->{} 96000->{}",
            caps.has(kind),
            caps.sep(kind).map(|s| s.seid),
            caps.listed_sample_rates(kind),
            caps.listed_bit_depths(kind),
            caps.listed_max_bitrate(kind),
            caps.match_sample_rate(kind, 44100),
            caps.match_sample_rate(kind, 48000),
            caps.match_sample_rate(kind, 96000),
        )
        .unwrap();
    }
}

fn picks(caps: &RemoteCaps, out: &mut String) {
    let line = |out: &mut String, what: &str, f: &dyn Fn(u32) -> u32| {
        let rates: Vec<String> = RATES.iter().map(|&r| format!("{r}->{}", f(r))).collect();
        writeln!(out, "  pick {what}: {}", rates.join(" ")).unwrap();
    };
    for kind in [CodecKind::Aptx, CodecKind::AptxHd, CodecKind::AptxLl] {
        line(out, kind.name(), &|r| caps.pick_aptx_sample_rate(kind, r));
    }
    line(out, "LDAC", &|r| caps.pick_ldac_sample_rate(r));
    line(out, "FastStream", &|r| caps.pick_faststream_sample_rate(r));
    line(out, "LHDC V5", &|r| caps.pick_lhdcv5_sample_rate(r));
    line(out, "AAC", &|r| caps.pick_aac_sample_rate(r));
    line(out, "SSC", &|r| caps.pick_ssc_sample_rate(r));
    line(out, "aptX Adaptive High", &|r| caps.pick_aptxad_sample_rate(r, Quality::High));
    line(out, "aptX Adaptive LowLatency", &|r| caps.pick_aptxad_sample_rate(r, Quality::LowLatency));
}

fn peer_inputs(caps: &RemoteCaps, out: &mut String) {
    writeln!(
        out,
        "  sbc bitpool {}..{} range(53) {:?} range(43) {:?} unlisted {}",
        caps.sbc_min_bitpool(),
        caps.sbc_max_bitpool(),
        caps.sbc_bitpool_range(53),
        caps.sbc_bitpool_range(43),
        caps.sbc_unlisted()
    )
    .unwrap();
    let wanted = [
        SbcParams::default(),
        SbcParams { channel_mode: Some(ChannelMode::DualChannel), ..Default::default() },
        SbcParams {
            blocks: 8,
            subbands: 4,
            allocation: Some(Allocation::Snr),
            channel_mode: Some(ChannelMode::Stereo),
            min_bitpool: 20,
            max_bitpool: 0,
        },
        SbcParams { blocks: 5, subbands: 6, channel_mode: Some(ChannelMode::Mono), ..Default::default() },
    ];
    for kind in [CodecKind::Sbc, CodecKind::SbcXq] {
        for w in wanted {
            writeln!(out, "  sbc_params {kind} {w:?} -> {:?}", caps.sbc_params(kind, w)).unwrap();
        }
    }
    writeln!(out, "  aac max {} vbr {}", caps.aac_max_bitrate(), caps.aac_vbr()).unwrap();
    writeln!(
        out,
        "  lhdc v5 rates 0x{:02X} 24-bit {} limits 0x{:02X} lists ll {} ll(asked) {}",
        caps.lhdcv5_rates(),
        caps.lhdcv5_24bit(),
        caps.lhdcv5_bitrate_limits(),
        caps.lhdcv5_lists_low_latency(),
        caps.lhdcv5_low_latency(Asks { lhdcv5_low_latency: true, ..Default::default() })
    )
    .unwrap();
    for kind in CodecKind::ALL {
        let p = (caps.opus_params(kind, 1), caps.opus_params(kind, 2));
        if p != ((0, 0, 0), (0, 0, 0)) {
            writeln!(out, "  opus_params {kind} mono {:?} stereo {:?}", p.0, p.1).unwrap();
        }
    }
    writeln!(
        out,
        "  aptx adaptive r2 {} 96k {} no_96k High {:?} LowLatency {:?}",
        caps.aptxad_r2(),
        caps.aptxad_96k(),
        caps.aptxad_no_96k(Quality::High),
        caps.aptxad_no_96k(Quality::LowLatency)
    )
    .unwrap();
    let modes: Vec<String> = [(44100, 16), (48000, 16), (48000, 24), (96000, 24), (96000, 16)]
        .into_iter()
        .map(|(r, b)| format!("{r}/{b}->{:?}", caps.ssc_mode(r, b)))
        .collect();
    let bits: Vec<String> = [44100, 48000, 96000]
        .into_iter()
        .map(|r| format!("{r}->{}/{}", caps.ssc_bits(r, false), caps.ssc_bits(r, true)))
        .collect();
    writeln!(out, "  ssc unlimited {} modes {} bits {}", caps.ssc_unlimited(), modes.join(" "), bits.join(" "))
        .unwrap();
}

fn choices(caps: &RemoteCaps, out: &mut String) {
    let custom = AutoOrder::from_keys(&["sbcxq", "aac", "aptx"]);
    for (name, order) in [("default", AutoOrder::default()), ("custom", custom)] {
        writeln!(out, "  choose {name} Auto: {:?}", choose_in(caps, None, true, &order)).unwrap();
        for kind in CodecKind::ALL {
            writeln!(
                out,
                "  choose {name} {kind}: fallback {:?} none {:?}",
                choose_in(caps, Some(kind), true, &order),
                choose_in(caps, Some(kind), false, &order)
            )
            .unwrap();
        }
    }
    let without = caps.clone().without_developer_codecs();
    let left: Vec<&str> = CodecKind::ALL.into_iter().filter(|&k| without.has(k)).map(CodecKind::key).collect();
    writeln!(out, "  without developer codecs: {left:?} ignored {:?}", without.ignored).unwrap();
}

fn configurations(caps: &RemoteCaps, kinds: &[CodecKind], rates: &[u32], out: &mut String) {
    let all = Asks { vbr: true, lhdcv5_low_latency: true, aptxad_source_timed: true };
    for &kind in kinds {
        for &rate in rates {
            // The results of the channel / bit depth / asks combinations,
            // those with the same result on one line
            let mut groups: Vec<(String, Vec<String>)> = Vec::new();
            for channels in [1, 2] {
                for bits in [16, 24] {
                    for (asked, asks) in [("-", Asks::default()), ("all", all)] {
                        let c = caps.configuration_with(kind, rate, channels, bits, asks, SbcParams::default());
                        let text = match c {
                            Ok(c) => format!(
                                "SEID {} {} source-timed {}",
                                c.remote_seid,
                                request_text(&c.request),
                                c.aptxad_source_timed()
                            ),
                            Err(e) => format!("Err({e:?})"),
                        };
                        let combo = format!("{channels}ch/{bits}b/{asked}");
                        match groups.iter_mut().find(|(t, _)| *t == text) {
                            Some((_, combos)) => combos.push(combo),
                            None => groups.push((text, vec![combo])),
                        }
                    }
                }
            }
            for (text, combos) in &groups {
                let which = if groups.len() == 1 { "all".to_string() } else { combos.join(" ") };
                writeln!(out, "  config {kind} {rate} [{which}]: {text}").unwrap();
            }
        }
    }
}

fn sbc_configurations(caps: &RemoteCaps, out: &mut String) {
    let wanted = [
        SbcParams { blocks: 8, subbands: 4, allocation: Some(Allocation::Snr), ..Default::default() },
        SbcParams { channel_mode: Some(ChannelMode::Stereo), min_bitpool: 40, ..Default::default() },
        SbcParams { min_bitpool: 60, max_bitpool: 80, ..Default::default() },
    ];
    for kind in [CodecKind::Sbc, CodecKind::SbcXq] {
        for w in wanted {
            let c = caps.configuration_with(kind, 44100, 2, 16, Asks::default(), w);
            writeln!(out, "  sbc config {kind} {w:?}: {:?}", c.map(|c| request_text(&c.request))).unwrap();
        }
    }
}

fn render() -> String {
    let mut out = String::new();
    endpoint_lines("local endpoints", &caps::local_endpoints(), &mut out);
    endpoint_lines("sink endpoints", &caps::sink_endpoints(), &mut out);
    writeln!(out, "# sink codecs").unwrap();
    writeln!(out, "default {:?}", caps::sink_default_codecs()).unwrap();
    for keys in [&["opus", "aac", "aac"][..], &[" ldac "][..], &[""][..], &["ssc", "aptxll"][..]] {
        writeln!(out, "from keys {keys:?}: {:?}", caps::sink_codecs_from_keys(keys)).unwrap();
    }
    writeln!(out, "# identities").unwrap();
    for kind in CodecKind::ALL {
        writeln!(
            out,
            "{kind:?} key {} name {} rank {} max rate {} developer {} opus {} endpoint {:?} from_key {:?}",
            kind.key(),
            kind.name(),
            kind.quality_rank(),
            kind.max_sample_rate(),
            kind.developer_only(),
            kind.is_opus(),
            caps::endpoint_kind(kind),
            CodecKind::from_key(&kind.key().to_uppercase())
        )
        .unwrap();
        let q: Vec<String> =
            [Quality::High, Quality::Standard, Quality::Mobile, Quality::MediumHigh, Quality::LowLatency]
                .into_iter()
                .map(|q| format!("{}->{}", q.key(), q.for_codec(kind).key()))
                .collect();
        writeln!(out, "  qualities {}", q.join(" ")).unwrap();
    }
    writeln!(out, "auto priority {:?}", CodecKind::AUTO_PRIORITY).unwrap();
    for fixture in fixtures() {
        writeln!(out, "# fixture {}", fixture.name).unwrap();
        let caps = build(&fixture, &mut out);
        writeln!(out, "  vendor ids {:X?} ignored {:?}", caps.vendor_codec_ids, caps.ignored).unwrap();
        listed(&caps, &mut out);
        picks(&caps, &mut out);
        peer_inputs(&caps, &mut out);
        choices(&caps, &mut out);
        configurations(&caps, &CodecKind::ALL, &RATES, &mut out);
        sbc_configurations(&caps, &mut out);
        for kind in CodecKind::ALL {
            let unlisted = caps.unlisted(kind);
            writeln!(
                out,
                "  unlisted {kind}: rates {:?} depths {:?} max {} sbc unlisted {}",
                unlisted.listed_sample_rates(kind),
                unlisted.listed_bit_depths(kind),
                unlisted.listed_max_bitrate(kind),
                unlisted.sbc_unlisted()
            )
            .unwrap();
            configurations(&unlisted, &[kind], &[44100, 48000, 96000], &mut out);
            match caps.forcing(kind) {
                None => writeln!(out, "  forcing {kind}: None").unwrap(),
                Some(forced) => {
                    writeln!(
                        out,
                        "  forcing {kind}: sep {:?} rates {:?}",
                        forced.sep(kind).map(|s| s.seid),
                        forced.listed_sample_rates(kind)
                    )
                    .unwrap();
                    configurations(&forced, &[kind], &[44100, 48000], &mut out);
                }
            }
        }
    }
    out
}

#[test]
fn negotiation_matches_the_golden_file() {
    let got = render();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(GOLDEN);
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &got).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let want = want.replace("\r\n", "\n");
    if got != want {
        let (n, (g, w)) = got
            .lines()
            .zip(want.lines())
            .enumerate()
            .find(|(_, (g, w))| g != w)
            .unwrap_or((got.lines().count().min(want.lines().count()), ("<end>", "<end>")));
        panic!(
            "negotiation differs from {GOLDEN} at line {}:\n  got:  {g}\n  want: {w}\n({} lines got, {} expected)",
            n + 1,
            got.lines().count(),
            want.lines().count()
        );
    }
}
