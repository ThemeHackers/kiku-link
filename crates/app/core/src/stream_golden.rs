//! Golden test of the stream's codec policy in the core: the capture rate a
//! codec runs at, what a profile asks of a configuration, SBC's adaptive
//! bitpool, the retries after a refusal, what each codec of a device lists
//! for the codec settings, and Auto's codec for a further headphone.
//!
//! The output is compared with `tests/golden/stream_policy.txt`: a change
//! of the file is a change of behaviour, not a refactor. `UPDATE_GOLDEN=1`
//! rewrites it. Only with every codec built in.

use std::fmt::Write as _;

use bt_api::ConfigureError;
use codec::caps::{AacCapabilities, ConfigError, RemoteCaps, SbcCapabilities};
use codec::{CodecKind, Quality};

use super::*;

const GOLDEN: &str = "tests/golden/stream_policy.txt";

fn vendor(vendor_id: u32, codec_id: u16, value: &[u8]) -> Vec<u8> {
    let mut v = vendor_id.to_le_bytes().to_vec();
    v.extend_from_slice(&codec_id.to_le_bytes());
    v.extend_from_slice(value);
    v.truncate(30);
    v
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

fn aptxad(r2: bool, rates: Option<u8>) -> Vec<u8> {
    let mut v: Vec<u8> = if r2 {
        vec![0x39, 0x0A, 0x37, 0x6A, 0x00, 0xAF, 0x64, 0x4B, 0x00, 0x01, 0x03, 0x00, 0x00, 0x0F, 0x02, 0x03, 0x03, 0x03]
    } else {
        vec![0x19, 0x0A, 0x37, 0x6A, 0x00, 0xAF, 0x64, 0x4B, 0x00, 0x00, 0xAA]
    };
    if r2 {
        v.extend_from_slice(&[0x00, 0xAA]);
    }
    v.resize(34, 0);
    if let Some(r) = rates {
        v[0] = (r & 0xF8) | (v[0] & 0x07);
    }
    v
}

/// The emulator's sinks (tools/emu/emu_sink.py) and variants
fn fixtures() -> Vec<(&'static str, RemoteCaps)> {
    let aac =
        AacCapabilities { object_types: 0xC0, sampling_frequency: 0x018, channels: 0x0C, bit_rate: 320_000, vbr: true };
    let mut full = RemoteCaps::default();
    full.add_sbc_caps(1, sbc_caps(0x0F, 53));
    full.add_aac_caps(2, aac);
    full.add_vendor(3, &vendor(0x4F, 0x0001, &[0x32]));
    full.add_vendor(4, &vendor(0xD7, 0x0024, &[0x32, 0, 0, 0, 0]));
    full.add_vendor(5, &vendor(0x0A, 0x0002, &[0x32, 0x00]));
    full.add_vendor(6, &vendor(0x12D, 0x00AA, &[0x3C, 0x07]));
    full.add_vendor(7, &vendor(0x53A, 0x4C35, &[0x35, 0x06, 0x11, 0x40, 0x00]));
    full.add_vendor(8, &vendor(0x0A, 0x0001, &[0x03, 0x23]));
    full.add_vendor(9, &vendor(0xE0, 0x0001, &[0x92]));
    full.add_vendor(10, &vendor(0x5F1, 0x1005, &[2, 0, 0x03, 0, 0, 0, 0x1F, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
    full.add_vendor(11, &vendor(0xD7, 0x00AD, &aptxad(false, None)));
    full.add_vendor(12, &vendor(0x75, 0x0103, &[0x3E]));

    let mut variants = RemoteCaps::default();
    variants.add_sbc_caps(1, sbc_caps(0x0B, 35));
    variants.add_aac_caps(2, AacCapabilities { bit_rate: 0, vbr: false, ..aac });
    variants.add_vendor(3, &vendor(0xD7, 0x0024, &[0x12, 0, 0, 0, 0]));
    variants.add_vendor(4, &vendor(0x53A, 0x4C35, &[0x30, 0x16, 0x11, 0x40, 0x00]));
    variants.add_vendor(5, &vendor(0xD7, 0x00AD, &aptxad(true, Some(0xB0))));
    variants.add_vendor(6, &vendor(0x75, 0x0103, &[0x31]));
    variants.add_vendor(7, &vendor(0x12D, 0x00AA, &[0x30, 0x01]));
    variants.add_vendor(8, &vendor(0xE0, 0x0001, &[0x89]));

    let mut low = RemoteCaps::default();
    low.add_sbc_caps(1, SbcCapabilities { sampling_frequency: 0x02, ..sbc_caps(0x01, 35) });
    low.add_vendor(2, &vendor(0x53A, 0x4C35, &[0x10, 0x04, 0x11, 0x00, 0x00]));
    low.add_vendor(3, &vendor(0x0A, 0x0001, &[0x01, 0x02]));
    low.add_vendor(4, &vendor(0x4F, 0x0001, &[0x22]));

    let mut unknown = RemoteCaps::default();
    unknown.add_sbc(1);
    unknown.add_aac(2);

    vec![("emu_full", full), ("emu_variants", variants), ("low", low), ("caps_unknown", unknown)]
}

fn request(codec: &str, abr: bool, ll: bool, source_timed: bool) -> StreamRequest {
    let mut r = crate::profiles::Profile {
        device_address: "AA:BB:CC:DD:EE:FF".into(),
        codec: codec.into(),
        abr,
        ..Default::default()
    }
    .to_request(1023)
    .unwrap();
    r.options.set_bool("lhdcv5_low_latency", ll);
    r.options.set_bool("aptxad_source_timed", source_timed);
    r
}

fn render() -> String {
    let mut out = String::new();
    let qualities = [Quality::High, Quality::Standard, Quality::LowLatency];
    for (name, remote) in fixtures() {
        writeln!(out, "# fixture {name}").unwrap();
        writeln!(out, "  keys {:?} airpods lack {}", codec_keys(&remote), lists_codec_airpods_lack(&remote)).unwrap();
        writeln!(out, "  device caps {}", serde_json::to_string(&codec_device_caps(&remote)).unwrap()).unwrap();
        for kind in CodecKind::ALL {
            for q in qualities {
                let rates: Vec<String> = [32000, 44100, 48000, 88200, 96000, 192000]
                    .into_iter()
                    .map(|r| format!("{r}->{}", picked_rate(&remote, kind, r, q)))
                    .collect();
                writeln!(out, "  rate {kind} {q:?}: {}", rates.join(" ")).unwrap();
            }
            for codec in ["auto", kind.key(), "ldac"] {
                for abr in [false, true] {
                    for (ll, st) in [(false, false), (true, true)] {
                        let req = request(codec, abr, ll, st);
                        writeln!(
                            out,
                            "  asks {kind} profile {codec} abr {abr} ll {ll} source-timed {st}: {:?} sbc abr {}",
                            asks(&req, kind, &remote),
                            sbc_abr(&req, kind)
                        )
                        .unwrap();
                    }
                }
            }
        }
        for budget in [crate::multi_out::Budget::Modest, crate::multi_out::Budget::Low] {
            let auto: Vec<String> = [None]
                .into_iter()
                .chain(CodecKind::ALL.into_iter().map(Some))
                .map(|p| format!("{:?}->{:?}", p, crate::multi_out::auto_codec(&remote, p, budget)))
                .collect();
            writeln!(out, "  more headphones {budget:?}: {}", auto.join(" ")).unwrap();
        }
    }
    writeln!(out, "# refusals").unwrap();
    let failures = [
        ("build", ConfigFailure::Build(ConfigError::NotOffered(CodecKind::Sbc))),
        ("refused", ConfigFailure::Host(ConfigureError::Refused)),
        ("no answer", ConfigFailure::Host(ConfigureError::NoAnswer)),
        ("not connected", ConfigFailure::Host(ConfigureError::NotConnected)),
    ];
    for kind in CodecKind::ALL {
        for (what, failure) in &failures {
            let xq: Vec<String> = [(None, false), (None, true), (Some(kind), false), (Some(kind), true)]
                .into_iter()
                .map(|(r, f)| format!("{}", sbc_xq_fallback(kind, failure, r, f)))
                .collect();
            let timed: Vec<String> = [false, true]
                .into_iter()
                .map(|st| {
                    let asks = caps::Asks { aptxad_source_timed: st, ..Default::default() };
                    format!("{}", source_timed_retry(kind, failure, asks))
                })
                .collect();
            writeln!(out, "  {kind} {what}: sbc xq fallback {} source-timed retry {}", xq.join(" "), timed.join(" "))
                .unwrap();
        }
    }
    out
}

#[test]
fn stream_policy_matches_the_golden_file() {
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
            "stream policy differs from {GOLDEN} at line {}:\n  got:  {g}\n  want: {w}\n({} lines got, {} expected)",
            n + 1,
            got.lines().count(),
            want.lines().count()
        );
    }
}
