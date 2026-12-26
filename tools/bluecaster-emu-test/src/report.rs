//! The reports of `bluecaster_decode`.

use std::path::PathBuf;

use crate::regex;

/// The first stream of a report
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    pub config: Option<String>,
    pub packets: Option<u64>,
    pub frames: Option<u64>,
    pub audio_s: Option<f64>,
    pub wav: Option<PathBuf>,
    pub streams: usize,
    /// The media packets of each stream
    pub each_packets: Vec<u64>,
    pub result_ok: bool,
    pub problems: Vec<String>,
}

pub fn parse(text: &str) -> Report {
    let find = |pattern: &str| Some(regex(pattern).captures(text)?[1].to_string());
    Report {
        config: find(r"(?m)Configuration : (.*)$"),
        packets: find(r"Media packets : (\d+)").and_then(|n| n.parse().ok()),
        frames: find(r"Frames\s+: (\d+)").and_then(|n| n.parse().ok()),
        audio_s: find(r"Audio\s+: ([\d.]+) s").and_then(|n| n.parse().ok()),
        wav: find(r"(?m)WAV\s+: (.*)$").map(PathBuf::from),
        streams: regex(r"(?m)^=== Stream ").find_iter(text).count(),
        each_packets: regex(r"Media packets : (\d+)").captures_iter(text).filter_map(|c| c[1].parse().ok()).collect(),
        result_ok: regex(r"(?m)^RESULT: OK").is_match(text),
        problems: regex(r"(?m)^    - (.*)$").captures_iter(text).map(|c| c[1].to_string()).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = "\
=== Stream 1 ===
  Configuration : SBC 48000 Hz, joint stereo, 16 blocks, 8 subbands, loudness, bitpool 2-53
  Media packets : 469
  Frames        : 1876
  Audio         : 5.003 s
  WAV           : out/sent.wav
  Problems:
    - one packet missing
    - sequence gap
=== Stream 2 ===
  Media packets : 7
RESULT: PROBLEMS FOUND
";

    #[test]
    fn the_first_stream_is_read() {
        let r = parse(REPORT);
        assert_eq!(
            r.config.as_deref(),
            Some("SBC 48000 Hz, joint stereo, 16 blocks, 8 subbands, loudness, bitpool 2-53")
        );
        assert_eq!((r.packets, r.frames, r.audio_s), (Some(469), Some(1876), Some(5.003)));
        assert_eq!(r.wav, Some(PathBuf::from("out/sent.wav")));
        assert_eq!((r.streams, r.result_ok), (2, false));
        assert_eq!(r.each_packets, [469, 7]);
        assert_eq!(r.problems, ["one packet missing", "sequence gap"]);
        assert!(parse("RESULT: OK\n").result_ok);
    }
}
