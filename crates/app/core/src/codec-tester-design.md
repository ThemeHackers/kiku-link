# Codec tester — design

A per-headphone diagnostic that finds out which codecs and settings *really*
work for a device, and records the result keyed by (device identity × adapter ×
device state). Lives behind developer mode as a tool (Developer > Tools > Codec
tester), next to TWS and Measure.

This file is the long form; `codec_test.rs` carries the short module doc. The
locked design below is not to be redesigned — only filled in.

## Why

A device's advertised capabilities (its PACS records, its classic A2DP codec
caps) are a promise, not a fact: adapters refuse configurations, firmware lies,
and a device behaves differently depending on which other profiles it has up.
The tester separates three strengths of evidence and keeps them per adapter and
per device state, so the answer is honest about *where* a codec works.

## Three verdict levels

- **L1 "declared"** — read the device's advertised capabilities (LE: PACS sink
  + source, surfaced as the LC3 presets it allows via
  `Host::le_supported_presets`; classic: the A2DP codec caps it offered, kept in
  `device_codecs.json`). Automatic, no audio, no negotiation.
- **L2 "negotiated"** — automatically attempt each LC3 preset × microphone
  (on/off) × game-mode (on/off) through the *existing* LE stream-start path
  (Config Codec → QoS → Enable); record whether each was accepted, rejected, or
  actually started. Classic: attempt each classic codec and observe the
  negotiation. Two scan modes:
  - **Quick** — L1 for everything, plus a few representative L2 attempts.
  - **Full** — the full L2 matrix.
  Every L2 step has a timeout so a device that never answers cannot hang a scan.
- **L3 "heard"** — play a short test signal (volume ≤ half) on a negotiated
  configuration and let the user confirm it sounded correct. Records heard-OK.

The per-cell verdict is a ladder (`CodecVerdict`):
`Untested < Declared < Failed < Negotiated < Heard`.

- `Untested` — never looked at.
- `Declared` — advertised (L1) but not yet attempted.
- `Failed` — attempted (L2) but never configured/started.
- `Negotiated` — L2 succeeded (configured, QoS, enabled, SDUs flowing).
- `Heard` — L3, the user confirmed the sound.

## Storage — keyed by (device identity × adapter × device state)

`codec_test.json` in the devices folder (`paths::codec_test_file`), the same
load/save pattern as `device_le_presets.json` (`devices.rs`). Shape:

```
CodecTestStore { devices: { <identity-address-upper>: DeviceScans } }
DeviceScans    { identity, name, scans: [CodecScan] }
CodecScan      { adapter, fingerprint, label?, timestamp_ms,
                 lc3: [MatrixCell], classic: [ClassicCell],
                 declared_sink_presets, declared_source_presets }
MatrixCell     { preset, mic, game, verdict }
ClassicCell    { codec, verdict }
ScanAdapter    { vid, pid, chip, instance_id }
```

- **Device identity** — identity address (upper-case) + name. One `DeviceScans`
  per identity.
- **Fingerprint** — a stable hash of what the device *is* from the radio's point
  of view: the sorted set of GATT service + characteristic UUIDs
  (`Host::le_services`) together with the declared sink/source PACS records
  (represented by the sorted declared preset names). Two physical states of the
  same device that present differently (e.g. LE Audio toggled, a firmware
  change) get different fingerprints, so their results do not clobber each
  other. Manual labelling of a fingerprint is a later feature; for now the
  fingerprint is auto-derived and shown as a short hex id.
- **Device state** — captured by (adapter + fingerprint). A re-scan produces a
  `CodecScan`; if an existing scan has the same (adapter + fingerprint) it is
  updated in place, otherwise it is added as a new variant.

### Merge (re-scan)

`merge_scan(device, new)`:
1. find an existing scan with the same `adapter` *and* `fingerprint`;
2. if found, replace it in place (newest wins, timestamp refreshed);
3. else push it as a new variant.

Cells never silently lose a stronger verdict within one scan: a later pass of
the same scan only *raises* a cell (`verdict.max`), so an L1 pass followed by L2
then L3 accumulates, but a brand-new re-scan starts fresh.

## Colour rollup

Across all of a device's scans (every adapter, every fingerprint), each codec /
matrix cell rolls up to one colour for the headline and for the codec-selector
highlight:

- **ORANGE** — negotiated but the link proved unstable (dropped mid-stream) in
  any scan; takes precedence over green/yellow.
- **GREEN** — negotiated or heard in *every* scan that actually tried it. A scan
  that only *declared* (advertised) the codec is not failure evidence, so it
  does not count against green.
- **YELLOW** — a real attempt worked in some scans/adapters but failed in others.
- **RED** — attempted at least once but never negotiated anywhere.
- **DECLARED** — only advertised, never tried in any scan.
- **GREY** — never seen at all.

Rollup is pure and lives in `ui-model` (`view::codec_test`) so both the tester
screen and a codec selector can show it; it is unit-tested there.
Storage, fingerprint and merge are pure and live in `core::codec_test`,
unit-tested there.

## Feedback into the codec selector

A codec selector *highlights* supported codecs with the colour rollup but keeps
**all** codecs selectable — the tester informs, it never restricts. The hook is
`ui_model::view::codec_test::codec_highlight(store, identity, codec)` →
`RollupColor` (green/yellow/red/grey), plus `codec_rollup(device, codec)`; both
are pure and unit-tested. LC3 rolls up across every matrix cell; a classic codec
matches by name, case-insensitively; an untested device is grey (dims nothing).

### On TWS and Measure (M6, done)

The milestone named TWS and Measure, but neither screen *had* a codec picker:
`screens/tws.rs` is the matrix mixer + signal chain, `screens/measure.rs` only
*displays* the streaming codec. So a **Codec** section was added to both
(`screens/tws.rs::codec_block`, `screens/measure.rs::codec_block`):

- the streaming headphone's picker, reusing `screens/home.rs::codec_picker`
  (classic / LE / dual and the save action all behave exactly as on Home), so
  the codec can be chosen there without opening Codecs;
- a tester-results row, `ui::codec_tester::rollup_row`, driven by
  `view::codec_test::tested_codecs` + `codec_highlight` — one coloured chip per
  codec the tester reached (green/yellow/red), including a codec the device
  never declared; a dim hint points at the Codec tester when a device has none.

Each screen fetches `Method::CodecTestStore` once when it opens (so a scan run
while the screen is already open shows after reopening it). The picker offers
exactly what it did before — the tester only marks codecs, so every codec stays
selectable. The block binds to the streaming device; with nothing streaming it
shows a hint.

The reusable hook is `ui_model::view::codec_test::codec_highlight(store,
identity, codec)` → `RollupColor`, plus `codec_rollup` / `tested_codecs`; all
pure and unit-tested.

**Not done (the Home/Codecs screens):** the same highlight on the Home flyout
and the Codecs card grid. Those are the busiest codec screens and the change is
visual; the hook is ready, but wiring it there is left for the user to eyeball.

## Codec gates — audit (M7)

The design says the tester *informs* but never *restricts*: all codecs stay
selectable. M7 audited where the app currently restricts the selectable codecs,
to decide what to remove or extend. Findings:

- **The one real capability gate is `view::codecs::codec_shown(id, picked,
  known, hide, on_request)`.** With `hide` true it drops any codec whose
  `codec_support` is `NotOffered` for the device (keeping the picked one, and
  SBC when nothing is known). It is applied in two live places:
  - `view::home::codec_picker` (home.rs:350) — **always `hide = true`**, so the
    device-card flyout only offers declared codecs.
  - `view::codecs` card list (codecs.rs:260) — `hide` is a parameter the Codecs
    screen controls (show-all vs. offered-only).
  `known` comes from `profile::known_codecs` (the device's declared A2DP codecs)
  and `on_request` from `profile::codecs_on_request`.
- **`codecs::offered_codecs(list, developer)` is not a capability gate** — it
  only hides developer-only codecs (FastStream, Opus 05, …) outside developer
  mode. Leave it alone.
- The LE side has no equivalent list gate (an LE device is LC3-only; the picker
  shows the name).

**Resolution (M7, done).** On a second look the gate needs no loosening in
practice, and the useful part was done safely:

- A codec can only be *negotiated* (the tester's whole L2 step) if the device
  *offers* it — you cannot start a stream with a codec the sink does not
  support. So the tester's non-grey verdicts are, in practice, a **subset** of
  the offered codecs the gate already shows. The gate therefore never hides a
  codec the tester proved works; "declared" already covers it. The only edge is
  an *assumed* codec (in `Device.codecs_assumed`, not `known`) that the tester
  recorded — narrow, and the embedded TWS/Measure block surfaces it (below).
- The real goal — "all codecs incl. classic selectable on TWS/Measure" — is met
  by the M6 block: it reuses `home::codec_picker`, which shows every codec the
  device *offers* (classic SBC/AAC/aptX/LDAC included) and only ever hides ones
  it cannot use. Nothing was restricted.
- The tester's **full** knowledge is shown regardless of the declared list:
  `view::codec_test::tested_codecs(store, identity)` returns every codec with a
  recorded result (classic names + `lc3`), and the TWS/Measure highlight row
  drives off it — so a codec the device never declared but the tester reached
  still appears with its colour.

**Deliberately *not* done (would be app-wide and visually unverifiable, for
near-zero real gain):** making a *non-offered* codec actually *selectable* in
the shared Home/Codecs picker. It would mean threading the `CodecTestStore`
through `codec_picker`/`device_cards` (or into `Snapshot` via the core event
path) and changing `codec_shown` to `shown || codec_highlight(..) != Grey` — a
change to the app's two busiest codec screens whose effect can only be judged by
eye, to surface codecs that essentially cannot be streamed anyway. Left for the
user to decide with the app open; the `codec_highlight` hook is ready if wanted.

## Tree-based tester (agreed with the user 2026-12-26)

The flat per-device results grow into one **codec tree** the user walks. Scope
of a test is the codec/preset only — equalisers, crossfeed and microphone
processing are **not** swept.

**Interaction model.** One tree, a filter **Declared / All**, and on any node two
actions: a *branch* offers **Sweep** (drive everything below it, by the filter);
a *leaf* offers **Test** (one specific codec/preset). So the three run modes are
Sweep(declared), Sweep(all) and Manual(one leaf). Automatic verdict = the stream
reached `Streaming` with that codec/preset → Negotiated; otherwise Failed. Heard
(L3) stays a manual confirm with the test signal.

**Tree shape (per type).**
- **Classic A2DP** — leaves are the codecs (`codec::CodecKind`). Sweep: verify each
  works on its declared/default settings, no option sweep. Manual on a codec:
  sweep its own options (quality, sample rate, bit depth, ABR; SBC/SBC XQ also
  bitpool/min/blocks/subbands/allocation/channels) or check one combination.
- **Voice / call** — CVSD, mSBC, LC3-SWB (classic), LC3 / LC3-LL (LE). No tunable
  options: Sweep = which one comes up; Manual = pick one.
- **LE Audio (LC3)** — branches Media, Low latency, Game, Microphone. Sweep: every
  preset of the branch, each **× {mic on, mic off}**. Manual: one preset.

**Microphone output.** A selector independent of the profile: default **monitor
straight into the headphones under test** (bypassing other audio devices), or a
virtual cable / the system default / off (connection check only).

**Catalogue source of truth.** `codec::CodecKind::ALL` (classic + voice keys) and
`le_audio::presets::PresetTable` (LC3 presets by branch). ui-model depends only on
`ipc`, so `view::codec_tree` keeps a small mirror of these lists as consts; keep
them in step with those crates.

### Stages (each self-contained, verified on hardware between)

1. **Tree frame + filter** — draw the tree (3 types), Declared/All toggle,
   declared/negotiated markers, node selection. Actions stay: declared scan (auto
   on device pick, no audio) + manual Play test signal. No audio sweep yet.
2. **Manual test of one leaf** — force the codec/preset, start the stream, record
   Negotiated/Failed (+ optional test signal). One force at a time.
3. **Auto sweep from a branch** — Sweep walks the leaves below in order, progress
   and Stop. Interrupts audio per step.
4. **Classic: option sweep** (manual) — expand a chosen codec's own settings.
5. **LE Audio with microphone + mic routing** — each preset × {mic on/off}; the
   mic-output selector, including monitor into the headphones under test.
6. **Voice codecs** — sweep CVSD/mSBC/LC3-SWB (+ LC3/LC3-LL for the LE call).

Stage 1 is in `ui_model::view::codec_tree` (pure, tested) + the tester screen.
Branch rows collapse with a +/− toggle; leaf rows select for Test.

### Stage 2 status (2026-12-26)

Done: pick a leaf, **Test selected** forces its codec/preset. The force is a
*transient* stream — `codec_test.force` (`CodecTestForce { device, target }`,
`target` = `Classic { codec }` | `Lc3 { preset }`) builds a copy of the device's
saved profile with an empty name, sets the codec (classic, `codec_forced`) or
`le_preset` (LE), and `begin_stream(req, None)`: no saved profile, active profile
or Windows default output is touched. The screen then waits ~2.5 s and runs a
Quick scan, so the live-negotiated codec/preset is recorded Negotiated (green).

Still to do (fold into Stage 3's sweep, where comparing target vs result is the
core loop): record an explicit **Failed** when a forced leaf does not come up as
its target (today it just stays Declared/grey); the mic axis (Stage 5); forcing
voice codecs (Stage 6, no force path yet — voice leaves select but Test is a
no-op for them).

### Stage 3 status (2026-12-26)

Done: **auto sweep from a branch.** Right-click any branch → "Sweep this branch"
walks every forceable leaf below it in tree order (honouring the Declared / All
filter, skipping voice codecs), forcing each like Test selected — force, wait
~2.5 s to negotiate, Quick scan to record, refresh the tree — and shows a
progress line (`Sweeping <branch> — <leaf> (i / n)`) with a **Stop sweep** button
that ends it after the current leaf. The branch menu also has Expand / Collapse.
State lives in `CodecTest::sweep: Option<Sweep>`; the loop is one spawned task
that checks an `Arc<AtomicBool>` stop flag between leaves. `busy` is held for the
whole sweep, and `test_leaf` / `mark` / `play` now bail while busy or sweeping, so
nothing re-enters mid-sweep. The tone (if it was on) is off during the sweep and
resumed at the end.

**GMAP recording & readiness (2026-12-26).** Two fixes after a sweep missed
working game presets:
- The live-negotiated scan recorded every LE preset into the `game=false` cell,
  so a GMAP preset (which carries a `_gr`/`_gs` class and *does* stream when
  forced — `PresetConfig::is_game`) lit nothing: its result hid in an unseen media
  cell. It now derives `game` from the `_gr`/`_gs` suffix and records the game
  cell. (The mic/source side is still not reported here — Stage 5.)
- `force_streaming` returned the instant the state flipped to `Streaming`, which
  could beat the negotiated codec/preset being reported, so the scan right after
  saw an empty preset and skipped the leaf. It now waits for `ForceProgress::Up`
  = streaming *and* codec/preset reported, before recording.
- The real reason GMAP still did not record: a GMAP stream takes ~5 s to
  negotiate (BNC500 log), longer than the old 4.5 s wait, so the attempt timed
  out and **re-forced**, which *restarts* the ~5 s negotiation — so it never fit
  the window and never streamed long enough to record (the store had zero
  `_gr`/`_gs` cells). Fixed by making the wait generous (`FORCE_WAIT` 9 s) and
  retrying only on a genuine refusal (`Error`/`Idle`); a still-negotiating
  timeout now gives up instead of restarting, since a retry cannot help it.

**Force retries.** Both the sweep and single Test now go through
`force_streaming`, which forces a leaf and polls the live stream state, and if it
does not reach `Streaming` (ends in `Error`/`Idle`, or never comes up within
`FORCE_WAIT`) it pauses and re-forces, up to `FORCE_ATTEMPTS` (3) times — LE Audio
(CIS) regularly fails the first attempt and comes up on a retry, the same way a
manual connection does. It succeeds the instant the stream is `Streaming`, so
classic codecs (fast) are not slowed. Stop aborts between checks.

Still to do: a sweep records Negotiated when a forced leaf comes up, but still
leaves a non-negotiating leaf at its prior colour rather than writing an explicit
**Failed** (needs force to report the negotiation outcome back, not just a live
scan); the mic axis (Stage 5); voice codecs (Stage 6, no force path yet).

### UX round (2026-12-26)

- **Context menu & marks** — right-click a leaf for Run test / Start-Stop test
  sound / Mark works (Heard) / Mark doesn't work (Failed). Marks are an explicit
  override stored on the latest scan (`codec_test.mark`); `merge_scan` now raises
  (never replaces) verdicts, so a mark survives a re-scan.
- **Live indicator** — "Now streaming:" shows the codec/preset actually up, the
  source (test tone vs your audio) and "(test)" for a forced transient stream.
- **Preset characteristics** — each LC3 leaf shows `rate · frame · kbps`.
- **Scrollable tree frame** — the tree sits in its own bordered frame with a
  visible `vertical_scrollbar`, sized to fill down to near the window bottom
  (`viewport_size().height - 500`, floor 260), so a long catalogue scrolls inside
  it instead of pushing the scan log and controls off the page.
- **Tab state persists** — two layers: Developer keeps the `CodecTest` entity
  alive across Tools-tab switches (no drop/rebuild), and a process-global
  `SavedUi` (device, filter, collapsed branches, selection) restores the state
  when the screen is torn down and rebuilt (leaving Developer for Home and back).
  The marks live on disk in the store; `SavedUi` is only the view state.
- **Stereo explore tone** — the codec tester's test sound is a new opt-in tone
  (`audio_capture::set_test_tone_explore`, mirrors `set_quad`): stereo, stepping
  through a spread of frequencies, each segment panned at random to left / right
  / both, amplitude ≤ 0.5. `codec_test.signal` turns it on; the measurement tone
  and the receiver/emulator tests keep the steady deterministic 1/1.5 kHz pair
  (`measure.play` / `measure.set_signal` clear the flag).

### Log check — do the marks reflect real connections? (BNC600, 2026-12-26)

Verified against `core.log` AVDTP `SET_CONFIGURATION` accept/reject (classic) and
unicast `streaming` lines (LE), not the core's "chose" line (that is only the
codec the core *requested*, before the device answers):

- **Classic: every mark matches the device's real answer.** Accepted → marked
  works: aptX Adaptive, aptX HD, aptX, AAC, SBC XQ, SBC. Rejected → marked fails:
  LDAC, LHDC V5, Opus, aptX LL, FastStream, Opus 05, SSC. (All 13 forced codecs
  line up with their marks.)
- **LE sink presets: 27 of 28 marked-working presets really streamed.** The one
  exception, `48_2_gr`, was marked works but was never actually forced/tested in
  the log — an unverified mark.
- **LE mic (source) presets are NOT backed by a real mic stream.** The 6 mic
  marks reflect the sink preset of the same name; the source ASEs never left
  Idle because the force path streams the sink only (mic = Stage 5, not built).

## Out of scope tonight

Auracast (channel shift + BIS enumeration). Manual fingerprint labels (the model
carries the field; editing is a later feature).
