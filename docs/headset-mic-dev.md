---
title: Headset microphone (developer note)
layout: default
nav_exclude: true
english_only: true
---

# Headset microphone (developer note)

- **Status**: available to all users since `feat/headset-mic-for-all`. It
  used to require developer mode.
- **Verified on real hardware**:
  - classic HFP: mSBC and Auto on the UB500 + WH-1000XM4 (2026-11-08), and the
    microphone on a Qualcomm FastConnect 7800 (2026-12-20, #979)
  - Auto over six days on an ASUS USB-BT600 + OnePlus Bullets Wireless Z3 with
    3.1.9 (#1212)
  - on the same pair with a develop-v3.x build of 2026-12-29: CVSD, 70 minutes
    of mSBC in one go, and Auto after a link loss (#1212)
  - LE Audio: the microphone on several adapters (#498, #641, #686), and Auto on
    an MT7922 + WH-1000XM6 with 3.1.6 (2026-12-15, #674)
- See [Verified](#verified) and the
  [hardware checklist](#not-verified--hardware-checklist) for what still needs testing.

The feature was written in parallel parts. The first sections describe the
contract between the parts as the API stands now. [As
implemented](#as-implemented) covers what each part does beyond that
contract.

| Part | Area |
|------|------|
| W1 | Transport and HFP AG |
| W2 | voice-link |
| W3 | Classic session |
| W4 | LE Audio |
| W5 | UI and settings |
| W6 | Integration |

## What the feature is

"Headset mode" makes the headphones' microphone available to Windows. It also
sends the PC's audio to the headphones over the same voice link.

- **Classic devices (HFP)**:
  - The A2DP stream is suspended.
  - An HFP audio connection (eSCO/SCO) is opened on the existing service
    level connection, and both directions run over it.
  - The codec is negotiated: LC3-SWB (32 kHz), mSBC (16 kHz) or CVSD
    (8 kHz), in that preference order.
  - Playback is mono call quality while headset mode is on. This is inherent
    to HFP.
- **LE Audio devices**:
  - The unicast stream becomes bidirectional (a conversational
    configuration).
  - The sink ASEs keep playing LC3 at the media preset.
  - A source ASE sends the microphone to the PC on the same CIS (or on a
    separate CIS).
  - Playback quality does not change.

The microphone audio is **rendered** to a Windows output device the user
picks, such as a virtual audio cable (VB-CABLE). Applications record from the
cable's capture side:

```mermaid
flowchart LR
    hs["Headphones"] -->|"microphone"| core["KikuLink"]
    pc["PC audio"] --> core
    core -->|"playback"| hs
    core -->|"microphone"| cin["CABLE Input"]
    cin --> cout["CABLE Output"] --> app["Recording app"]
```

{: .note }
KikuLink does not use an audio driver of its own yet. Its
[virtual audio cable driver](virtual-audio-driver-dev) is not signed, so
rendering to another virtual cable is the only option for now.

## Settings and IPC (crate `ipc`, core `state.rs`, UI)

Per device, in `Profile` (`crates/platform/ipc/src/protocol.rs`), all with
`#[serde(default)]`:

| Field | Type | Meaning |
|---|---|---|
| `headset_mic` | `String` | Headset mode for this device: `"off"` (default), `"on"`, `"auto"` (see [Auto mode](#auto-mode)); anything else reads as off. |
| `mic_device_id` | `String` | Render endpoint id that receives the microphone. Empty = none chosen (headset mode stays off and the UI says so). |
| `mic_device_name` | `String` | Friendly name, for display when the device is missing. |
| `mic_muted` | `bool` | Muted from the chip: no voice link, as with `"off"`, but `headset_mic` is kept for unmuting (`Profile::headset_mic_mode` reads Off). Choosing a mode under Input Source (Audio Devices) unmutes. |
| `mic_default_input` | `bool` | The recording side of the microphone output is Windows' default input while the device is connected. On by default. |

### `VoiceStatus`

In `StreamStatus`: `voice: Option<VoiceStatus>`
(`#[serde(default)] #[ts(optional = nullable)]`), where

```rust
pub struct VoiceStatus {
    /// "cvsd" | "msbc" | "lc3_swb" | "lc3" | "le" (Game Mode's microphone)
    pub codec: String,
    /// "hfp" | "le"
    pub link: String,
    /// Sampling rate of the voice link in Hz (8000 / 16000 / 32000 / 48000 ...)
    pub rate: u32,
    /// Microphone output device in use (id), empty for a WAV file
    pub mic_device_id: String,
    /// LC3 frame duration of an LE Audio microphone in us (7500 / 10000);
    /// 0 for the classic call link
    pub frame_us: u32,
}
```

- `voice` is `Some` only while a voice link carries audio. Classic: the HFP
  audio connection is up and armed. LE: the microphone path runs.
- The core clears it on Idle / Error / Reconnecting, as it does the battery
  level.

### The mode in the core

- The core's `bt_host::HeadsetMic` carries the mode from that point on.
  It is re-exported as `kikulink_core::HeadsetMic`: `Off`, `On`, `Auto`,
  `parse(&str)`, `as_str()`, `is_on()`.
- The core's stored profile (`profiles.json`) keeps the string, and writes it
  only when it is not off.
- A `true` / `false` saved by the first development builds is read as on /
  off.
- The IPC value is normalized when saved: anything else is stored as off.

### When headset mode is in force

Headset mode is **in force** (`state.rs` `headset_mic_in_force`) when all of
these hold:

- the profile's mode is not off;
- the microphone is not muted (`mic_muted`);
- `mic_device_id` is not empty.

- `state.rs` `start_profile` then sets `StreamRequest::headset_mic` (the
  mode) / `mic_output = Some(mic_device_id)`.
- For an LE Audio entry, it sets the same in `LeRequest::headset_mic` /
  `mic_output` (`set_headset_mic`; never for a broadcast).
- LE Audio on On asks for the conversational configuration at every
  connect. Its sinks then take the microphone's preset (32_2_2 by default)
  for as long as the stream runs. An explicit preset and GMAP low latency
  keep theirs (issue #641).
- LE Audio on Auto starts in the media configuration and adds the
  microphone only while an app records ([Auto mode](#auto-mode)).
- The stack offers voice (`voice_wanted`) for On and Auto alike.

### Saving a change

A `profile.save` of the profile in use that changes only `headset_mic` /
`mic_device_*` takes one of these paths (`headset_change`):

| Path | When | What happens |
|------|------|--------------|
| `Unused` | The output changed while headset mode is off | The stream is left unchanged |
| `InPlace` | A classic stream is streaming | `Service::set_headset_mic(mode, mic_output) -> bool` (`VoiceChange { mode, mic_output }`). `false` restarts the profile, as any other change does: no classic stream is streaming, or the stack was started without voice and the mode turns on or to auto |
| `Restart` | LE Audio entries, or a stream still connecting | The stream restarts |

### Feedback loop check

- `mic_output_conflicts(source, mic_id, default_output_id) -> Option<&'static
  str>` (pure, `profiles.rs`) returns `"error.headset_mic_loop"` when the
  microphone's render endpoint is:
  - the captured virtual / output device, or
  - the default output while System Loopback is captured.
- `Profile::mic_device_conflicts` calls it with the profile's source.
- Both sessions call it through `voice::mic_conflict` with the source they
  actually capture.
- The app (`state.rs` `drop_mic_note`) removes a microphone note from the
  stream's message once the voice link opens or an in-place headset change is
  accepted. The notes are this one, `status.headset_mic_failed` and
  `status.headset_mic_output_failed`.
  - The app then restores the message the note replaced (a codec fallback
    reason).
  - The session reports the note again if the new output still fails.

### CLI

In `app/src/core/src/cli.rs`, "Headset microphone":

- **`--headset-mic [on|auto]`**: headset mode once streaming; without a
  value, on. In an `--le-audio` run: the conversational configuration.
- **`--mic-output <name|path.wav>`**: a render device by id or part of its
  friendly name, or a WAV file to write. Defaults to the Windows default
  output, on Linux to KikuLink's own microphone (below).
- **`--voice-codec <cvsd|msbc|lc3_swb>`** and **`--mic-rate <hz>`**: see
  [Choosing the microphone's codec](#choosing-the-microphones-codec-issue-86).
- **`--headset-mic-toggle <on_s>,<off_s>[,<on_s>,<off_s>...]`** (development /
  testing): turns headset mode on and off at those times (in seconds) during a
  classic stream, through `Service::set_headset_mic`. `Service::set_voice_offered` makes the
  stack offer voice from the start.

### Language keys

In all 12 language files. Hints stay under 120 characters.

| Key | Text |
|-----|------|
| `capture.input_source` | "Input Source" |
| `ui.mic_output` | "Microphone for apps" |
| `ui.headset_mic_quality` | The quality warning: "Playback quality may drop while the microphone is open." |
| `ui.headset_mic_no_output` | No output device chosen |
| `status.voice_codec` | "Voice: %s" |
| `codec.cvsd`, `codec.msbc`, `codec.lc3_swb` | Codec names ("lc3" shows as plain "LC3") |
| `error.headset_mic_loop` | The feedback-loop refusal, a status message |
| `status.headset_mic_failed`, `status.headset_mic_adapter_failed`, `status.headset_mic_system_driver`, `status.headset_mic_output_failed` | Why the microphone did not open: the headphones, the adapter, the system's driver (Linux) or the output |

## Choosing the microphone's codec (issue #86)

With Auto-select (`Settings.auto_codec`) off, the user chooses the
microphone's codec on the Codecs screen. With Auto-select on, the choice
stays in the profile but is not used (as with the A2DP codec).

Profile fields, both `#[serde(default)]` and written only when set:

| Field | Meaning |
|---|---|
| `voice_codec` | Classic devices: `"cvsd"`, `"msbc"`, `"lc3_swb"`; `""` = none chosen (Auto). The best call codec the voice link may use. |
| `mic_rate` | LE Audio: the sampling rate in Hz that older versions let the user choose. KikuLink still reads the value from old profiles, but no longer uses it (#739). The microphone preset (`le_mic_preset`) sets the rate now. |

### HFP

`Profile::voice_codec_in_force` -> `StreamRequest::voice_codec`.

- The session passes the codec to the stack once at startup
  (`HeadsetMode::offer_codecs` -> `BtHost::voice_codec(Some(hfp_id))`).
  `Voice::start` applies it again before each audio connection.
- `bt_host::voice::ag_codecs(max)` limits the AG's codecs to the chosen one
  and those below it. Ids are the quality order: LC3-SWB 3 > mSBC 2 > CVSD 1.
  They are set with `hfp_ag_init_codecs` through
  `kikulink_hfp_ag_set_codecs`.
- BTstack then suggests (+BCS) the best of these that the headphones listed,
  or CVSD if there is none. If the headphones lack a codec, the next lower
  one is used.
- A codec negotiated earlier on the same service level connection would be
  reused: `hfp_ag_setup_audio_connection` skips +BCS once
  `HFP_CODECS_EXCHANGED`. So the shim sets `HFP_CODECS_RECEIVED_LIST` on an
  idle connection to force a new negotiation.
- The SDP record keeps listing every codec.
- A stack without voice (battery only) is left unchanged.
- **Saving**: a save that changes only the call codec takes the in-place path
  of headset mode (`only_headset_mic_differs`,
  `Service::set_headset_mic(mode, output, voice_codec)`).
  - The session offers the new codecs, and closes any link that is up (or
    opening) with a different codec.
  - The next tick reopens the link; A2DP plays in between.
  - Turning Auto-select on or off does the same for the profile in use
    (`mic_choice_matters`).

### LE Audio

Two ways lead to the plan:

- **Profile**: `Profile::le_mic_preset` -> `LeRequest::preferred_mic_preset`,
  tried before the usual presets.
- **CLI**: `--mic-rate` -> `le_audio::plan::StreamRequest::source_rate`.

How the plan uses the rate:

- `plan_source` takes the first fitting source preset at that rate, or the
  first fitting preset at any rate if there is none (logged).
- `SourcePlan::rates` lists the rates of the fitting presets in the order
  they are tried (Auto's first). The session reports them as
  `StreamStatus.mic_rates` (`ServiceEvent::MicRates`).
- A change sets up the stream again (`HeadsetChange::Restart`).
- The microphone is always mono. With two earbuds, `Profile::le_mic_side`
  chooses the earbud.

### UI, CLI and emulator

- **UI** (`screens/codecs.rs`): the call codec cards are shown while the call
  link is open. They work like the A2DP cards:
  - with Auto-select off, the user picks one;
  - with Auto-select on, they offer to turn Auto-select off;
  - the card marked as chosen is the codec in use.
- **LE Audio in the UI**: in developer mode, the LC3 card's settings choose the
  microphone preset (`ui/codec_dev.rs`, `Profile::le_mic_preset`).
- **CLI**: `--voice-codec`, `--mic-rate`.
- **Emulator**:
  - `kikulink-emu-test voice/lc3swb-msbc`: the HF offers LC3-SWB, mSBC is chosen;
  - `kikulink-emu-test le-audio/mic-rate-16k`: 16 kHz chosen from 16 / 32 kHz.

## Auto mode

`"auto"` opens the microphone only while an application is recording from
the microphone output. Otherwise the stream plays at full quality: A2DP on
classic devices, the media configuration on LE Audio devices.

On a classic device:

```mermaid
stateDiagram-v2
    state "A2DP" as media
    state "Voice link" as voice
    state "Closed until recording stops" as hung
    state "Held off" as held
    [*] --> media
    media --> voice: an app records
    voice --> media: no recording<br>for 500 ms
    voice --> hung: headphones<br>hang up
    hung --> media: recording stopped
    media --> held: voice link<br>fails or is refused
    voice --> held: failure
    held --> media: mode or output<br>changed
```

- **What pairs**: `win_sys::audio_policy::capture_sessions_active(render_id)
  -> windows::core::Result<Option<bool>>`, through
  `audio_capture::mic_capture_active(id) -> Result<Option<bool>,
  CaptureError>` (which initialises COM itself).
  - First choice: the active capture endpoints in the microphone output's
    container (`PKEY_Device_ContainerId`, e.g. a USB headset's own
    microphone).
  - When there are none: those of the same adapter
    (`PKEY_DeviceInterface_FriendlyName`: "VB-Audio Virtual Cable" for both
    "CABLE Input" and "CABLE Output").
  - The null container `{00000000-0000-0000-ffff-ffffffffffff}` (internal and
    software devices share it) and an all-zero one match nothing. Otherwise
    every built-in microphone would pair with the cable.
  - `Some(true)`: an audio session on one of them is
    `AudioSessionStateActive` (an app has started capturing), excluding this
    process's own sessions and Windows' own (a session with no process, or
    one running from the Windows directory: "Listen to this device" through
    the audio service, the Sound settings' input meter).
  - `None`: no capture endpoint pairs. Logged once as a warning and treated
    as nobody recording.
  - An error (the output is gone) is also treated as nobody recording and
    logged once.
- **Who records**: when Auto turns on, the log names each recording session's
  executable (file name only) and capture endpoint
  (`audio_capture::mic_recorders` over
  `audio_policy::capture_session_recorders`). Windows' own sessions are not
  counted (see `audio_policy::session_counts`: no process, or an image under
  `%SystemRoot%`), so "Listen to this device" and the Sound settings' input
  meter no longer keep the voice link up. Other applications that keep the
  capture open without using it (a muted call, a browser tab, OBS listening
  to the cable) still count unless listed in the profile's ignore list
  (`mic_auto_ignore`): those sessions are left out at the same place
  (`session_counts` by executable file name), in the watcher and the poll
  alike, on classic and LE Audio. The list is edited under Input Source
  (shown in Auto), normalized on save (`normalized_mic_auto_ignore`), and
  a save that changes only it takes the headset mode's in-place path: the
  watcher is started anew with it (the agent's watch was opened with the
  old list), while a link already up stays up until nobody not ignored
  has recorded for `AUTO_IDLE`. The "who records" log line is not
  filtered: it names every recording application, ignored ones included.
- **The watcher** (`voice.rs` `Watcher`, the default): a dedicated thread
  checks every 50 ms (`AUTO_WATCH_EVERY`) through
  `audio_policy::CaptureSessions`.
  - The paired capture endpoints and their session managers are looked up
    once, so a check takes ~0.5 ms instead of ~1.2 ms.
  - It applies the hysteresis below and wakes the session on each change.
  - On hardware (XM4, 5 cycles), Auto detected a recording 52-76 ms after it
    started (150-190 ms with the tick).
  - On Linux, the watcher asks KikuLink's own microphone, which PipeWire
    tells of each change (see `mic_output` below).
- **The poll** (Windows and macOS; Developer > Stream > Codec settings > Microphone "Auto: look for
  recording apps only every 200 ms", `DevOverrides::auto_mic_tick_poll`):
  checks on every session tick (200 ms), with a full look-up each time, as
  KikuLink did before the watcher. `AUTO_POLL` (150 ms) is the shortest time
  between two checks.
  - Windows reports a recording's start and end immediately (measured with
    the `watch_capture` win-sys example). So the only delay comes from the
    check and the hysteresis below.
  - The output is resolved once per mode or output change, not on every poll.
- A WAV `mic_output` always counts as being recorded (the CLI's test path).
- **Hysteresis**: the first poll that sees a recording turns the voice link
  on. The stream returns to A2DP only after the polls have seen no recording
  for 500 ms (`AUTO_IDLE`).
  - The pause keeps the link from bouncing when an app reopens the device.
  - The pause was 2 s, then 1 s, until issue #86 asked for switching back to
    be as fast as switching to the microphone.
  - When Auto closes the link, the status returns to plain Streaming (no
    message). `StreamStatus.voice` is None while Auto is idle.
- **A slow stream after a voice link** (`bt_host::esco_watch`): the bit rate
  is lowered (`StreamStatus.slow_link`, the warning under the codec).
  - It stays lowered until the next voice link, or until the user changes
    another stream setting.
  - KikuLink no longer retries the full bit rate on a timer, or opens its
    own voice link to fix it.
- **Another output or mode while a voice link is up**: the link is not closed
  and opened again. What Auto saw carries over to the new watcher
  (`AutoWatch::retarget`), which keeps it on until nobody has recorded from
  the new output for `AUTO_IDLE`. With no link up, the new watcher decides
  afresh.
- **`held_off`** (after a failure or a refusal) is cleared only by a mode or
  output change, not by Auto switching on and off.
- **Hanging up**: if the headphones hang up in Auto, the link stays closed
  until recording stops. The next recording then reopens it. In On, the
  audio connection is asked for again after a pause (`reopen_delay`: 2 s,
  doubling per close in a row up to 30 s; an established link resets it),
  so a drop mid-call does not leave the microphone off until the next
  request.
- **A capture side that appears later**: Auto's watcher asks again every
  10 s until it can watch, and the session agent opens a watch's capture
  sessions again every 15 s, so a virtual cable installed after Auto
  started is used without a mode change.
- **LE Audio** (`le_stream.rs`, issue #86): the same `AutoWatch` (the
  watcher thread or the poll) runs on the LE session's tick.
  - `stream_request` asks for the conversational configuration only for
    On. Auto connects without the microphone (`mic_live` false).
  - A recording seen: the stream is set up again with the microphone on
    the same links (`stream_to`, the path of a stalled CIS). The ASEs are
    released and configured again; the sound pauses for that time.
  - No recording for `LE_AUTO_IDLE` (3 s, on top of `AUTO_IDLE`): set up
    again without it. Longer than classic because every switch is a gap
    in the sound.
  - No switch while a set member is looked for, rejoins, or the stream is
    lost or being rebuilt. A reconnect uses the current state (with the
    microphone while an app records).
  - The earbuds refuse the stream with the microphone: the existing
    fallback plays on without it (`mic_refused`, "status.headset_mic_failed"),
    and Auto stops asking for the rest of the session. No set-up loop.
  - The `mic_conflict` check runs once at the start, as for On: an output
    that feeds the stream leaves the microphone off.
  - A profile on Auto that gets a cable keeps Auto (`give_mic`); before,
    an LE Audio profile went Off so the microphone would not open by itself.
  - Unit-tested: `auto_adds_the_microphone_at_once_and_removes_it_after_a_pause`.
    On hardware (2026-12-15, 3.1.6, MT7922 + WH-1000XM6, #674), Auto started
    the 32 kHz microphone when an app recorded, and returned to 48 kHz stereo
    after the recording.
- **The emulator** cannot test the detection: there are no Windows capture
  sessions there.
  - `kikulink-emu-test voice/cvsd-auto` runs `--headset-mic auto` with a WAV
    output. It checks Auto's "an application records" log line in addition
    to the cvsd checks.
  - The pairing rule and the hysteresis are unit-tested
    (`capture_endpoints_pair_by_container_then_adapter`,
    `auto_turns_on_at_once_and_off_after_half_a_second_idle`).
  - The ignored `win-sys` test `print_capture_sessions` prints each output's
    pairing and result on a real PC. Record "CABLE Output" to see
    `Some(true)`.

## Voice audio plumbing (crates `crates/profiles/voice-link` and `crates/audio/audio-render`)

- `#![forbid(unsafe_code)]` in both.
- The renderers, the WAV writer, the tap and `VoiceFeed` (which follows the other
  side's clock) are in `audio-render`, and the processing is in `dsp`
  (`mic_live`). voice-link re-exports most of them, so the `voice_link::` paths
  below still work.
- voice-link's dependencies: `audio-capture` (for `Format`, `Sink`),
  `audio-render`, `dsp`, `tracing`, `sbc-voice-sys` / `lc3-sys`
  (codecs), `thiserror`.
- audio-render's dependencies: `wasapi`, `win-sys` (COM apartment, MMCSS),
  `test-signal`, `resample`, `rtrb`, `tracing`, `thiserror`; on macOS `cpal`; on
  Linux `pipewire` and `audio-devices`.
- `voice_link` is in `OWN_TARGETS` in `app/src/core/src/logging.rs`.
  audio-render logs under voice-link's targets (`voice_link::render`,
  `voice_link::wav`, `voice_link::signal_out`).

```rust
/// PCM going to the Windows render endpoint (the headset microphone).
pub struct Renderer { .. }
impl Renderer {
    /// Opens the render endpoint `device_id` ("" = the default output;
    /// WASAPI shared, event-driven, autoconvert on, MMCSS "Audio" thread
    /// "voice-render"), consuming mono i16 at `rate` Hz. Silence until
    /// `prefill_ms` is queued and on underrun; drift control (below).
    pub fn open(device_id: &str, rate: u32, prefill_ms: u32) -> Result<Renderer, RenderError>;
    /// The producer side: lock-free, callable from the BTstack or decode
    /// thread. The first call hands out the queue's producer; a later one
    /// is detached and only counts its pushes as overflow.
    pub fn producer(&self) -> PcmProducer;
    pub fn stats(&self) -> RenderStats;
    pub fn ended(&self) -> bool;              // device removed or failed
    pub fn end_error(&self) -> Option<&str>;
}
pub struct PcmProducer { .. }
impl PcmProducer { pub fn push(&mut self, mono_i16: &[i16]) -> usize /* frames accepted */; }
/// The same queue without a device (tests, tools)
pub fn pcm_channel(capacity: usize) -> (PcmProducer, PcmConsumer);
/// The microphone into a mono 16-bit WAV file ("voice-wav" writer thread)
pub struct WavSink { .. }
impl WavSink {
    pub fn create(path: &Path, rate: u32) -> io::Result<WavSink>;
    pub fn producer(&mut self) -> Option<PcmProducer>; // once
}

/// Capture -> mono i16 at a fixed rate, for the uplink (audio_capture::Sink;
/// the capture is opened at `preferred_rate = rate`, a windowed-sinc
/// resampler covers a capture that still differs)
pub struct UplinkSink { .. }
impl UplinkSink { pub fn new(rate: u32, capacity_ms: u32) -> (UplinkSink, UplinkConsumer); }
impl UplinkConsumer {
    /// Fills `out` with mono samples, or zeros where the queue is short.
    /// Never blocks.
    pub fn pop(&mut self, out: &mut [i16]);
}

/// HFP voice codecs over SCO payloads
pub enum VoiceCodec { Cvsd, Msbc, Lc3Swb } // rate(), from_hfp_id(), hfp_id(), name()
pub struct VoiceEncoder { .. } // new(codec), fill(&mut UplinkConsumer, &mut [u8]), stats()
pub struct VoiceDecoder { .. } // new(codec), decode(payload, status, &mut PcmProducer), stats()
```

### Codecs

The codec primitives come from `sbc-voice-sys` (`sbc_voice_sys::voice`, C glue in
`csrc/voice_codecs.c`), except LC3-SWB.

| Codec | Primitives | Encoder output |
|-------|------------|----------------|
| CVSD | `CvsdPlc` (`btstack_cvsd_plc`, in pieces of at most 60 samples) | 16-bit LE PCM |
| mSBC | `MsbcEncoder` / `MsbcDecoder`: the Bluedroid SBC encoder / decoder through BTstack's instance API, mSBC mode. The decoder does H2 sync and `btstack_sbc_plc` itself | H2 header + 57-byte frame + 1 padding byte per 120 samples |
| LC3-SWB | `lc3_sys::{Lc3Encoder, Lc3Decoder}` (32 kHz, 7.5 ms, 58 octets), with H2 framing / sync in Rust (`voice_link::h2`) | H2 header + 58-byte frame per 240 samples |

- The Bluedroid encoder is always compiled. Feature `sbc-reference` adds only
  `csrc/sbc_reference.c`.
- Any packet status flag other than 0 is concealed.

## Microphone output, shared by both paths (core `voice.rs`)

```rust
pub enum MicTarget { Device { id: String, name: String }, Wav(PathBuf) }
impl MicTarget {
    pub fn device_id(&self) -> &str;     // "" for a file
    pub fn nth(&self, n: u32) -> MicTarget; // x.wav, x-2.wav, ... for later LE streams
}
/// id, friendly-name part, ".wav" path; None / "": own_microphone(), else
/// the default output.
/// None when there is no output device at all.
pub fn resolve_mic_output(spec: Option<&str>) -> Option<MicTarget>;
/// Linux: the input device KikuLink makes; None elsewhere
pub fn own_microphone() -> Option<MicTarget>;
/// profiles::mic_output_conflicts against the default output now
pub fn mic_conflict(target: &MicTarget, source: &SourceRequest) -> Option<&'static str>;
pub enum MicOutput { Device(Renderer), Wav(WavSink) }
impl MicOutput {
    /// Renderer at `rate`, prefill 40 ms (30 ms with the shorter buffer), or the WavSink
    pub(crate) fn open(target: &MicTarget, rate: u32, buffer: CallBuffer) -> Result<MicOutput, String>;
    pub fn producer(&mut self) -> Option<PcmProducer>;
    pub fn ended(&self) -> Option<String>;
}
```

- **Classic session**: opens the output at the HFP codec's rate once the audio
  connection is up.
- **LE session**: opens it at the microphone's LC3 rate when the stream starts
  (`le_stream::LeMicPath`). The le-decode thread's `PcmOut` is a small adapter
  around the `PcmProducer`.
- **On Linux**, the default output is the PipeWire input device
  `kikulink-microphone` ("KikuLink Microphone"), `audio_devices::OwnMicrophone`.
  - It is its own recording side (`paired_capture_device`), so the default input
    switch works. The switch may come before the device exists: PipeWire keeps
    the choice, and the device takes over once it is there.
  - It is not in the list of input devices that KikuLink can send.
  - The device exists as long as anything holds it: Auto's watcher for the
    whole stream, and the open voice link. An app can therefore choose it
    before the headphones' microphone is on. It stays the same device when the
    voice link opens and closes, so the app keeps recording, with silence in
    between.
  - An app records when a stream linked to the device is in PipeWire's state
    "running". Level meters (`stream.monitor`, `resample.peaks`), such as the
    one in a desktop's sound settings, do not count.
  - `session-host` (`portable/own_microphone.rs`) plays the voice to the
    device through audio-render's `VoiceFeed`, which output devices use too
    (see **Following the other side's clock** under **voice-link** below). After a
    restart of PipeWire, the watcher adds the device again.

## SCO transport (crates `hci-transport`, `win-sys`, `btstack-sys`)

`btstack_config.h` has `ENABLE_SCO_OVER_HCI`, `ENABLE_HFP_WIDE_BAND_SPEECH`,
`ENABLE_HFP_SUPER_WIDE_BAND_SPEECH`.

{: .warning }
`ENABLE_SCO_OVER_HCI` is not harmless. BTstack has no run-time switch for
the commands it adds to HCI init.

With `ENABLE_SCO_OVER_HCI`, BTstack's HCI init sends:

- Write Synchronous Flow Control Enable and Write Default Erroneous Data
  Reporting, to every controller that lists them (hci.c, the init step
  `HCI_INIT_WRITE_SYNCHRONOUS_FLOW_CONTROL_ENABLE` and the one after it);
- BCM Write SCO PCM Int (SCO routed over HCI), to Broadcom controllers.

### SCO hidden

**SCO hidden** (`btstack-sys/src/transport.rs`) is the default for every run.

- The transport clears those two supported-commands bits (octet 10 bit 4,
  octet 18 bit 3) in the controller's Read Local Supported Commands answer,
  before BTstack sees it. LE hidden does the same for LE.
- So a stack without voice initializes exactly as it did before this
  feature.
- `Stack::set_sco_hidden(false)` (bt-host, before HCI init, when
  `HostConfig::voice`) reveals them.
- extern/btstack is not patched.
- The Broadcom command depends only on the manufacturer and is still sent
  (see the hardware checklist).

### `HciBackend`

`HciBackend` (`bt-hci/src/lib.rs`):

```rust
/// BTstack's set_sco_config: voice setting and number of SCO connections.
/// The USB backend starts/stops the isochronous pipes here.
fn set_sco_config(&mut self, voice_setting: u16, connections: u8) {}
/// An "H2" (USB isochronous) transport: BTstack then sizes SCO payloads to
/// 3 ms of audio and uses the transport's HCI_EVENT_SCO_CAN_SEND_NOW.
fn is_h2(&self) -> bool { false }
/// SCO data can flow now (USB: interface 1 claimed and its pipes run);
/// read when an audio connection comes up, after set_sco_config
fn sco_ready(&self) -> bool { true }
/// Whether SCO data can go this way at all, whatever the adapter has
fn carries_sco(&self) -> bool { true }
```

`TransportSource::carries_sco` answers the same before anything is opened:
false for a controller of the Linux kernel's driver, the shared radio and a
USB link without isochronous transfers.

- USB is an H2 transport **only when the stack offers voice**:
  `UsbTransport::with_sco(HostConfig::voice)` (bt-host `backend()`).
- Without voice, interface 1 is not claimed and the backend is a plain async
  one, as before this feature.
- `Stack::transport_is_h2()` and `Stack::sco_ready()` expose both values to
  bt-host.

### shim.c and the Rust API

- shim.c keeps `transport_sync` / `transport_async` for non-H2 backends. It
  adds `transport_h2` (`"H2_KIKULINK"`), chosen by `is_h2()` at install.
- Before any SCO can-send request, shim.c registers a SCO packet handler that
  forwards to Rust as `SOURCE_SCO`.
- The TCP backend carries packet type 3 both ways.
- Rust API (`btstack-sys/src/stack.rs`):
  - `hfp_ag_init(voice)`: voice = codec negotiation, eSCO S4; false = the
    battery-only AG;
  - `sco_send`, `sco_request_can_send_now`, `sco_packet_length`,
    `hfp_ag_audio_connect`, `hfp_ag_audio_release`.
- `sco_send` copies into HCI's outgoing buffer. Call it only on
  `HCI_EVENT_SCO_CAN_SEND_NOW`.
- The voice AG's SDP record gets its wide band speech / LC3-SWB bits, even
  though `hfp_ag_create_sdp_record_with_codecs` tests the HF's codec
  negotiation bit (7) instead of the AG's (9). shim.c adds bit 7 only to the
  features it passes to the record builder.

### KikuLink's own stack (`bt-stack/src/sco.rs`)

`bt-stack` uses the same `HciBackend` contract. `bt-engine` is told one of
three paths (`ScoPath`):

- **Buffers** (TCP): packets of up to 60 bytes, paced by the controller's
  Number Of Completed Packets.
- **Isochronous** (`is_h2()`): packets of 3 ms, 48 bytes for CVSD and 24 for
  mSBC / LC3-SWB. The transport sets the pace, so Write Synchronous Flow
  Control Enable is not sent.
- **None** (`carries_sco()` is false): `voice_check` answers
  `Refused(NO_SCO_PATH)`.

On an isochronous path:

- Each AudioUp calls `set_sco_config(voice setting, 1)` and then reads
  `sco_ready()`. If that is false, the audio connection is closed and the
  core gets `Failed { status: NO_SCO_PATH }`. The same happens when the pipes
  stop during a call. Every end calls `set_sco_config(_, 0)`.
- A voice packet goes out whenever `can_send(HCI_SCO_DATA_PACKET)` allows it,
  even while a command or ACL packet is on its way. The order is commands,
  voice, ACL data.
- One turn of the stack thread sends at most 4 voice packets, and takes the
  waiting messages of the voice link together. On a PC that is too busy, voice
  then loses packets, but nothing else is held up.
- The voice setting of mSBC and LC3-SWB is 0x0043 (8-bit), which selects
  alternate setting 1.
- The audio connection is requested once the controller has sent the `OK` to
  `AT+BCS` (or after 200 ms), because a command overtakes ACL data.
- If no link comes up for mSBC or LC3-SWB, CVSD is negotiated next.

Broadcom controllers send voice to their PCM pins by default. When voice goes
over USB, `prepare_broadcom` (`bt-stack-host/src/lib.rs`) therefore sends
Write SCO PCM Int once per start, right after HCI init. The bytes are in
`bt-chips/src/broadcom_voice.rs`. This has not been tested on real hardware yet.

Tests: `bt-stack-host/src/tests/voice.rs` runs whole calls, also over
`UsbTransport` on its in-memory adapter. The `usb` suite of
[`kikulink-emu-test`](emu-test-dev.md#linux-own-bluetooth) runs four of the
voice cases over usbfs on Linux.

## HFP audio (crate `bt-host`)

`HostConfig::voice` offers codec negotiation, mSBC, LC3-SWB and eSCO S4 in the
HFP AG; off = the battery-only AG.

- `Service::host_config` sets it when the starting classic request is in
  headset mode, after `set_headset_mic(true, ..)`, or with
  `set_voice_offered`.
- `ensure_host` restarts a running stack without voice when voice is wanted.

```rust
pub enum VoiceEvent {
    Established { codec: u8, sco_handle: u16, rx_len: u16, tx_len: u16 },
    Released,
    Failed { status: u8 },
}
impl BtHost {
    pub fn voice_start(&self, tx: Box<dyn VoiceTx>, rx: Box<dyn VoiceRx>) -> Result<(), HostError>;
    pub fn voice_stop(&self) -> Result<(), HostError>;
    pub fn voice_enabled(&self) -> bool;
    /// What voice_start would answer, opening nothing
    pub fn voice_check(&self) -> Result<(), HostError>;
    /// An audio connection the headphones opened gets tx / rx
    pub fn voice_attach(&self, tx: Box<dyn VoiceTx>, rx: Box<dyn VoiceRx>) -> Result<(), HostError>;
}
pub trait VoiceTx: Send { fn fill(&mut self, out: &mut [u8]); }
pub trait VoiceRx: Send { fn packet(&mut self, payload: &[u8], status: u8); }
pub enum HostError { NotEnabled, NotConnected, Busy, Settling, Refused(u8), NoAnswer }
```

`voice_start` fails with:

| Error | When |
|-------|------|
| `NotConnected` | Until the service level connection is up (callers retry) |
| `NotEnabled` | Without `HostConfig::voice` |
| `Busy` | While the headphones' own audio connection is open |
| `Settling` | While the service level connection is too new, or the headphones are still sending commands (callers retry) |
| `Refused(0xFF)` (`NO_SCO_PATH`) | The controller cannot carry SCO over the transport (see [below](#the-sco-path-is-checked-before-btstack-sizes-a-packet)) |

- `VoiceTx::fill` gets `sco_packet_length - 3` bytes on every SCO
  can-send-now (TCP / emulator: 60; USB H2: 48 / 24).
- `VoiceRx::packet` gets every received payload.
- `Released` comes once, after whichever comes first:
  - `voice_stop`;
  - a release by the headphones;
  - the SCO link's HCI Disconnection Complete;
  - the service level connection going down.

### Frames start on a frame boundary of the link (#86)

**The problem**: over USB, a transparent SCO packet carries 24 bytes, while an
mSBC / LC3-SWB frame is 60. The session arms the encoder a few packets after
the link is up. So the first frame used to start 0, 12, 24, 36 or 48 bytes
into a frame, at a different offset on every link.

**The fix**: `ShellTx` (core `voice.rs`) counts the bytes sent since the
link's first one. It sends zeros up to the next multiple of 60 before the
encoder's first byte. It does so again after zeros for a busy slot, or after
a packet that was not sent (`VoiceTx::unsent`).

- The link's last log line reports:
  - the stream offset when the frames started;
  - how often they were realigned to a boundary;
  - how many packets of zeros were sent while the slot was busy.
- "SCO link: ..." has the interval and retransmission window of Synchronous
  Connection Complete.
- The emulator sends 60 bytes per packet, so its frames always start on a
  boundary. A unit test covers the 24-byte case.

### The SCO path is checked before BTstack sizes a packet

**Why**: on an H2 transport, `hci_get_sco_packet_length_for_connection`
asserts that the controller's SCO data packet length holds 3 ms of audio.
That is 24 samples × 2 bytes for 16-bit CVSD = 48, and 24 for transparent
mSBC / LC3-SWB. `HAVE_ASSERT` aborts the process.

**How**: bt-host reads the length from the Read Buffer Size answer
(`btstack_sys::events::read_buffer_size`, seen by `HostApp::handle_hci`
during HCI init; the emulator reports 60 × 8). `voice::sco_fits(h2, codec,
len)` decides:

- **`voice_start` / `voice_check`**: `Refused(NO_SCO_PATH)` on H2 when no
  codec fits (length below 24, 0, or Read Buffer Size not seen). HeadsetMode
  gives up with `status.headset_mic_failed`.
- **Our own `Established`**: when the negotiated codec does not fit, or
  `sco_ready()` is false (the pipes did not start):
  - the audio connection is released;
  - `Failed { status: NO_SCO_PATH }` is sent;
  - `sco_packet_length` and `sco_send` are never called for it.
- **The headphones' own `Established`**: reported as before but marked
  unusable. Nothing is sent, and `voice_attach` answers `Refused`.
- **Ten failed `sco_send`s in a row** (or a packet length of 3 or less):
  `Failed { status }` once, and no more can-send-now requests. The caller
  closes the link (HeadsetMode: back to A2DP).
- **A `voice_stop` whose release BTstack refuses** (status != 0): no RELEASED
  would follow, so the state is cleared and `Released` is sent immediately.
  The same applies to the release triggered by the A2DP signaling release.

The USB SCO thread may stop later (unplug, I/O errors). It marks the
transport broken on every way out that was not asked for (a read that
cannot be submitted, the adapter gone), as it does after 50 failed reads
or writes in a row; and a watchdog timer on the stack thread checks that
flag every second while a voice link is up, giving the link up with the
same `Failed` a failing send gives. Without the timer a stopped thread
issued no token for the broken check in `send` to run on, and the link
stayed silent until it was switched off or the whole adapter failed.

## LE Audio source ASEs (crates `le-audio`, `bt-host/src/le`, `pipeline`, core `le_stream.rs`)

- **Reading the device**: `read_device` reads Source PAC and Source Audio
  Locations, and subscribes to source ASE notifications
  (`LeDevice::source_pacs`, `source_locations`).
- **The plan**: `plan::StreamRequest::conversational` adds a source direction
  to the plan.
  - On the first sink CIS of each device: `CisPlan::source_ase:
    Option<SourceDir { ase_id, channels, allocation, octets }>`.
  - A set member with source ASEs only gets a source-only CIS.
  - `StreamPlan::source: Option<SourcePlan>`.
  - `source_note` says why a requested microphone is missing; the stream then
    plays without it.
- **Source presets**: `32_2_1, 32_1_1, 24_2_1, 24_1_1, 16_2_1, 16_1_1`, those
  with the sink preset's frame duration first.
  - With a high-reliability sink preset (`48_6_2` etc.), the `_2` twin with
    the same rate and octets (`32_2_2`) is used, so the CIG keeps a single
    latency class. A 10 ms microphone made the controller pick a 10 ms ISO
    interval, and EarFun refused the second CIS (#86).
  - GMAP (UGTs with the Source feature) puts `32_1_gs, 32_2_gs, 48_1_gs,
    48_2_gs` first.
- **Contexts**: Conversational (GMAP: Game + Conversational) on the source
  ASEs, and alongside Media on the sink ASEs where available.
- **CIG**: `max_sdu_p_to_c`, `rtn_p_to_c`, `phy_p_to_c`, the P->C SDU
  interval.
  - Both directions ask for the larger of the two presets' max transport
    latency. Each is still capped by its ASEs' preference.
  - Why: with 95 ms for `32_2_2` next to 100 ms for `48_6_2`, a MediaTek
    MT7925 switched from the 30 ms ISO interval it uses for media (98 ms
    transport latency) to 10 ms, and EarFun earbuds refused the second CIS
    (#86).
- **Retry**: if a stream with the microphone fails, it is set up again
  without the microphone on a new link (`le_stream.rs`). On the same link,
  the EarFun earbuds left ASE 2 in Enabling after refusing the CIS.
- **ASE states**: source ASEs go through Config Codec / QoS / Enable. The
  client writes Receiver Start Ready once all CIS are up, and Receiver Stop
  Ready on Disable. `IsoSender` gets only CIS with a C->P direction.
- **Receive**: `LeCore::on_iso` routes HCI ISO data packets to `IsoRx` (a
  ring producer, `le/iso_recv.rs`). `LeStreamStarted::rx:
  Option<LeRxHandle>` holds the consumer, the streams and the LC3 parameters.
- **Decode**: `pipeline::le_rx` ("le-decode" thread):
  - per source CIS, a sequence-number jitter buffer (prefill two SDU
    intervals);
  - one LC3 decoder per channel, with PLC;
  - a mono mix, one frame per call into a `PcmOut`: the streams are
    aligned by mix slot (each stream's frames carry the slot they belong
    to; a stream that (re)starts joins the mix's current slot, and frames
    of slots that already went out alone are dropped), so two earbud
    microphones stay in step after lost packets;
  - data-driven: it has no clock.
- **TMAS / GMAS**: TMAS always claims Call Gateway + UMS (0x0005), and GMAS
  UGG Features 0x07 (static GATT values).

## As implemented

### USB SCO (W1)

`UsbTransport` is an H2 transport and ports BTstack's
`platform/windows/hci_transport_h2_winusb.c`. It has run on real adapters since
2026-11-08 (see [Verified](#verified)).

- **Interface 1** is claimed through nusb at open. nusb is vendored as 0.2.8
  plus `Interface::winusb_handle()` (see `crates/vendored/nusb/SOURCE.txt`),
  wired by `[patch.crates-io]`.
- **Alternate settings**: `set_sco_config` selects alternate setting 1/2/3
  (8-bit voice) or 2/4/5 (16-bit) for one to three links. It then starts a
  `usb-sco` thread.
- **The `usb-sco` thread**:
  - keeps 8 isochronous reads of 3 ms in flight (`WinUsb_ReadIsochPipeAsap`,
    continuing the stream);
  - reassembles the IN byte stream into SCO packets;
  - sends each outgoing SCO packet as one `WinUsb_WriteIsochPipeAsap`, up to
    20 queued or in flight (60 ms);
  - issues `HCI_EVENT_SCO_CAN_SEND_NOW` while there is room;
  - stops with no link left, and alternate setting 0 is selected;
  - marks the transport broken when it stops unasked (a read that
    cannot be submitted, the adapter gone) and after 50 failed reads
    or writes in a row; bt-host's once-a-second watchdog timer then
    gives the voice link up, token or no token (see
    [HFP audio](#hfp-audio-crate-bt-host)).
- **WinUSB calls** are in `win-sys/src/usb_isoch.rs`. Their OVERLAPPEDs set
  the low bit of `hEvent`, so nusb's completion port never sees them.
- **Only a stack with voice** gets an H2 USB transport (`with_sco`; `is_h2`
  is read at install, before open) and claims interface 1.
- **Without a claimable interface 1**:
  - SCO is refused (`can_send`) and dropped (`send`, still reported as sent
    so BTstack's buffer is freed);
  - `sco_ready()` is false, so bt-host gives up the audio connection at
    Established instead of letting it stall without send tokens.
- **Linux and macOS** (`usb_link/nusb_isoch.rs`): the same thread and rules,
  with the isochronous transfers of the vendored nusb (`nusb::isoch`).
- **macOS** (not tested with an adapter yet):
  - IOKit starts each transfer on a given bus frame. The first transfer is
    scheduled 4 frames ahead, or up to 32 if IOKit reports that 4 is too
    late. Each later transfer starts right after the previous one.
  - IOKit selects an alternate setting even when the bus lacks the bandwidth
    for it. The pipes of that setting then have a packet size of 0, and the
    transport does not start voice.
  - High speed adapters need a bInterval of 1. Apple does not document how
    packets map to microframes for other values, so the transport offers no
    voice on those adapters.
- **Packet counts**:
  - high speed adapters: one packet per 2^(bInterval-1) microframes, rounded
    to whole 1 ms frames (bInterval 1: 24 packets per 3 ms read);
  - full speed (most adapters): 3 packets per read;
  - unknown speed counts as full speed.

Unit tests: alternate setting choice, packet sizes, SCO reassembly (also
across failed isochronous packets), send token accounting, packet counts for
both speeds.

### voice-link (W2, W3, W6)

- **`Renderer` queue**: max(4 x prefill, 250 ms).
- **`RenderStats`**: `{ frames_written, silence_frames, underruns, overflow,
  dropped, duplicated, queued, ratio_ppm }` (frames = mono samples at the voice
  rate). `dropped` counts the frames that came too late to play. `duplicated`
  is always 0.
- **Following the other side's clock** (audio-render's `voice_feed.rs`, the same
  on every system). The PC, the headphones and the output device have separate
  clocks, so `VoiceFeed` adjusts the playback speed in both directions:
  - The voice plays up to 0.5 % faster or slower, through a band-limited
    resampler. Within that range, clock differences never drop or repeat a sample.
  - The speed control keeps the lowest queue level of each 200 ms at the
    prefill. It corrects small errors in a few seconds. Packets and device
    requests differ in length, so the queue level fluctuates and the speed never
    settles completely. With 7.5 ms packets and 10 ms requests, the speed varies
    by about 1400 ppm either side of the clock difference.
  - If the clocks differ by more than 0.5 %, the speed control cannot keep up.
    In a simulation at 16 kHz, a device whose clock is 1 % fast gets 11 gaps a
    minute (18 before 2026-12-31). If the device's clock is 1 % slow, the queue
    grows until `VoiceFeed` skips the backlog.
  - The delay now hardly depends on which clock is faster. In a simulation at 16
    kHz, the microphone's audio waits 36 ms if the device's clock is 300 ppm
    fast (22 ms before 2026-12-31) and 39 ms if it is 300 ppm slow (43 ms
    before). With clocks 300 ppm apart, the uplink takes 45 to 47 ms from
    capture to encoder (29 to 49 ms before). Depending on which clock is faster,
    that is up to 16 ms longer or 2 ms shorter than before.
  - The resampler adds 4.4 ms per direction at 8 kHz, and less at higher rates.
  - If the voice stops suddenly, `VoiceFeed` extends the last samples and fades
    them out over 5 ms, so the gap starts without a click.
  - Playback starts once a whole request is queued, even if a request is longer
    than the prefill.
  - If nobody reads for a while and the queue grows more than 60 ms past the
    prefill, `VoiceFeed` skips the backlog in one step, with a 5 ms crossfade.
    Noise suppression is slow, so only the last 40 ms of the skipped audio are
    processed.
  - During gaps, the microphone processing and the test tap receive silence if
    the voice plays to an output device. With KikuLink's own microphone on
    Linux, they receive no samples.
  - KikuLink's own cable can follow the headphones' clock as the uplink's
    source. The speed then changes only if the level is more than 10 ms off the
    prefill.
  - Until 2026-12-31, both directions dropped and repeated samples instead
    (`drift.rs`, which only the tests still use for comparison). Each of those
    steps was a click.
- **The prefills** are 40 ms for the microphone and 30 ms for the uplink. "Use a
  shorter buffer for calls" under Developer > Stream > Codec settings >
  Microphone (`DevOverrides::short_call_buffer`) shortens them to 30 ms and 25
  ms.
  - The option is read when a voice link comes up, or when an LE Audio stream with
    a microphone starts. A voice link keeps its buffer (`VoiceLink::buffer`) when
    the source or the output device changes during the call.
  - The prefill is always 40 ms (`OWN_CABLE_MS`) for audio that KikuLink writes
    straight into its own cable.
- **What the shorter buffer costs** has only been simulated, not measured on
  hardware:
  - Packets up to 15 ms late, clocks up to 2000 ppm apart
    (`packets_that_come_late_leave_no_gap`): no gaps with the default buffers.
    With the shorter buffer, the uplink can have up to two gaps in the first two
    seconds, and the microphone has none.
  - 0.5 % of the microphone's packets 30 ms late, the others up to 5 ms: the result
    depends on how much faster the output device's clock is than the headphones'.
    The table shows gaps per minute, averaged over 20 five-minute runs
    (`gaps_a_minute_with_packets_far_too_late`):

    | Output device's clock | Default, 40 ms | Shorter, 30 ms |
    | --- | --- | --- |
    | 4000 ppm slower | 0.0 | 0.7 |
    | 2000 ppm slower | 0.0 | 17.2 |
    | 300 ppm slower | 0.1 | 29.8 |
    | the same | 0.3 | 30.9 |
    | 300 ppm faster | 0.6 | 31.5 |
    | 2000 ppm faster | 5.4 | 35.9 |
    | 4000 ppm faster | 16.6 | 36.9 |

- **`UplinkConsumer`** sends zeros until the prefill is queued (at the start and
  after an underrun). `queued()`, `stats() -> UplinkStats`, `rate()`.
- **`voice_link::h2`**: `H2Framer`, `H2Sync` (a port of BTstack's
  `hfp_h2_sync`: bad or unsynchronised bytes come out as one `Bad` per 60).
- **Logs**: 10 s debug summaries "voice link: render ...", "voice link:
  uplink ...", "voice link: downlink ...".

### Headset mode in a classic session (W3; `crates/app/core/src/voice.rs`, `HeadsetMode`, driven from `stream.rs`)

#### Events

- The host-events thread queues `HostEvent::Voice` for the session
  (`Inner::take_voice_events`) and wakes its tick.
- `take_voice_change()` is polled like `take_source_change()`.
- The session emits `ServiceEvent::Voice(Option<ipc::VoiceStatus>)`.
  `on_service_event` sets `StreamStatus.voice` from it.

#### Switching on

On each tick while the link is healthy, until it works or KikuLink gives
up:

1. `host.voice_check()`:
   - NotConnected is retried for up to 20 s (the service level connection
     comes after A2DP);
   - Busy waits for the headphones' own Established;
   - anything else (NotEnabled, Refused: no SCO path) gives up with
     `status.headset_mic_failed`.
2. Resolve the output (a device enumeration, not on every tick of the wait).
3. Refuse with `error.headset_mic_loop` if `mic_conflict` reports a loop. This
   is a Streaming status message; the stream continues.
4. Stop the capture and the encode thread.
5. `host.stop_stream()` (AVDTP Suspend, link kept).
6. `host.voice_start(tx, rx)`.

#### Arming

- tx / rx are shells around `Arc<Mutex<Option<..>>>` slots. They send silence
  and drop packets until armed.
- On `Established{codec}`, the session thread:
  - opens the `MicOutput` at the codec rate;
  - opens a capture of the current source at `preferred_rate = codec rate`
    into an `UplinkSink` (200 ms);
  - installs encoder + uplink and decoder + producer under the lock.
- The BTstack thread only uses `try_lock`. Contention happens only while
  arming / disarming and costs one packet of silence.
- The armed path allocates nothing.

#### Switching off and failures

These end the voice link:

- Off;
- `Released`;
- `Failed`: before Established, bt-host has already closed the link; after
  Established, SCO stopped flowing (`voice_stop`);
- no Established within 10 s;
- the render device ending;
- an output that does not open.

The steps:

1. `voice_stop` (when asked for).
2. Disarm.
3. `host.start_stream()` + a fresh encoder and pipeline + the A2DP capture
   again (`A2dpSide::resume`, the steps a reconnect takes).

- If the resume fails, the session ends with its error.
- Failures report `status.headset_mic_failed` /
  `status.headset_mic_output_failed`, and keep headset mode off until the
  next change.
- **Released by the headphones while on**: back to A2DP. In Auto the
  request then waits until nobody records (above). In On the audio
  connection is asked for again after `reopen_delay` (2 s, doubling per
  close in a row up to 30 s, reset once the link is up again), so a headset
  that keeps hanging up is not reopened in a loop and a drop mid-call does
  not end the request.

#### An audio connection the headphones open

If the headphones open the audio connection themselves (a voice assistant or
call button) while headset mode is on (with no conflict), KikuLink takes it
over (`voice_attach`) and arms it. Otherwise the decision depends on the
stack:

- **Started with voice** (headset mode in force, `host.voice_enabled()`):
  `voice_stop` closes it, since nothing would use it.
- **Started without voice** (headset mode off, or muted): it is **left
  alone** and logged once per session ("no headset mode, left alone").
  - Before this branch, BTstack accepted such links and KikuLink ignored
    them.
  - Closing them would break the headphones' own button for every user.
  - Without voice the transport is not H2, so BTstack's SCO length assert
    cannot fire for it.

#### Link loss, source changes and saving

- **Link loss while on**: the voice link is dropped, the A2DP capture is
  restarted, and the normal reconnect rebuilds the pipeline. Headset mode
  stays requested, so the reconnected stream opens the voice link again.
  Stale voice events are dropped after the reconnect.
- **Session end**: `voice_stop`, no resume.
- **While on**:
  - a source change restarts only the uplink capture;
  - a bitpool change only updates the encoder config A2DP resumes with;
  - the A2DP capture's reopen / app-attach logic is paused.
- **Application source**: one that was not running when the link came up, or
  has exited since (its process is gone or the capture ended), is checked for
  at most once a second (`app_recheck_due`). The uplink captures it again
  once it is running; silence until then. A process whose capture failed is
  not retried.
- **Device and loopback sources**: a capture that ended or could not be
  opened (the device removed, disabled or held exclusively, its format
  changed) is opened again at most once a second for as long as the voice
  link is up (`recheck_device`), as A2DP's capture is; its failure is logged
  once per outage.
- **`Service::set_headset_mic`** waits for the service's `control` lock. So a
  brief holder, such as another in-place change, no longer turns the save
  into a profile restart.
  - When no stream is streaming, it returns false immediately.
  - So a start or stop in progress (which holds `control` until the old
    session has ended) is waited for only if it begins between that check and
    taking the lock.
  - The session thread itself never takes `control`, so there is no deadlock
    with it.
- **Off clears `voice_wanted`**: the running stack keeps offering voice
  (`ensure_host` restarts only when voice is wanted and missing), but a stack
  started later does not.
- **Logs**: "voice: ..." (switching, codec, "A2DP suspended / resumed", a
  10 s summary, "voice: <codec> link down after N s: ..."), plus voice-link's
  own summaries.

### LE Audio microphone (W4, W6; `crates/app/core/src/le_stream.rs`)

- **Before the stream is set up**, `le_mic_target(headset_mic, mic_output,
  source)` resolves the output and runs the feedback-loop check.
  - With no output device (`status.headset_mic_output_failed`) or a conflict
    (`error.headset_mic_loop`), the stream runs without the microphone. No
    conversational configuration is requested.
  - The stream then shows that message as the Streaming status.
- **After each (re)start**, `start_mic` opens the output at the microphone's
  rate and starts the le-decode thread into it.
  - `MicTarget::nth`: a stream set up again writes `x-2.wav`, ...
  - The session reports `VoiceStatus { codec: "lc3", link: "le", rate,
    mic_device_id }`, and None when the microphone stops (link loss, session
    end).
  - An output that does not open, or a render device that goes away later,
    stops only the microphone (`status.headset_mic_output_failed`). The
    stream continues.
- **Stopping**: the decode thread first (so everything received is decoded),
  then the output (so a WAV file is finalized).
- **CLI**: the LE flow (`cli.rs` `le_run`) uses the same `le_mic_target` /
  `start_mic` and prints "Microphone: LC3 at N Hz -> <target>".

## Emulator

### HFP

The [test runner](emu-test-dev.md#their-microphone) has the voice cases in its
suite `voice`: `kikulink-emu-test "voice/*"`. The virtual adapters support
BR/EDR and carry SCO and eSCO ([details](virtual-controller-dev.md#voice)).
BTstack therefore turns on synchronous flow control. BTstack then fills all 8
of the adapter's SCO buffers, which adds 60 ms of delay to KikuLink's audio.

The headphones send a 1.5 kHz tone as their microphone audio. For mSBC and LC3-SWB,
the tone is four frames from KikuLink's own encoders
(`tools/kikulink-emu-headset/src/voice_frames.rs`). `cargo run -p voice-link
--example emu_voice_frames` prints them, and `voice-link/tests/emu_frames.rs`
checks them.

### The voice cases

The `voice` suite runs `--headset-mic --mic-output <out>/mic.wav`. It checks:

- the negotiated codec in both logs;
- SCO both ways in both captures;
- "Voice: <codec> at <rate> Hz" in KikuLink's output;
- the sink's verdict on what KikuLink sent. cvsd: the test tone mixed to
  mono in 90 % of the 20 ms blocks of the last 3 s. msbc / lc3swb: H2 frames
  in sequence;
- with cvsd, that the voice data the sink received holds the test tone without a
  break, up to two silent gaps aside;
- that mic.wav contains the HF's 1.5 kHz tone without a break from its first
  sound to its last. At 8 and 16 kHz, a single dropped or repeated sample fails
  the case.

`cvsd-roundtrip` runs `--headset-mic-toggle 3,6`. It also checks:

- "voice: A2DP resumed";
- A2DP media for at least 2 s after the last SCO packet;
- the test tone in the last second the sink decoded.

`msbc-reopen` runs `--headset-mic-toggle 3,6,9,12` with the same checks and
expects two audio connections. The second connection skips codec
negotiation, and a busy controller once blocked it permanently (issue #944).

The other cases:

| Case | What it adds |
|---|---|
| `cvsd-auto` | `--headset-mic auto` |
| `lc3swb-msbc`, `lc3swb-cvsd` | `--voice-codec` picks a lower codec than the HF offers |
| `msbc-gain` | `--mic-gain 6` |
| `msbc-clock-fast`, `msbc-clock-slow`, `cvsd-clock-slow` | mic.wav is written as an output device would play the microphone, with a clock 2000 ppm faster or slower than the headphones' (`KIKULINK_WAV_CLOCK_PPM`). Up to two silent gaps are allowed, because a busy PC can cause them |
| `cvsd-link-fast`, `cvsd-link-slow` | The voice link runs 2000 ppm faster or slower than the PC's clock (`--sco-clock-ppm`) |
| `cvsd-noise-suppression` | `--mic-noise-suppression`, with synthetic speech and constant background noise instead of the tone. The speech in mic.wav must match the source. The noise in the pauses must be at least 12 dB quieter |
| `msbc-agent`, `cvsd-agent-killed` | The microphone output runs in the session agent, and the agent is killed |
| `msbc-pc-link`, `msbc-pc-link-agent` | A paired sending PC uses the microphone |

### LE

- `kikulink-emu-le-headset --microphone HZ[,HZ]` adds a Source PAC, source
  contexts and a source ASE.
- The source ASE sends a 1 kHz tone (frames from the ignored test
  `mic_frames` in `crates/codecs/codec-lc3/src/lib.rs`).
- The `mic-*` cases of the `le-audio` suite
  run `--headset-mic --mic-output <out>/mic.wav`. They check:
  - the planned microphone preset;
  - Receiver Start / Stop Ready;
  - the SDU counts at every stage;
  - mic.wav against KikuLink's "LE Audio: microphone: N frames out", and the
    tone in it.
- `kikulink_decode` reports a microphone as "=== Microphone N" ("Mic ..."
  labels, a mono WAV per CIS).

## Verified

### On the emulator

2026-11-08 (W6, after the integration).

`cargo test --workspace` covers the output resolution, the LE microphone
through `WavSink`, the profile's LE request and the drift control. With the
drift control, a late capture block every 250 ms needs no step after priming.

| Run | Result |
|-----|--------|
| `--voice` | 4/4. cvsd: ~1565 SCO packets each way in 6 s, the test tone ratio 0.500. msbc / lc3swb: ~782 H2 frames in sequence. mic.wav 1500 Hz at amplitude 0.244 (cvsd, msbc) / 0.260 (lc3swb). cvsd-roundtrip: A2DP resumed, both test tones in the last second |
| `--le-audio` | 44/44. 41 in the full run: `mcp-control`, `mcp-unsupported`, `gmap-media-context` failed with late SDUs only on the playback path under load, and passed on their retry. The `mic-*` cases now write through voice-link's `WavSink`: 515 SDUs from the headset, mic.wav 5.11 s with the 1 kHz tone, no gaps |
| Default codec set | 90/90. 88 in the full run: `oppo-hi-res-on` and `oppo-drop` showed RTP timestamp steps once and passed on their retry |
| `--scan` | 2/2 |
| `--link` | 8/8 |

### After the review fixes (2026-11-08)

The review fixes: H2 only with voice, SCO length check, SCO hidden, release /
failure paths, the headphones' own link left alone without voice.

| Run | Result |
|-----|--------|
| `--voice` | 4/4. cvsd ~1568 SCO packets each way, 0 send errors. msbc / lc3swb 789 H2 frames in sequence. cvsd-roundtrip A2DP resumed, both tones in the last second. "controller buffers: ACL 8 x 1021 bytes, SCO 8 x 60 bytes" parsed in every run |
| `--le-audio mic-stereo stereo` | 2/2 |
| `--codecs sbc` | 1/1 |
| `--link` | 8/8 |

- `cargo test --workspace` covers the Read Buffer Size parser, `sco_fits` /
  `check` decisions, the SCO link's disconnection, SCO hidden's bits, the
  uplink's application look-up timing and `set_headset_mic` waiting for
  `control`.
- None of the new failure paths (short SCO buffer, pipes not running, failed
  sends, refused release) can be reached on the emulator.

### On hardware (2026-11-08): TP-Link UB500 (RTL8761BU, WinUSB) + WH-1000XM4

The first real run used `kikulink-core --cli -u 2357:0604 -d <XM4> -c sbc
--test-tone --headset-mic --mic-output ...`. Logs and `.pklg` captures are
in `C:\BC-mic-target\hw\run5..run10`.

- **HCI init with voice**: interface 1 claimed, "controller buffers: ACL 6 x
  1021 bytes, SCO 12 x 255 bytes". Without voice, the same adapter and
  headphones stream as with beta.3 (`run2-novoice.log`).
- **HFP**: the WH-1000XM4 offers CVSD + mSBC (`AT+BAC=1,2`) and takes
  `+BCS:2`.
  - The eSCO comes up in ~80 ms as **mSBC**: voice setting 0x0043, packet type
    0x0040 = EV3, 12 slots, 60-byte air packets, 27-byte HCI packets.
  - No call state and no call UI on the headphones.
- **USB SCO**: alt 1 (9-byte isochronous packets), ~333 packets/s each way.
  - 0 USB errors, 0 failed isochronous packets, 0 send errors over 30 s (9872
    sent / 9854 received).
  - The eSCO link marks ~4 % of the received packets as possibly invalid /
    lost (`status != 0`, "N bad").
  - The mSBC PLC concealed 13-46 frames per run.
- **Microphone**: a 16 kHz mono WAV with room noise (`mic1.wav`, 29.4 s).
  Rendering to "CABLE Input (VB-Audio Virtual Cable)" at 16 kHz: 0 underruns
  / overflows, no drift steps in 12 s.
- **Round trip** (`--headset-mic-toggle 4,16`): A2DP suspended, mSBC for
  12 s, A2DP resumed at SBC 357 kbps.
- **Auto** (`--headset-mic auto --mic-output "CABLE Input"`, `run11.log`):
  the `hold_capture` example recorded from "CABLE Output" for 12 s, paused
  3 s, then recorded 5 s.
  - The link came up within a second of the recording starting (mSBC, open in
    89 / 71 ms).
  - The link went back to A2DP 2.3 s after the recording ended, twice in a
    row.
  - A2DP resumed at SBC 357 kbps each time.

The run led to two fixes:

1. **The codec negotiation raced the headphones' own commands.**
   - Right after the service level connection, the XM4 sends `AT+NREC=0`,
     `AT+CLIP=1`, `AT+XAPL=...`, `AT+VGS=6`, `AT+IPHONEACCEV=...` within
     ~250 ms.
   - BTstack's AG enforces half duplex: a command that arrives while its own
     OK is pending gets `ERROR` (hfp_ag.c "Received a command while ok
     pending").
   - When `+BCS:2` went out in that burst, the XM4's `AT+BCS=2` got the
     `ERROR`. No SCO followed, and headset mode gave up after `OPEN_TIMEOUT`
     (`run5.log`).
   - Fix: `Voice::check` now answers `HostError::Settling` until the service
     level connection is `SLC_SETTLE` (1 s) old **and** no HFP event came for
     `HF_QUIET` (500 ms). The core waits for the next tick.
   - The `AT+IPHONEACCEV` after `+XAPL` got an `ERROR` in this run (as in
     beta.3: BTstack's answer to XAPL keeps OK pending), and the XM4 sent
     its battery level again later. Fixed after this run by holding such
     a command instead of rejecting it (`patched_hfp_ag` in btstack-sys'
     build.rs: bytes from the start of a command line that arrives while
     an answer is pending are kept and parsed once the answer is sent; a
     line that started before, or that the 256-byte hold cannot fit,
     still gets the `ERROR`). Not re-verified on the XM4 since.
2. **SetCurrentAlternateSetting answered ERROR_BUSY (170) once.**
   - This happened when the SCO came up 4 s into A2DP streaming (`run8.log`).
     An HCI command, a control transfer on the same device, was probably in
     flight.
   - Fix: `select_alt` now tries up to 10 times, 10 ms apart
     (`SCO_ALT_TRIES`, `SCO_ALT_RETRY`). Later runs did not hit the error.

### The first second of the microphone (2026-11-13, issue #86)

The report: "Switching is fast, but right after it the microphone does not
come through for about a second."

How it was measured:

- Auto, UB500 + WH-1000XM4, mSBC;
- recording CABLE Output with the `level_capture` win-sys example (the level
  of each 50 ms);
- the link-down summary's `first sound after ...` (the decoder's first
  non-zero sample, and the packets by HCI status until then);
- 3 cycles, with identical results.

| From the recording's start | What |
|---|---|
| ~0.15 s | Auto detects it (session tick; ~0.06 s with the watcher added since) |
| ~0.26 s | eSCO up, microphone rendered to the cable |
| +0.54 s | ~180 packets with status 2 (no data received): the headphones send nothing |
| +0.27 s | ~90 good packets of digital silence |
| ~1.1–1.2 s | the microphone's sound reaches the cable |

- About 0.8 s of this is the headphones' microphone starting up after the
  audio connection opens.
- KikuLink's share (detection, link, render) is about 0.25 s.
- Neither "call active" (`+CIEV: 2,1` before the audio connection) nor voice
  recognition (`+BVRA: 1`) made the microphone start sooner. Both gave the
  same ~180-210 packets of status 2 and ~0.27 s of silence, 3 cycles each.
  They were tried with a temporary result-code call in the shim, not kept.

### Auto in everyday use (user report, 3.1.9, issue #1212)

ASUS USB-BT600 (RTL8761C, WinUSB) + OnePlus Bullets Wireless Z3, Windows 10.
The figures come from six days of logs. The return to music was not checked by
ear every time.

- **Switching**: 291 of 291 recordings went from A2DP to mSBC and back to AAC
  at 250 kbps. USB alt 1 was selected each time, and alt 0 at the end.
  - Recording detected to eSCO up: median 72 ms, longest 819 ms.
  - End of recording decided to A2DP resumed: median 72 ms, longest 946 ms.
- **Packets**: 3,673,539 SCO packets received, 0 marked bad, 2,654 mSBC frames
  concealed.
- **Longest link**: 90 min 20 s. 333.3 packets/s received, 0 marked bad, 2,364
  frames concealed (0.3 %).

The same user later ran the missing tests with a develop-v3.x build of
2026-12-29. A phone played a repeating test signal near the microphone, and
another program recorded CABLE Output.

- **CVSD**: the audio connection opened 3 of 3 times, about 3 min 11 s in
  total (8 kHz, eSCO, alt 2, 48-byte payloads). The signal is in all three
  recordings. Each close went back to alt 0, and AAC resumed. One SCO
  packet was refused with 0x57 at the first open, none at the other two.
- **70 minutes of mSBC**: one link of 70 min 8 s with 420 render reports of
  10 s. The renderer had 0 underruns and 0 overflows. It dropped 87 samples and
  repeated 573, a correction of -7.3 ppm for an estimated clock difference of
  -8.9 ppm. The signal is in every 10 s of the recording.
- **Link loss**: with the headphones shielded, SCO and ACL ended with 0x08
  (Connection Timeout). Auto opened the voice link again 2.2 s after the
  headphones had reconnected, and the signal came back at CABLE Output.
- **Still open**: nobody listened to the recordings, so "no clicks" is not
  confirmed.

What the logs and counters of these tests show:

- **Frames concealed without a bad packet**: on a walk at the edge of the
  range, all 4,002 mSBC frames of 30 s were concealed although none of the
  10,005 SCO packets was marked bad. Those frames never arrived.
  - In every report, the samples were exactly 120 for each frame counted as
    decoded or concealed. In that build, a damaged frame whose header arrived
    broke this sum: a single frame with a wrong checksum was left out, and a
    frame with a long run of zeros was counted twice.
  - So the gaps contained no frame headers. The decoder had not lost its
    place: it decoded every frame again once headers came back.
  - This means that the controller fills the gaps itself and marks the filler
    as good (packet status 0). The filler is probably all zeros, but the logs
    of that build do not show it.
  - The "downlink" log lines now count the all-zero packets and the frame
    headers. A concealed frame without a header never arrived. One with a
    header arrived damaged.
  - BTstack's concealment repeats the last piece of sound (up to 32 ms) at full
    level for as long as the gap lasts. KikuLink now fades it out between 30
    and 60 ms (`voice_fade` in `sbc-voice-sys`) and fades the sound in when it
    returns.
- **The packet refused with 0x57**: this is BTstack's
  `BTSTACK_ACL_BUFFERS_FULL`, not a Windows error, and the packet never reached
  USB. BTstack's "can send now" event can wait in btstack-sys's queue, and
  BTstack's only packet buffer can be in use again by then. KikuLink sends
  again at the next event. At that point, it sends only silence anyway.
- **Short peaks**: most are a multiple of 50 ms apart, and this grid slowly
  drifts against the recording. It often shifts when the phone starts its file
  again. KikuLink has no 50 ms step in this path (3 ms packets, 7.5 ms
  frames, 10 ms render periods), and the peaks are not more frequent near drift
  corrections or concealed frames. They probably come from the phone.
- **Gaps in the recording** (the longest about 0.8 s): the renderer had no
  underrun, dropped nothing for lack of room and kept its pace. The sound was
  lost after it, in the cable or in the recording program.
- **Drift corrections**: that build dropped or repeated samples, up to 8 at a
  time, and the recording shows most of these jumps. The renderer now changes
  its speed slightly instead.

## Not verified / hardware checklist

Checked so far on the UB500 + WH-1000XM4 (mSBC, full speed, one link):

- 0 (Realtek with and without voice)
- 1, 2, 3, 4, 8
- 11 (mSBC only)
- 12 (accepted, no call UI)
- 13 (one on/off cycle, and Auto's two record / stop cycles)
- 14 (12 s, not an hour)

Also checked on an ASUS USB-BT600 (#1212, see
[above](#auto-in-everyday-use-user-report-319-issue-1212)):

- 2, 3 and 4 with CVSD (alt 2, 48-byte payloads), without a USB error in the
  log
- 13 (291 on/off cycles in Auto, and one link loss)
- 14 (70 minutes of mSBC, with the drift counters and a recording of CABLE
  Output), except that nobody has listened for clicks

Still open, in this order:

### HCI init (every user, `ENABLE_SCO_OVER_HCI` is compiled in)

0. The user's adapters still initialize and stream A2DP, each **without**
   and **with** developer headset mode. Adapters: RTL8761BU, Intel,
   MediaTek.
   - Without (SCO hidden): the init must match 3.0.0-beta.3, with no Write
     Synchronous Flow Control Enable / Write Default Erroneous Data Reporting
     in the HCI capture.
   - With: both commands sent if listed. A Command Complete with an error is
     fine; a controller that does not answer stalls init.
   - A Broadcom adapter gets BCM Write SCO PCM Int (0xFC1C) in both cases:
     check that one still initializes.
   - Headphones that open an audio connection themselves (a voice assistant
     button) with headset mode off: KikuLink does not close the connection
     (it logs "left alone" once), and the button works as in 3.0.0-beta.3.

### USB SCO (`hci-transport/src/usb.rs`)

1. Interface 1 can be claimed (debug line "interface 1 claimed for SCO").
   Adapters with WinUSB on a usbccgp child are untested.
2. SetCurrentAlternateSetting(1/2) and RegisterIsochBuffer after it succeed
   ("USB: SCO on interface 1 alt N" with the pipe sizes). WinUSB's
   MaximumBytesPerInterval is 9 / 17.
3. IN: about 333 SCO packets/s per link (the 10 s "USB: SCO last ..." debug
   line), with the right handle and length (24 bytes transparent, 48 CVSD
   16-bit).
   - The microphone decodes cleanly.
   - Failed isochronous packets and gaps (stream continuation falling back to
     ASAP).
4. OUT: a 3+24 / 3+48 byte write takes 3 frames ("USB: SCO out:").
   - Writes complete without ERROR_INVALID_PARAMETER.
   - The headset hears the PC without underruns or overruns.
   - Tokens come about every 3 ms.
5. Link up / down several times, two links (alt 2 to 4), close during SCO:
   no "did not return" errors, alt 0 selected, the next open works (no error
   5).
6. High speed adapters: the read packet counts and especially writes (WinUSB
   may reject writes that are not whole frames).
7. Unplug during SCO ends the thread cleanly.
8. The controller's SCO buffer length ("controller buffers: ... SCO N x L
   bytes" debug line): L >= 48 for CVSD, >= 24 for mSBC / LC3-SWB. Otherwise
   headset mode is refused / the link is given up (`NO_SCO_PATH`), instead of
   BTstack's H2 assert aborting the process.
9. Latency of the 20-slot OUT ring (60 ms). Lower `SCO_OUT_SLOTS` if it is
   too high.
10. Whether controllers align SCO IN to 3-packet boundaries (how fast the
    reassembly recovers after a lost packet).

### Classic headphones (HFP)

11. Codec negotiation with real headphones: LC3-SWB / mSBC / CVSD chosen as
    expected, eSCO S4 / T2 accepted, the fallback to CVSD
    (`sco_for_msbc_failed`).
12. Opening the audio connection without a call: accepted, refused, or a
    call UI on the headphones. Headphones that close it right away end
    headset mode for that request.
13. Switching on and off while streaming (A2DP suspend / resume) several
    times. Link loss while on (the reconnect opens the voice link again).

### Render and capture (both paths)

14. The microphone in a real virtual cable (VB-CABLE "CABLE Input"): audible in
    an app recording "CABLE Output", no clicks. Check the "voice link: render
    last 10 s" debug lines over an hour. On average, the speed stays near the
    clock difference, although individual lines can be about 1400 ppm off. No
    samples are dropped.
15. The feedback-loop refusal with the cable captured (Virtual Device
    source), and with System Loopback while the cable is the default output.
16. The render device removed while in use: the classic session goes back to
    A2DP, the LE stream continues without the microphone, both with
    `status.headset_mic_output_failed`.
17. The uplink capture of every source kind at 8 / 16 / 32 kHz (Windows'
    conversion).

### LE Audio headsets

18. A real headset or earbuds with a source ASE: Receiver Start / Stop Ready,
    the microphone rendered at 24 kHz (and 48 kHz with GMAP `_gs` presets).
    16 kHz worked with EarFun Air Pro 4 on an RTL8922A (3.0.5-beta.13, #686),
    and 32 kHz with WH-1000XM6 on an MT7922 (2026-12-15, #674).
19. Two earbuds with a microphone each (the mono mix aligned by arrival).

### UI

20. Audio Devices' Input Source (switch and picker) with real devices. The
    "Voice: ..." line in the sidebar and tray, and the chip's tooltip on Home
    and in the flyout, for both kinds.

## Open questions / risks

- **WinUSB isochronous** is measured on one full speed adapter (RTL8761BU, alt
  1, one mSBC link). A FastConnect 7800 also carries voice (2026-12-20, #979),
  and so does an ASUS USB-BT600 (#1212), with mSBC (alt 1) and with CVSD (alt 2,
  48-byte packets). Not verified: two links, and the Intel / MediaTek loaders
  with voice.
- **No call state**: the AG opens HFP audio with
  `hfp_ag_establish_audio_connection` and no call state. The WH-1000XM4
  accepts it silently. Other headphones may refuse or show a call UI, and
  those would need a call state from the AG.
- **CCP**: the LE conversational stream does not follow CCP's call state.
- **Clock drift**: an LE headset's clock difference is absorbed only by the
  renderer, which follows the device's clock (the le-decode thread has no
  clock). A WAV file does not do that: it records whatever arrives.

## UI: Off / Auto / On and the mute chip

### Modes

- On is a developer-mode mode (issue #86, 2026-11-18: no use case for users).
- The UI offers `headset_modes(developer)`: Off / Auto outside developer mode.
- `headset_mode(headset_mic, developer)` and the core's `headset_mic_in_force(p,
  debug_mode)` take a saved On as Auto.
- The saved value stays, so turning developer mode on brings On back.
- Turning developer mode on or off switches a classic stream of such a
  profile in place (`SettingsSet`).
- LE Audio on Auto opens its microphone only while an app records, as
  classic devices do.
- The CLI's `--headset-mic on` is not gated.

### Input Source (Audio Devices)

Each device's Input Source on Audio Devices (`ui/input_source.rs`, issue #86
round 35; previously on Codecs):

- **Mode**: a segmented control (Off / Auto / On) beside the picker saves
  `headset_mic` (and `mic_muted: false`). Choosing Off for a device on Auto
  or On mutes the microphone and keeps the saved mode.
- **Picker**: always shown (disabled for Off), so switching does not
  shift the layout.
  - It names each render endpoint by its paired capture endpoint
    (`AudioDevice.capture_name`, `audio_policy::paired_capture_sides`: "CABLE
    Output").
  - It lists only virtual endpoints with a capture side. The 16-ch cable and
    the output source's own device are left out, unless one of them is already
    chosen.
  - With "Show every audio device in the source lists" on (developer mode), it
    lists every output.
  - If it lists the output source's own device, that entry is disabled to
    prevent a loop.
- A classic device without a profile shows Auto with VB-CABLE, or with the
  Hi-Fi Cable if VB-CABLE is missing or is the output source. This is what the
  core's `default_mic_output` assigns to a new profile.

### The mute chip

Home's device card and the flyout's state line (`headset_chip` in
`ui/stream.rs`):

- **When shown**: a mute toggle for a profile with `mic_device_id` and Auto /
  On, while its device is connected or connecting.
- **Look**: an icon only, at a fixed size (round 35: its text made the card
  jump). Accent outline, or `IconName::MicOff` while muted.
- **Click**: saves `mic_muted`. A right-click opens the microphone
  adjustments.
- **States**:
  - dashed while Auto has no voice link (`waiting`);
  - `linked` while `StreamStatus.voice` is up for that profile. Its tooltip
    then names the voice codec (`voice_codec_name`);
  - `warn` for a stream message in `MIC_NOTES` (loop, refused, adapter failed,
    output failed), with the text as tooltip. `status_text` keeps the card's status
    plain.
- **Muting** closes the voice link (a classic device goes back to A2DP
  quality), through the same `headset_change` path as Off.

### Saving and keys

- Both save through `save_headset_mic` (`screens/codecs.rs`), i.e.
  `profile.save` of the device's profile.
- Keys:
  - `capture.input_source`;
  - `ui.headset_mic_off` / `_auto` / `_on`;
  - `ui.mic_output` (the picker's name);
  - `ui.headset_mic_mute` / `_unmute` (the chip's name and tooltip).

## Volume on the voice link (bt-host `app.rs`, `voice.rs`)

Headphones play the voice link at their HFP speaker gain (0..15). A2DP's
AVRCP absolute volume does not affect that gain. Without the sync below, a
classic device plays the call link at whatever gain it last had (often low),
and the volume keys have no effect on it.

While an audio connection is open (`Voice::audio_acl`):

- **Volume to gain**: `HostApp::sync_speaker_gain` sends `+VGS`
  (`hfp_ag_set_speaker_gain`, shim `kikulink_hfp_ag_set_speaker_gain`) for
  the volume:
  - when the audio connection comes up (the pending request, the last volume,
    or the restore volume);
  - on every `BtHost::request_volume` (Windows' volume keys through volume
    sync);
  - on every AVRCP volume change.
- **Mapping**: `voice::speaker_gain` (0..127 to 0..15, rounded) and back
  `voice::gain_volume`. One round trip gives the same gain (unit test).
- BTstack sends `+VGS` only when the gain differs from the last gain either
  side sent.
- **Gain to volume**: `AT+VGS` from the headphones
  (`HFP_SUBEVENT_SPEAKER_VOLUME`, their buttons) sets the volume:
  - `controls.volume`;
  - `HostEvent::Volume` (Windows follows through volume sync);
  - an AVRCP absolute volume, so A2DP comes back at the same level.
- A gain that already matches the current volume is ignored.
- A gain received without an audio connection is only logged. The XM4 sends
  one right after the service level connection.

Not verified on hardware yet: whether a device applies `+VGS` while it also
takes AVRCP absolute volume during the call link.

{: .note }
"The PC's audio is quieter with the microphone on": Windows' Sound control
panel > Communications lowers other apps while an app opens a communications
stream. The default is "reduce other sounds by 80 %" ("When Windows detects
communications activity"). That lowered mix is what loopback captures.
KikuLink does not change that setting.

## Microphone test (Diagnostics > Microphone)

The test records up to 10 s (`mic_test::MAX_MS`) from the classic stream's
headset microphone and plays it back to the headphones.

- **IPC** (`ipc::Method`):
  - `mic_test.record` / `stop` / `play` / `status` -> `MicTestState { phase,
    level, recorded_ms, max_ms, played_ms, error }`;
  - `mic_test.end` -> null.
  - `phase`: idle, starting (the voice link opens), recording, recorded,
    playing.
  - `level`: the peak (0..1) since the last response. It is the microphone's,
    or the recording's during playback.
  - Errors of `record`: `mic_test.not_streaming`, `mic_test.le_audio` (keys
    `error.mic_test_*`).
  - `error`: the reason a running test ended. It uses the same status keys as
    headset mode: `status.headset_mic_failed`, ...
- **Core** (`crates/app/core/src/mic_test.rs`, `MicTest` in `Inner`): the phase
  machine.
  - `wanted()` makes the classic session's `HeadsetMode` hold the voice link
    (`wanted() = mode_wanted() || test`).
  - Without headset mode, the link opens to `MicTarget::Test`
    (`MicOutput::Test`: a queue nobody reads, no render device).
  - With headset mode, the link opens to the mode's own output, as always.
  - If headset mode then wants the test link, the link switches to the mode's
    output (`change_output`).
  - Every tick reports `link_up(rate)` / `link_down`. The first `link_up`
    while starting begins the recording.
  - A link lost while recording, recorded or playing ends the test with an
    error.
  - `give_up` and `leave` with a message also end it (`MicTest::fail`).
- **A stack without voice**: `Service::mic_test_record` answers `Ok(true)`.
  - `MicTest::needs_voice` makes `host_config` / `ensure_host` start the next
    stack with voice.
  - `state.rs` restarts the profile in use. The test waits in the starting
    phase for up to 45 s.
  - After the test, the running stack keeps voice; the next one starts
    without it.
- **Keepalive**: the window polls `mic_test.status` every 70 ms while a test
  runs.
  - A test that is not polled for 5 s ends (the window was closed).
  - The tab sends `mic_test.end` when it closes.
- **Tap** (`voice_link::MicTap`):
  - `PcmProducer::set_tap` feeds it every decoded microphone sample (atomic
    peak, recording `try_lock`ed so the BTstack thread never waits).
  - `UplinkConsumer::set_tap` lets a playback replace the uplink's samples
    after the capture's own pop; its queue stays primed.
  - The playback is mono at the voice rate, so it plays at call quality, just
    as a call would sound on the headphones.
- **UI** (`screens/diagnostics/mic_panel.rs`):
  - Record / Stop, Play / Stop;
  - a 48-segment bar on a dB scale (floor -54 dBFS, peak hold), accent while
    recording, green while playing;
  - without a stream, `quality.not_streaming` shows and Record is disabled.
- **Not covered**:
  - LE Audio entries (their microphone path would need its own tap and a
    playback into the LC3 encoder);
  - the emulator run of the test (only unit tests and the UI test).
- **On hardware**: the test recorded Sony headphones over mSBC with the UB500 in
  the driver's test VM (2026-12-20 and 2026-12-21, see
  [the driver's README](https://github.com/ThemeHackers/kiku-link/blob/main/drivers/kikulink-usb/README.md#headphones)).

## Microphone processing (gain, noise suppression, gate, compressor)

A chain on the decoded microphone, before apps get it: gain -> noise
suppression -> noise gate -> compressor -> limiter (ceiling -1 dBFS). The
compressor takes one amount: a higher amount lowers the threshold (-12 to
-30 dB), raises the ratio (1.5 to 8) and adds make-up gain, so full scale
stays put and quieter speech comes up. The compressor adds no delay. The chain comes from
Easy-MIC-Booster (same author, MIT OR Apache-2.0).

- Off by default.
- With everything off, the samples are not touched: no float conversion,
  bit-identical (unit tested).
- **The headphones' own gain**: the same `gain_db` also sets the HFP
  microphone gain (+VGM, 0..15), so the Gain slider turns the headset's
  microphone down as well: 0 dB is the HFP default 9, -12 dB is 0 and
  +24 dB is 15 (`bt_host::voice::mic_gain_from_db`); off keeps the default 9.
  - `BtHost::set_mic_gain` sends it to the running voice link, and a link
    opening later gets the stored one as it comes up.
  - Before this, every link was pinned at `+VGM=15` (the maximum), which
    made the microphone very loud and clipped on headsets with a loud one.

### Setting

`Profile.mic_processing` (`ipc::MicProcessing`):

| Field | Range |
|-------|-------|
| `enabled` | Off bypasses the chain and keeps the values |
| `gain_db` | -12..24 |
| `suppression` | 0 (off)..100 % |
| `gate_db` | -80 (off)..-20 |
| `compressor` | 0 (off)..100 % |

- Written to profiles.json only when not all off. `merge_profile` clamps.
- An older file's `noise_suppression: false` reads as suppression 0. A file
  without `enabled` is on when any value was set. A missing
  `compressor` reads as 0 (off).
- **Live changes**: a `profile.save` that changes only `mic_processing`
  (`only_mic_processing_differs`) keeps the stream.
  - `Service::set_mic_processing` stores it in the running request and in
    `Inner::mic_dsp` (`voice_link::MicDsp`, atomics).
  - The chain reads it on every block, so a change applies within one render
    period.
- `Service::start` applies the request's own (`StreamRequest.mic_processing`
  from `Profile::to_request`).
- CLI: `--mic-gain <dB>`, `--mic-noise-suppression`, `--mic-compressor <0-100>`.

### Where it runs

- `PcmProducer::set_processing` hands the chain (`voice_link::mic_processing`)
  to whoever reads the queue:
  - the render thread (`VoiceFeed`, as it reads the queue, before the change
    of speed);
  - or the WAV writer (`PcmConsumer::pop`).
- Not on the pushing thread: on the BTstack thread the SCO sends wait for it.
  Noise suppression there cost about 2 % of the packets sent (emulator, msbc:
  658 instead of 675 in 5 s).
- The microphone test's tap moves with it (after the processing), so the test
  records what apps hear.
- The test-only link (`MicTarget::Test`, headset mode off, a queue nobody
  reads) gets no processing and keeps its tap on the push.

### Rates

- Gain, gate and limiter run at the voice rate (8, 16, 32 kHz HFP; LE Audio's
  16..48 kHz).
- RNNoise (`nnnoiseless`, BSD-3-Clause, about 0.6 % of one core with
  everything on) needs 480-sample frames at 48 kHz. `dsp::denoise::Denoiser`:
  1. collects 10 ms at the voice rate;
  2. resamples it to 48 kHz (`dsp::resample::BlockResampler`, exact rational
     polyphase, 32 taps at the lower rate);
  3. denoises;
  4. mixes with the delayed dry signal by the strength;
  5. resamples back.
- Rates without whole 10 ms (none in use) get no noise suppression.

### Latency added

- Limiter: 1.5 ms whenever anything is on.
- Noise suppression adds a 10 ms block, RNNoise's 10 ms frame and the
  resamplers' look-ahead: 22 ms at 16 kHz (352 samples), 24 ms at 8 kHz,
  20 ms at 48 kHz.
- The denoiser runs through every block the chain runs, at strength 0
  while suppression is off (the dry signal, delayed as always), so
  turning noise suppression on or off changes only the wet/dry mix:
  no reset, no gap, no shift. Turning the strength does not either.
  The cost is the denoiser's delay (and its CPU) while other processing
  runs alone. Test: `toggling_suppression_neither_gaps_nor_shifts`.

### UI, emulator and open points

- **UI**: the "Microphone adjustments" dialog (`ui/mic_processing.rs`), opened
  from a row under Input Source. The row is disabled while the mode is Off. The
  dialog has one switch for everything and four sliders: Gain, Noise
  suppression, Noise gate and Compressor (left end: Off, except for Gain).
  Sliders save when let go.
- **Emulator**: `kikulink-emu-test voice/msbc-gain` (`--mic-gain 6`: mic.wav's
  tone 6 dB louder). Noise suppression removes the steady 1.5 kHz test tone, so
  `voice/cvsd-noise-suppression` uses synthetic speech with constant background noise
  (`tools/kikulink-emu-headset/src/speech.rs`).
- **Not verified**: real headsets (the sound of noise suppression on CVSD's
  narrow band, the gate's hold on speech), CPU on slow ARM64 machines.
