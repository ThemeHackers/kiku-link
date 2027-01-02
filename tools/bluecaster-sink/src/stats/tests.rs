use serde_json::Value;

use super::*;

fn stats(codec: Codec, information: &[u8]) -> StreamStats {
    StreamStats::without_decoder(1, Configuration::new(codec, information), 200, None)
}

/// A frame with a good header and of the right length, with nothing in it.
/// `rate`: 0 is 16 kHz, 3 is 48 kHz; `mode`: 0 mono, 1 dual, 2 stereo, 3 joint
fn frame(rate: u8, mode: u8, bitpool: u8) -> Vec<u8> {
    let mut frame = vec![0x9C, rate << 6 | 3 << 4 | mode << 2 | 1, bitpool];
    frame.resize(sbc_frame(&frame).unwrap().length, 0);
    frame
}

fn rtp(number: u16, time: u32, payload: &[u8]) -> Vec<u8> {
    [&[0x80, 0x60][..], &number.to_be_bytes(), &time.to_be_bytes(), &[0, 0, 0x12, 0x34], payload].concat()
}

const XQ: [u8; 4] = [0x14, 0x15, 2, 43];
const FAST: [u8; 8] = [0x0A, 0, 0, 0, 1, 0, 1, 2];
const OPUS: [u8; 7] = [0xE0, 0, 0, 0, 1, 0, 0x92];

#[test]
fn sbc_xq_packets_are_counted() {
    let mut s = stats(Codec::Sbc, &XQ);
    let payload = [&[4][..], &frame(3, 1, 43).repeat(4)].concat();
    for i in 0..5u16 {
        s.on_packet(f64::from(i) * 0.01, &rtp(i, u32::from(i) * 512, &payload));
    }
    assert_eq!((s.frames, s.samples, s.frame_errors, s.lost, s.ts_errors), (20, 2560, 0, 0, 0));
    assert!(s.issues.is_empty(), "{:?}", s.issues);
    assert_eq!(s.snapshot(1.0).codec, "SBC XQ");
}

#[test]
fn sbc_xq_in_joint_stereo_is_told() {
    let mut s = stats(Codec::Sbc, &XQ);
    s.on_packet(0.0, &rtp(0, 0, &[&[1][..], &frame(3, 3, 43)].concat()));
    assert!(s.issues.contains_key("SBC XQ: frame is not dual channel"));
}

#[test]
fn long_gaps_are_counted() {
    let mut s = stats(Codec::Sbc, &[0x21, 0x15, 2, 53]);
    let payload = [&[1][..], &frame(3, 3, 53)].concat();
    // 40 ms is not a long gap yet, 41 and 120 ms are, 4 s is a pause
    for (i, at) in (0..).zip([0.0, 0.01, 0.02, 0.06, 0.101, 0.221, 4.3]) {
        s.on_packet(at, &rtp(i, u32::from(i) * 128, &payload));
    }
    let snapshot = s.snapshot(5.0);
    assert_eq!((snapshot.long_gaps, snapshot.pauses), (2, 1));
}

#[test]
fn faststream_packets_are_counted() {
    let mut s = stats(Codec::FastStream, &FAST);
    let mut one = frame(2, 3, 29);
    assert_eq!(one.len(), 71);
    one.push(0);
    for i in 0..10 {
        s.on_packet(f64::from(i) * 0.008, &one.repeat(3));
    }
    assert_eq!((s.frames, s.samples, s.frame_errors), (30, 3840, 0));
    assert!(s.issues.is_empty() && !s.snapshot(1.0).rtp);
}

#[test]
fn faststream_frames_have_even_lengths() {
    let mut s = stats(Codec::FastStream, &FAST);
    s.on_packet(0.0, &[frame(2, 3, 29).repeat(2), vec![0]].concat());
    assert_eq!(s.frame_errors, 1);
}

#[test]
fn opus_packets_are_measured() {
    // Fullband CELT: 20 ms, 10 ms, twice 20 ms, three times 20 ms
    for (packet, samples) in [([0xFC, 0], 960), ([0xF4, 0], 480), ([0xFD, 0], 1920), ([0xFF, 3], 2880)] {
        assert_eq!(opus_samples(&packet), Some(samples));
    }
    // SILK 20 ms
    assert_eq!(opus_samples(&[0x08, 0]), Some(960));
    // 140 ms
    assert_eq!(opus_samples(&[0xFF, 7]), None);
    assert_eq!(opus_samples(&[]), None);
}

#[test]
fn opus_packets_are_counted() {
    let mut s = stats(Codec::Opus, &OPUS);
    for i in 0..5u16 {
        let payload = [&[1, 0xFC][..], &[0; 100]].concat();
        s.on_packet(f64::from(i) * 0.02, &rtp(i, u32::from(i) * 960, &payload));
    }
    assert_eq!((s.frames, s.samples, s.frame_errors, s.ts_errors), (5, 4800, 0, 0));
    assert!(s.issues.is_empty());
    // Two frames, by its header, and 10 ms
    s.on_packet(0.1, &rtp(5, 4800, &[&[2, 0xF4][..], &[0; 50]].concat()));
    assert_eq!(s.frame_errors, 1);
    assert!(s.issues.contains_key("Opus: packet duration differs from the configured frame duration"));
}

#[test]
fn halves_are_rounded_to_even() {
    assert_eq!([0.25, 0.75, 0.35, 2.25].map(|v| rounded(v, 1)), [0.2, 0.8, 0.3, 2.2]);
    assert_eq!(rounded(0.125, 2), 0.12);
}

/// The same value; a whole number may be written as either kind
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|other| same(v, other)))
        }
        _ => a == b,
    }
}

/// Streams with faults, and the statistics the receiver's first version, a
/// Python script, gave for them. With a folder, it had
/// decoded them, and the audio is there.
fn compare(text: &str, folder: Option<&std::path::Path>) {
    let streams: Vec<Value> = serde_json::from_str(text).unwrap();
    assert!(!streams.is_empty());
    let hex = |v: &Value| -> Vec<u8> {
        let digits = v.as_str().unwrap().as_bytes().as_chunks::<2>().0;
        digits.iter().map(|d| u8::from_str_radix(std::str::from_utf8(d).unwrap(), 16).unwrap()).collect()
    };
    for (i, stream) in streams.iter().enumerate() {
        let codec = Codec::named(stream["codec"].as_str().unwrap()).unwrap();
        let configuration = Configuration::new(codec, &hex(&stream["config"]));
        let buffer = stream["buffer_ms"].as_u64().unwrap() as u32;
        let wav = std::env::temp_dir().join(format!("bluecaster-sink-{}-{i}.wav", std::process::id()));
        let new = if folder.is_some() { StreamStats::new } else { StreamStats::without_decoder };
        let mut s = new(i as u32, configuration, buffer, folder.map(|_| wav.clone()));
        for (n, step) in stream["steps"].as_array().unwrap().iter().enumerate() {
            match step[0].as_str().unwrap() {
                "start" => s.on_start(step[1].as_u64().unwrap() as u16),
                "packet" => {
                    let mut data = hex(&step[3]);
                    data.resize(step[2].as_u64().unwrap() as usize, 0);
                    s.on_packet(step[1].as_f64().unwrap(), &data);
                }
                _ => {
                    let ours = serde_json::to_value(s.snapshot(step[1].as_f64().unwrap())).unwrap();
                    assert!(same(&ours, &step[2]), "stream {i}, step {n}:\n{ours}\n{}", step[2]);
                }
            }
        }
        s.close().unwrap();
        if let Some(folder) = folder {
            let theirs = std::fs::read(folder.join(stream["wav"].as_str().unwrap())).ok();
            assert!(std::fs::read(&wav).ok() == theirs, "stream {i}: other audio");
            let _ = std::fs::remove_file(&wav);
        }
    }
}

#[test]
fn statistics_are_those_of_the_first_version() {
    compare(include_str!("../../tests/first_version.json"), None);
}

/// The same with files made for one check: `SINK_COMPARE` names them, and
/// `SINK_COMPARE_DECODED` those with decoded audio beside them
#[test]
#[ignore = "needs files made with the first version"]
fn statistics_are_those_of_the_first_version_in_files() {
    let named = |variable| std::env::var(variable).unwrap_or_default();
    let (plain, decoded) = (named("SINK_COMPARE"), named("SINK_COMPARE_DECODED"));
    assert!(!(plain.is_empty() && decoded.is_empty()), "no files named");
    for path in plain.split_whitespace() {
        compare(&std::fs::read_to_string(path).unwrap(), None);
    }
    for path in decoded.split_whitespace() {
        compare(&std::fs::read_to_string(path).unwrap(), std::path::Path::new(path).parent());
    }
}
