//! Codec tester (Developer > Tools > Codec tester): per headphone, which
//! codecs and settings really work, kept per (device identity × adapter ×
//! device state). The long form of the design, and the locked rules, are in
//! `codec-tester-design.md` next to this file.
//!
//! Three strengths of evidence (`ipc::CodecVerdict`): L1 *declared* (the
//! device's advertised capabilities, no audio), L2 *negotiated* (the ordinary
//! LE stream-start path is driven for each preset × mic × game and the result
//! recorded) and L3 *heard* (a short test signal the user confirms). The store
//! is keyed by identity address; within a device a scan is keyed by (adapter,
//! fingerprint), so two states of the same device never clobber each other.
//!
//! This module is the pure part: load/save the JSON store, the fingerprint,
//! the merge of a re-scan, and which matrix cells a scan mode attempts. The
//! host-driving (reading capabilities, attempting streams) lives in the core
//! `state` dispatch, which has the adapter and the LE host; it calls in here.
//! The colour rollup for display lives in `ui_model::view::codec_test`.

use std::path::Path;
use std::sync::Mutex;

use ipc::{
    AdapterInfo, CodecClassicCell, CodecMatrixCell, CodecScan, CodecScanMode, CodecTestStore, CodecTestTarget,
    CodecVerdict, DeviceScans, ScanAdapter,
};

use crate::paths;

/// One reader or writer of codec_test.json at a time.
static STORE_FILE: Mutex<()> = Mutex::new(());

/// Loads codec_test.json (an empty store when it is missing or unreadable).
pub fn load(dir: &Path) -> CodecTestStore {
    let _g = STORE_FILE.lock().unwrap_or_else(|e| e.into_inner());
    std::fs::read_to_string(paths::codec_test_file(dir))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Writes the store back to codec_test.json.
pub fn save(dir: &Path, store: &CodecTestStore) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(store).map_err(std::io::Error::other)?;
    let _g = STORE_FILE.lock().unwrap_or_else(|e| e.into_inner());
    std::fs::create_dir_all(paths::devices_dir(dir))?;
    std::fs::write(paths::codec_test_file(dir), text)
}

/// The identity address used as the store key: upper-case, trimmed.
pub fn identity_key(address: &str) -> String {
    address.trim().to_uppercase()
}

/// The scan adapter identity from the active adapter.
pub fn scan_adapter(a: &AdapterInfo) -> ScanAdapter {
    ScanAdapter { vid: a.vid, pid: a.pid, chip: a.display_name.clone(), instance_id: a.instance_id.clone() }
}

/// Unix time in milliseconds (0 before the epoch, which cannot happen).
pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// A stable fingerprint of what the device *is* to the radio: the sorted set
/// of its GATT service/characteristic UUIDs together with its declared sink
/// and source PACS (represented by their sorted preset names). Hex of an
/// FNV-1a 64-bit hash, so it is stable across runs and platforms (unlike
/// `std`'s default hasher).
pub fn fingerprint(gatt_uuids: &[String], sink_presets: &[String], source_presets: &[String]) -> String {
    let norm = |v: &[String]| {
        let mut out: Vec<String> = v.iter().map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect();
        out.sort();
        out.dedup();
        out
    };
    let mut h = Fnv::new();
    for (tag, list) in [("g", gatt_uuids), ("k", sink_presets), ("s", source_presets)] {
        h.add(tag.as_bytes());
        for item in norm(list) {
            h.add(b"\x1f");
            h.add(item.as_bytes());
        }
        h.add(b"\x1e");
    }
    format!("{:016x}", h.finish())
}

/// FNV-1a, 64-bit: a small, dependency-free, stable hash.
struct Fnv(u64);

impl Fnv {
    fn new() -> Fnv {
        Fnv(0xcbf2_9ce4_8422_2325)
    }
    fn add(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

/// Merges a freshly produced scan into a device's scans: an existing scan with
/// the same (adapter, fingerprint) is replaced in place (newest wins), else
/// the scan is added as a new variant.
pub fn merge_scan(device: &mut DeviceScans, scan: CodecScan) {
    if let Some(slot) = device.scans.iter_mut().find(|s| s.adapter == scan.adapter && s.fingerprint == scan.fingerprint)
    {
        let label = slot.label.take().or_else(|| scan.label.clone());
        // Start from the new scan (fresh declared lists, timestamp, live
        // negotiations), then carry the earlier verdicts forward so a re-scan
        // never drops accumulated evidence or the user's manual marks: each
        // old cell raises (or creates) its match in the merged scan.
        let old = std::mem::replace(slot, CodecScan { label, ..scan });
        for c in &old.lc3 {
            let cell = lc3_cell(slot, &c.preset, c.mic, c.game, c.mic_preset.as_deref());
            raise(&mut cell.verdict, c.verdict);
            raise_opt(&mut cell.mic_verdict, c.mic_verdict);
            // What ran in a failed preset's place goes with its verdict
            if cell.verdict == CodecVerdict::Failed && cell.played.is_none() {
                cell.played.clone_from(&c.played);
            }
        }
        for c in &old.classic {
            raise(&mut classic_cell(slot, &c.codec).verdict, c.verdict);
        }
        for c in &old.voice {
            raise(&mut voice_cell(slot, &c.codec).verdict, c.verdict);
        }
    } else {
        device.scans.push(scan);
    }
}

/// Resets a device's recorded verdicts before a fresh run, so the next run
/// measures from scratch (a plain run only raises). For each scan: every LC3
/// cell drops to `Declared` when its preset is advertised as a sink (mic/game
/// off and present in `declared_sink_presets`), else `Untested`; every classic
/// cell drops to `Declared` (classic cells originate from the declared codec
/// list). The declared lists and the matrix layout are left intact.
pub fn reset_device(device: &mut DeviceScans) {
    for scan in &mut device.scans {
        let declared_sinks = scan.declared_sink_presets.clone();
        for c in &mut scan.lc3 {
            reset_lc3_cell(c, &declared_sinks);
        }
        for c in &mut scan.classic {
            c.verdict = CodecVerdict::Declared;
        }
        for c in &mut scan.voice {
            c.verdict = CodecVerdict::Untested;
        }
    }
}

/// One LC3 cell back to its post-reset state: `Declared` for an advertised
/// sink preset, else `Untested`. The microphone direction has no declared
/// baseline (its preset is derived from the sink at test time), so it clears to
/// "never evaluated"; the codec that ran in a failed cell's place clears too.
fn reset_lc3_cell(c: &mut CodecMatrixCell, declared_sinks: &[String]) {
    c.verdict = if !c.mic && !c.game && declared_sinks.iter().any(|p| p == &c.preset) {
        CodecVerdict::Declared
    } else {
        CodecVerdict::Untested
    };
    c.mic_verdict = None;
    c.played = None;
}

/// Reset only the cells matching `targets` (one branch of the tree), leaving
/// every other cell as it is. Applies the same per-cell rule as
/// [`reset_device`], across every scan (the rollup colours aggregate over all
/// scans, so a branch reset that missed older scans would leave stale colour).
pub fn reset_targets(device: &mut DeviceScans, targets: &[CodecTestTarget]) {
    for scan in &mut device.scans {
        let declared_sinks = scan.declared_sink_presets.clone();
        for c in &mut scan.lc3 {
            let hit = targets.iter().any(|t| {
                matches!(t,
                    CodecTestTarget::Lc3 { preset, mic, game, mic_preset, .. }
                    if *preset == c.preset && *mic == c.mic && *game == c.game
                        && mic_preset.as_deref() == c.mic_preset.as_deref())
            });
            if hit {
                reset_lc3_cell(c, &declared_sinks);
            }
        }
        for c in &mut scan.classic {
            if targets.iter().any(|t| matches!(t, CodecTestTarget::Classic { codec } if *codec == c.codec)) {
                c.verdict = CodecVerdict::Declared;
            }
        }
        for c in &mut scan.voice {
            if targets.iter().any(|t| matches!(t, CodecTestTarget::Voice { codec } if *codec == c.codec)) {
                c.verdict = CodecVerdict::Untested;
            }
        }
    }
}

/// Gets or inserts the device entry for an identity.
pub fn device_entry<'a>(store: &'a mut CodecTestStore, identity: &str, name: &str) -> &'a mut DeviceScans {
    let key = identity_key(identity);
    let entry = store.devices.entry(key.clone()).or_insert_with(|| DeviceScans {
        identity: key,
        name: name.into(),
        scans: Vec::new(),
    });
    if !name.is_empty() {
        entry.name = name.into();
    }
    entry
}

/// Raises a cell's verdict to `to` if it is stronger (the ladder never drops
/// within one scan, e.g. L1 then L2 then L3 accumulate).
pub fn raise(cell: &mut CodecVerdict, to: CodecVerdict) {
    if to > *cell {
        *cell = to;
    }
}

/// Raises an optional verdict (the microphone direction of a cell) to `to` if
/// it is stronger, filling it in when it was `None` (never evaluated). `None`
/// for `to` leaves the cell untouched, so carrying an un-evaluated mic forward
/// never clears an existing one.
pub fn raise_opt(cell: &mut Option<CodecVerdict>, to: Option<CodecVerdict>) {
    if let Some(to) = to {
        match cell {
            Some(cur) => raise(cur, to),
            None => *cell = Some(to),
        }
    }
}

/// Which LC3 matrix cells (preset × mic × game) a scan mode attempts, given
/// the sink presets the device declared and whether the device can do game
/// mode. `Declared` attempts nothing (L1 only); `Quick` takes a few
/// representative presets; `Full` takes every declared preset. The mic axis is
/// included only when the device declared a source preset; the game axis only
/// when `game_available`.
pub fn matrix_plan(
    mode: CodecScanMode,
    sink_presets: &[String],
    has_source: bool,
    game_available: bool,
) -> Vec<(String, bool, bool, Option<String>)> {
    if mode == CodecScanMode::Declared {
        return Vec::new();
    }
    let presets: Vec<String> = match mode {
        CodecScanMode::Quick => quick_presets(sink_presets),
        _ => sink_presets.to_vec(),
    };
    let mics = if has_source { vec![false, true] } else { vec![false] };
    let games = if game_available { vec![false, true] } else { vec![false] };
    let mut out = Vec::new();
    for preset in presets {
        for &mic in &mics {
            for &game in &games {
                // The automatic layout pairs the microphone automatically
                // (`mic_preset` None); the sink×mic matrix's explicit pairings
                // are driven from the tree (manual force) and the live recorder.
                out.push((preset.clone(), mic, game, None));
            }
        }
    }
    out
}

/// A few representative presets of those declared: the highest-rate, a
/// mid-rate and the lowest-rate, in the declared order, without repeats.
fn quick_presets(sink_presets: &[String]) -> Vec<String> {
    if sink_presets.len() <= 3 {
        return sink_presets.to_vec();
    }
    let last = sink_presets.len() - 1;
    let mid = last / 2;
    let mut out = Vec::new();
    for i in [0, mid, last] {
        let p = &sink_presets[i];
        if !out.contains(p) {
            out.push(p.clone());
        }
    }
    out
}

/// A declared-only (L1) scan from the capabilities read for a device: every
/// declared preset becomes a `Declared` LC3 cell (mic/game off), and every
/// classic codec a `Declared` classic cell.
pub fn declared_scan(
    adapter: ScanAdapter,
    fingerprint: String,
    sink_presets: Vec<String>,
    source_presets: Vec<String>,
    classic_codecs: &[String],
) -> CodecScan {
    let lc3 = sink_presets
        .iter()
        .map(|preset| CodecMatrixCell {
            preset: preset.clone(),
            mic: false,
            game: false,
            verdict: CodecVerdict::Declared,
            mic_verdict: None,
            mic_preset: None,
            played: None,
        })
        .collect();
    let classic = classic_codecs
        .iter()
        .map(|codec| CodecClassicCell { codec: codec.clone(), verdict: CodecVerdict::Declared })
        .collect();
    // Voice/call codecs are not advertised in PACS/GATT, so there is no
    // declared baseline — the catalogue is fixed and starts Untested.
    let voice = VOICE_CODECS
        .iter()
        .map(|codec| CodecClassicCell { codec: (*codec).into(), verdict: CodecVerdict::Untested })
        .collect();
    CodecScan {
        adapter,
        fingerprint,
        label: None,
        timestamp_ms: now_ms(),
        lc3,
        classic,
        voice,
        declared_sink_presets: sink_presets,
        declared_source_presets: source_presets,
    }
}

/// The voice/call codecs the tester lists, by key (CVSD, mSBC classic HFP and
/// LC3-SWB LE telephony).
pub const VOICE_CODECS: [&str; 3] = ["cvsd", "msbc", "lc3_swb"];

/// Finds (or inserts, as `Untested`) an LC3 cell in a scan and returns it. A
/// cell is identified by `(preset, mic, game, mic_preset)`, so one sink can hold
/// several microphone pairings as distinct cells (the sink×mic matrix).
pub fn lc3_cell<'a>(
    scan: &'a mut CodecScan,
    preset: &str,
    mic: bool,
    game: bool,
    mic_preset: Option<&str>,
) -> &'a mut CodecMatrixCell {
    if let Some(i) = scan
        .lc3
        .iter()
        .position(|c| c.preset == preset && c.mic == mic && c.game == game && c.mic_preset.as_deref() == mic_preset)
    {
        return &mut scan.lc3[i];
    }
    scan.lc3.push(CodecMatrixCell {
        preset: preset.into(),
        mic,
        game,
        verdict: CodecVerdict::Untested,
        mic_verdict: None,
        mic_preset: mic_preset.map(Into::into),
        played: None,
    });
    scan.lc3.last_mut().expect("just pushed")
}

/// Finds (or inserts, as `Untested`) a classic-codec cell in a scan.
pub fn classic_cell<'a>(scan: &'a mut CodecScan, codec: &str) -> &'a mut CodecClassicCell {
    if let Some(i) = scan.classic.iter().position(|c| c.codec == codec) {
        return &mut scan.classic[i];
    }
    scan.classic.push(CodecClassicCell { codec: codec.into(), verdict: CodecVerdict::Untested });
    scan.classic.last_mut().expect("just pushed")
}

/// Finds (or inserts, as `Untested`) a voice/call-codec cell in a scan.
pub fn voice_cell<'a>(scan: &'a mut CodecScan, codec: &str) -> &'a mut CodecClassicCell {
    if let Some(i) = scan.voice.iter().position(|c| c.codec == codec) {
        return &mut scan.voice[i];
    }
    scan.voice.push(CodecClassicCell { codec: codec.into(), verdict: CodecVerdict::Untested });
    scan.voice.last_mut().expect("just pushed")
}

// ---- L2 negotiation (milestone 3) --------------------------------------
//
// The L2 orchestration is pure: it walks a matrix plan (or the classic codec
// list) and, for each cell, calls an `attempt` closure that drives the real
// stream-start path and returns the verdict reached (`Negotiated` when the
// stream configured and started, `Failed` when it was refused, `Untested`
// when the cell was only laid out but not attempted). Keeping the live
// attempt injected makes this unit-testable without hardware, and lets the
// caller (the core `state` dispatch) own the stream subsystem, timeouts and
// the restore of the prior stream.
//
// How a cell maps to a forced stream request (what `attempt` does on
// hardware): force the media preset to `preset` (for `game`, the vendor game
// preset instead, via the LE debug preset hook in `le_stream`), request the
// headset microphone when `mic`, then start the ordinary stream to the device
// and watch the stream state reach Streaming (Negotiated) or Error (Failed)
// within the per-step timeout, then stop. Classic: force the codec key and
// watch the A2DP negotiation the same way.

/// A step of an L2 attempt, as the caller should run it: which media preset to
/// force, whether to request the microphone, and whether this is the vendor
/// game codec (the game preset replaces the media preset).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellPlan {
    pub preset: String,
    pub mic: bool,
    pub game: bool,
    /// The explicit microphone pairing of a sink×mic duplex cell; `None` for a
    /// sink-only cell or an automatically-paired microphone.
    pub mic_preset: Option<String>,
}

/// The matrix plan of a scan mode as [`CellPlan`]s (a thin wrapper over
/// [`matrix_plan`], for the caller that drives the attempts).
pub fn cell_plans(
    mode: CodecScanMode,
    sink_presets: &[String],
    has_source: bool,
    game_available: bool,
) -> Vec<CellPlan> {
    matrix_plan(mode, sink_presets, has_source, game_available)
        .into_iter()
        .map(|(preset, mic, game, mic_preset)| CellPlan { preset, mic, game, mic_preset })
        .collect()
}

/// Walks an LC3 matrix plan: for each cell, calls `attempt` (the live
/// stream-start attempt on hardware; returns the verdict reached) and raises
/// the cell to it. A cell that `attempt` leaves `Untested` is laid out in the
/// matrix without lowering any verdict already recorded.
pub fn negotiate_plan<F>(scan: &mut CodecScan, plan: &[CellPlan], mut attempt: F)
where
    F: FnMut(&CellPlan) -> CodecVerdict,
{
    for cell in plan {
        let verdict = attempt(cell);
        raise(&mut lc3_cell(scan, &cell.preset, cell.mic, cell.game, cell.mic_preset.as_deref()).verdict, verdict);
    }
}

/// Walks the classic codecs of a scan: for each, calls `attempt` and raises
/// the cell to the verdict reached.
pub fn negotiate_classic<F>(scan: &mut CodecScan, codecs: &[String], mut attempt: F)
where
    F: FnMut(&str) -> CodecVerdict,
{
    for codec in codecs {
        let verdict = attempt(codec);
        raise(&mut classic_cell(scan, codec).verdict, verdict);
    }
}

/// Lays out the cells an L2 scan will cover, without attempting them: every
/// planned cell is inserted (as `Untested` when new), so the tester matrix
/// shows the full preset × mic × game grid the scan mode targets even before
/// the live attempts run on hardware.
pub fn lay_out_plan(scan: &mut CodecScan, plan: &[CellPlan]) {
    negotiate_plan(scan, plan, |_| CodecVerdict::Untested);
}

#[cfg(test)]
mod tests;
