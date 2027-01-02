//! The codec tester's display rules: the colour rollup across a device's
//! scans, used by the tester screen and, through [`codec_highlight`], by any
//! codec selector that wants to mark which codecs a device is known to work
//! with (while keeping every codec selectable). Pure over `ipc` types; see
//! `app/src/crates/core/src/codec-tester-design.md`.
//!
//! A verdict ladder cell rolls up to one colour across every scan a device
//! has (every adapter, every device state), for one codec or matrix cell:
//! ORANGE negotiated but the link proved unstable (dropped mid-stream) in any
//! scan, GREEN worked in every scan that actually tried it, YELLOW a real
//! attempt worked in some scans but failed in others, RED was attempted but
//! never worked, DECLARED only advertised (never tried), GREY was never seen.
//! A scan that only advertised a codec is not failure evidence, so it never
//! pulls a working codec down to yellow. Orange takes precedence over
//! green/yellow: any unstable scan surfaces as orange.

use ipc::{CodecScan, CodecVerdict, DeviceScans};

/// The colour a codec rolls up to across a device's scans.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RollupColor {
    /// Not seen at all (no scan recorded it).
    Grey,
    /// Advertised by the device (an L1 declared scan) but never attempted — a
    /// state of its own so a declared scan is visibly distinct from untested.
    Declared,
    /// Attempted at least once but never negotiated anywhere.
    Red,
    /// A real attempt worked in some scans/adapters but failed in others
    /// (scans that only advertised it do not count against it).
    Yellow,
    /// Negotiated or heard in every scan that actually tried it.
    Green,
    /// Negotiated but the link proved unstable (dropped mid-stream) in at least
    /// one scan — takes precedence over green/yellow so instability surfaces.
    Orange,
}

/// One verdict's contribution to a rollup: whether it was *attempted* (reached
/// L2 — tried on hardware, whatever the outcome), whether it *works* (negotiated
/// or heard) and whether it proved *unstable*. A bare *declared* (advertised but
/// not tried here) is tracked apart: it is not failure evidence, so it never
/// blocks green — it only tells "advertised" from "never seen" when nothing was
/// attempted anywhere.
#[derive(Debug, Clone, Copy, Default)]
struct Tally {
    /// Scans where it was attempted (reached L2, whatever the outcome).
    attempted: u32,
    /// Of those, scans where it works (negotiated or heard).
    works: u32,
    /// Scans where it negotiated but the link proved unstable (dropped).
    unstable: u32,
    /// Scans where it was only declared (advertised, never tried here). Kept
    /// apart from `attempted` so an advertised-but-untested scan does not drag a
    /// preset that works down to yellow — being advertised is not a failure.
    declared: u32,
}

impl Tally {
    fn add(&mut self, v: CodecVerdict) {
        match v {
            CodecVerdict::Untested => {}
            CodecVerdict::Declared => self.declared += 1,
            CodecVerdict::Failed => {
                self.attempted += 1;
            }
            CodecVerdict::Unstable => {
                // It did reach L2 (it negotiated), but the link dropped: count
                // it as attempted, NOT as working, so it never reads green.
                self.attempted += 1;
                self.unstable += 1;
            }
            CodecVerdict::Negotiated | CodecVerdict::Heard => {
                self.attempted += 1;
                self.works += 1;
            }
        }
    }

    /// The colour this tally rolls up to. Green once it worked in every scan
    /// that actually tried it (scans that only advertised it do not count
    /// against it); yellow only when a real attempt failed somewhere too.
    fn color(self) -> RollupColor {
        if self.unstable > 0 {
            // Any unstable scan surfaces as orange, ahead of green/yellow.
            RollupColor::Orange
        } else if self.attempted == 0 {
            // Never tried anywhere: declared (advertised) reads distinctly from
            // grey "not seen at all".
            if self.declared > 0 { RollupColor::Declared } else { RollupColor::Grey }
        } else if self.works == self.attempted {
            // Worked every time it was tried (works > 0, since attempted > 0).
            RollupColor::Green
        } else if self.works > 0 {
            // Tried several times: worked in some, failed in others.
            RollupColor::Yellow
        } else {
            // Tried but never worked.
            RollupColor::Red
        }
    }
}

/// The colour of one LC3 matrix cell (preset × mic × game) across a device's
/// scans.
pub fn lc3_rollup(device: &DeviceScans, preset: &str, mic: bool, game: bool, mic_preset: Option<&str>) -> RollupColor {
    let mut t = Tally::default();
    for scan in &device.scans {
        if let Some(c) = scan
            .lc3
            .iter()
            .find(|c| c.preset == preset && c.mic == mic && c.game == game && c.mic_preset.as_deref() == mic_preset)
        {
            t.add(c.verdict);
        }
    }
    t.color()
}

/// The codec that ran in place of a forced one for an LC3 cell: the most
/// recent scan's `played` for this (preset × mic × game × mic_preset), set only
/// when the cell failed with a different codec streaming. `None` otherwise.
pub fn lc3_played(
    device: &DeviceScans,
    preset: &str,
    mic: bool,
    game: bool,
    mic_preset: Option<&str>,
) -> Option<String> {
    device
        .scans
        .iter()
        .max_by_key(|s| s.timestamp_ms)
        .and_then(|scan| {
            scan.lc3
                .iter()
                .find(|c| c.preset == preset && c.mic == mic && c.game == game && c.mic_preset.as_deref() == mic_preset)
        })
        .and_then(|c| c.played.clone())
}

/// The colour of the microphone (source) direction of a game-duplex cell
/// across a device's scans: rolls up the cells' `mic_verdict` (the sink keeps
/// its own `verdict`, read by [`lc3_rollup`]), over the duplex cells
/// (`mic` true) of this preset. A cell whose mic was never evaluated
/// (`mic_verdict` `None`) does not contribute, so an un-tested mic reads grey
/// rather than dragging the colour down.
pub fn lc3_mic_rollup(device: &DeviceScans, preset: &str, game: bool, mic_preset: Option<&str>) -> RollupColor {
    let mut t = Tally::default();
    for scan in &device.scans {
        if let Some(c) = scan
            .lc3
            .iter()
            .find(|c| c.preset == preset && c.mic && c.game == game && c.mic_preset.as_deref() == mic_preset)
            && let Some(v) = c.mic_verdict
        {
            t.add(v);
        }
    }
    t.color()
}

/// The colour of one classic codec across a device's scans.
pub fn classic_rollup(device: &DeviceScans, codec: &str) -> RollupColor {
    let mut t = Tally::default();
    for scan in &device.scans {
        if let Some(c) = scan.classic.iter().find(|c| c.codec == codec) {
            t.add(c.verdict);
        }
    }
    t.color()
}

/// The rollup colour of a voice/call codec across a device's scans.
pub fn voice_rollup(device: &DeviceScans, codec: &str) -> RollupColor {
    let mut t = Tally::default();
    for scan in &device.scans {
        if let Some(c) = scan.voice.iter().find(|c| c.codec == codec) {
            t.add(c.verdict);
        }
    }
    t.color()
}

/// The rollup colour of an LC3 preset for the TWS/Measure codec highlight:
/// the preset in its plainest form (mic off, game off) across the device's
/// scans.
pub fn preset_highlight(device: &DeviceScans, preset: &str) -> RollupColor {
    lc3_rollup(device, preset, false, false, None)
}

/// Whether a picker codec name is LE Audio (LC3), whose results live in the
/// LC3 matrix rather than the classic list. Matched case-insensitively.
fn is_le_codec(codec: &str) -> bool {
    matches!(
        codec.trim().to_ascii_lowercase().as_str(),
        "lc3" | "le" | "le audio" | "le_audio" | "lc3plus" | "lc3-plus"
    )
}

/// The rollup colour of a whole codec by its picker name, for highlighting a
/// codec selector while every codec stays selectable. LE Audio (`lc3` and the
/// LE preset cards) rolls up across *all* of its matrix cells — any preset,
/// mic or game combination counts — so the codec reads green only when every
/// cell that was tried worked; a classic codec uses its classic cells, matched
/// by name case-insensitively. Grey when the device was never tested for it.
pub fn codec_rollup(device: &DeviceScans, codec: &str) -> RollupColor {
    let mut t = Tally::default();
    if is_le_codec(codec) {
        for scan in &device.scans {
            for c in &scan.lc3 {
                t.add(c.verdict);
            }
        }
    } else {
        for scan in &device.scans {
            for c in &scan.classic {
                if c.codec.eq_ignore_ascii_case(codec) {
                    t.add(c.verdict);
                }
            }
        }
    }
    t.color()
}

/// The highlight colour for one codec of a device in a store, by identity (the
/// store keys devices by their upper-cased identity, as
/// `bluecaster_core::codec_test::identity_key` writes them). Grey when the
/// device has no recorded scans, so an untested device dims nothing. This is
/// the hook a codec selector calls per choice to mark the known-working ones
/// without ever removing a choice.
pub fn codec_highlight(store: &ipc::CodecTestStore, identity: &str, codec: &str) -> RollupColor {
    match store.devices.get(&identity.trim().to_uppercase()) {
        Some(d) => codec_rollup(d, codec),
        None => RollupColor::Grey,
    }
}

/// Every codec a device has a recorded result for, by store identity: the
/// distinct classic codec names across its scans, plus `"lc3"` when any LC3
/// matrix cell exists. Lets a highlight row surface what the tester knows —
/// including a codec the device never *declared* (e.g. an assumed codec the
/// tester recorded) — rather than only the device's advertised list. In
/// first-seen order; empty when the device was never tested.
pub fn tested_codecs(store: &ipc::CodecTestStore, identity: &str) -> Vec<String> {
    let Some(device) = store.devices.get(&identity.trim().to_uppercase()) else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    if device.scans.iter().any(|s| !s.lc3.is_empty()) {
        out.push("lc3".to_string());
    }
    for scan in &device.scans {
        for c in &scan.classic {
            if !c.codec.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(&c.codec)) {
                out.push(c.codec.clone());
            }
        }
    }
    out
}

/// The strongest verdict any cell of a scan reached, for a one-line summary of
/// how far a scan got.
pub fn scan_best(scan: &CodecScan) -> CodecVerdict {
    scan.lc3
        .iter()
        .map(|c| c.verdict)
        .chain(scan.classic.iter().map(|c| c.verdict))
        .max()
        .unwrap_or(CodecVerdict::Untested)
}

#[cfg(test)]
mod tests {
    use ipc::{CodecClassicCell, CodecMatrixCell, ScanAdapter};

    use super::*;

    fn scan(
        adapter: &str,
        lc3: Vec<(&str, bool, bool, CodecVerdict)>,
        classic: Vec<(&str, CodecVerdict)>,
    ) -> CodecScan {
        CodecScan {
            adapter: ScanAdapter { vid: 1, pid: 2, chip: "c".into(), instance_id: adapter.into() },
            fingerprint: "fp".into(),
            label: None,
            timestamp_ms: 0,
            lc3: lc3
                .into_iter()
                .map(|(preset, mic, game, verdict)| CodecMatrixCell {
                    preset: preset.into(),
                    mic,
                    game,
                    verdict,
                    mic_verdict: None,
                    mic_preset: None,
                    played: None,
                })
                .collect(),
            classic: classic
                .into_iter()
                .map(|(codec, verdict)| CodecClassicCell { codec: codec.into(), verdict })
                .collect(),
            voice: Vec::new(),
            declared_sink_presets: Vec::new(),
            declared_source_presets: Vec::new(),
        }
    }

    fn device(scans: Vec<CodecScan>) -> DeviceScans {
        DeviceScans { identity: "AA".into(), name: "n".into(), scans }
    }

    #[test]
    fn green_when_it_works_in_every_scan() {
        let d = device(vec![
            scan("u1", vec![("48_4_2", false, false, CodecVerdict::Negotiated)], vec![]),
            scan("u2", vec![("48_4_2", false, false, CodecVerdict::Heard)], vec![]),
        ]);
        assert_eq!(lc3_rollup(&d, "48_4_2", false, false, None), RollupColor::Green);
    }

    #[test]
    fn yellow_when_it_works_in_some_scans_only() {
        let d = device(vec![
            scan("u1", vec![("48_4_2", false, false, CodecVerdict::Negotiated)], vec![]),
            scan("u2", vec![("48_4_2", false, false, CodecVerdict::Failed)], vec![]),
        ]);
        assert_eq!(lc3_rollup(&d, "48_4_2", false, false, None), RollupColor::Yellow);
    }

    #[test]
    fn red_when_attempted_but_never_works() {
        let d = device(vec![scan("u1", vec![("48_4_2", false, false, CodecVerdict::Failed)], vec![])]);
        assert_eq!(lc3_rollup(&d, "48_4_2", false, false, None), RollupColor::Red);
    }

    #[test]
    fn declared_is_its_own_state_absent_is_grey() {
        let d = device(vec![scan("u1", vec![("48_4_2", false, false, CodecVerdict::Declared)], vec![])]);
        // Declared (advertised, never attempted) reads distinctly, not as grey.
        assert_eq!(lc3_rollup(&d, "48_4_2", false, false, None), RollupColor::Declared);
        // A cell that appears in no scan is grey.
        assert_eq!(lc3_rollup(&d, "16_2_2", false, false, None), RollupColor::Grey);
    }

    #[test]
    fn unstable_rolls_up_to_orange() {
        let d = device(vec![scan("u1", vec![("48_4_2", false, false, CodecVerdict::Unstable)], vec![])]);
        assert_eq!(lc3_rollup(&d, "48_4_2", false, false, None), RollupColor::Orange);
    }

    #[test]
    fn orange_wins_over_green_or_heard() {
        // One scan heard the preset, another found it unstable: orange wins.
        let d = device(vec![
            scan("u1", vec![("48_4_2", false, false, CodecVerdict::Heard)], vec![]),
            scan("u2", vec![("48_4_2", false, false, CodecVerdict::Unstable)], vec![]),
        ]);
        assert_eq!(lc3_rollup(&d, "48_4_2", false, false, None), RollupColor::Orange);
        // And over a plain Negotiated.
        let d2 = device(vec![
            scan("u1", vec![("48_4_2", false, false, CodecVerdict::Negotiated)], vec![]),
            scan("u2", vec![("48_4_2", false, false, CodecVerdict::Unstable)], vec![]),
        ]);
        assert_eq!(lc3_rollup(&d2, "48_4_2", false, false, None), RollupColor::Orange);
    }

    #[test]
    fn mic_rollup_reads_the_mic_verdict_apart_from_the_sink() {
        // A game-duplex cell: the sink negotiated, but the microphone proved
        // unstable. The sink rollup is green; the mic rollup is orange — the two
        // directions colour independently.
        let mut d = device(vec![scan("u1", vec![("48_4_gr", true, true, CodecVerdict::Negotiated)], vec![])]);
        d.scans[0].lc3[0].mic_verdict = Some(CodecVerdict::Unstable);
        assert_eq!(lc3_rollup(&d, "48_4_gr", true, true, None), RollupColor::Green);
        assert_eq!(lc3_mic_rollup(&d, "48_4_gr", true, None), RollupColor::Orange);
        // A cell whose mic was never evaluated (None) reads grey, and does not
        // drag the sink's own colour.
        let d2 = device(vec![scan("u1", vec![("48_4_gr", true, true, CodecVerdict::Negotiated)], vec![])]);
        assert_eq!(lc3_mic_rollup(&d2, "48_4_gr", true, None), RollupColor::Grey);
        assert_eq!(lc3_rollup(&d2, "48_4_gr", true, true, None), RollupColor::Green);
    }

    #[test]
    fn played_reads_the_latest_scans_cell() {
        // A failed cell carrying the codec that ran in its place: lc3_played
        // returns it, from the most recent scan.
        let mut older = scan("u1", vec![("48_5_gr", true, true, CodecVerdict::Failed)], vec![]);
        older.timestamp_ms = 100;
        older.lc3[0].played = Some("old_32_2_2".into());
        let mut newer = scan("u2", vec![("48_5_gr", true, true, CodecVerdict::Failed)], vec![]);
        newer.timestamp_ms = 200;
        newer.lc3[0].played = Some("32_2_2".into());
        let d = device(vec![older, newer]);
        assert_eq!(lc3_played(&d, "48_5_gr", true, true, None).as_deref(), Some("32_2_2"));
        // A cell without a recorded `played`, and a cell that is not present,
        // both read None.
        let d2 = device(vec![scan("u1", vec![("48_4_2", false, false, CodecVerdict::Failed)], vec![])]);
        assert_eq!(lc3_played(&d2, "48_4_2", false, false, None), None);
        assert_eq!(lc3_played(&d2, "16_2_2", false, false, None), None);
    }

    #[test]
    fn classic_and_highlight_and_best() {
        let d = device(vec![
            scan("u1", vec![("48_4_2", false, false, CodecVerdict::Negotiated)], vec![("ldac", CodecVerdict::Heard)]),
            scan("u2", vec![], vec![("ldac", CodecVerdict::Declared)]),
        ]);
        // ldac: heard in u1, only advertised in u2 -> green (advertised-but-
        // untested is not failure evidence, so it does not block green).
        assert_eq!(classic_rollup(&d, "ldac"), RollupColor::Green);
        assert_eq!(preset_highlight(&d, "48_4_2"), RollupColor::Green);
        assert_eq!(scan_best(&d.scans[0]), CodecVerdict::Heard);
    }

    #[test]
    fn declared_elsewhere_does_not_block_green() {
        // The real case: a preset negotiated in one scan but only advertised in
        // another (e.g. an earlier scan with a different GATT fingerprint).
        // That advertised scan must not drag it down to yellow.
        let d = device(vec![
            scan("fp-gatt", vec![("48_4_2", false, false, CodecVerdict::Negotiated)], vec![]),
            scan("fp-nogatt", vec![("48_4_2", false, false, CodecVerdict::Declared)], vec![]),
        ]);
        assert_eq!(lc3_rollup(&d, "48_4_2", false, false, None), RollupColor::Green);
        // And a manual "works" (Heard) over a declared scan reaches green too.
        let d2 = device(vec![
            scan("fp-gatt", vec![("48_2_2", false, false, CodecVerdict::Heard)], vec![]),
            scan("fp-nogatt", vec![("48_2_2", false, false, CodecVerdict::Declared)], vec![]),
        ]);
        assert_eq!(lc3_rollup(&d2, "48_2_2", false, false, None), RollupColor::Green);
        // But a genuine failure in another scan is still yellow.
        let d3 = device(vec![
            scan("a", vec![("48_2_2", false, false, CodecVerdict::Heard)], vec![]),
            scan("b", vec![("48_2_2", false, false, CodecVerdict::Failed)], vec![]),
        ]);
        assert_eq!(lc3_rollup(&d3, "48_2_2", false, false, None), RollupColor::Yellow);
    }

    #[test]
    fn codec_rollup_lc3_aggregates_all_cells() {
        // LC3 reads over every matrix cell: one failing cell among working ones
        // makes the whole codec yellow, not green.
        let d = device(vec![scan(
            "u1",
            vec![("48_4_2", false, false, CodecVerdict::Negotiated), ("48_4_2", true, false, CodecVerdict::Failed)],
            vec![],
        )]);
        assert_eq!(codec_rollup(&d, "lc3"), RollupColor::Yellow);
        assert_eq!(codec_rollup(&d, "LC3"), RollupColor::Yellow); // case-insensitive
        // All cells working -> green.
        let d2 = device(vec![scan("u1", vec![("48_4_2", false, false, CodecVerdict::Heard)], vec![])]);
        assert_eq!(codec_rollup(&d2, "lc3"), RollupColor::Green);
    }

    #[test]
    fn codec_rollup_classic_matches_name_case_insensitively() {
        let d = device(vec![scan("u1", vec![], vec![("aptX", CodecVerdict::Negotiated)])]);
        assert_eq!(codec_rollup(&d, "aptx"), RollupColor::Green);
        // A codec the device was never tested for is grey.
        assert_eq!(codec_rollup(&d, "sbc"), RollupColor::Grey);
    }

    #[test]
    fn tested_codecs_lists_lc3_and_classic_including_undeclared() {
        let mut store = ipc::CodecTestStore::default();
        store.devices.insert(
            "AA".into(),
            device(vec![scan(
                "u1",
                vec![("48_4_2", false, false, CodecVerdict::Negotiated)],
                vec![("aptx_adaptive", CodecVerdict::Heard), ("sbc", CodecVerdict::Failed)],
            )]),
        );
        assert_eq!(tested_codecs(&store, "aa"), ["lc3", "aptx_adaptive", "sbc"]);
        // An untested device yields nothing.
        assert!(tested_codecs(&store, "ZZ").is_empty());
    }

    #[test]
    fn codec_highlight_by_identity_and_missing_device() {
        let mut store = ipc::CodecTestStore::default();
        store.devices.insert("AA:BB".into(), device(vec![scan("u1", vec![], vec![("sbc", CodecVerdict::Heard)])]));
        // The store keys by upper-cased identity; a lower-cased lookup still hits.
        assert_eq!(codec_highlight(&store, "aa:bb", "sbc"), RollupColor::Green);
        // An unknown device dims nothing.
        assert_eq!(codec_highlight(&store, "CC:DD", "sbc"), RollupColor::Grey);
    }
}
