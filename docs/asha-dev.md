---
title: Hearing aids (developer note)
layout: default
nav_exclude: true
english_only: true
---

# Hearing aids (developer note)

{: .note }
Status: proof of concept, in developer mode. Verified on the emulator only.
No real hearing aid has been tested.

## What it does

BlueCaster sends sound to hearing aids the way Android does: with ASHA (Audio
Streaming for Hearing Aids) over Bluetooth LE. ASHA works from the window and
from the command line, in two modes:

| Mode | What plays |
|:--|:--|
| **Hearing aids only** | One hearing aid, or the left and right of a pair. A pair plays stereo. A single hearing aid plays both sides mixed. |
| **Bimodal** | One hearing aid plays alongside an A2DP stream to another device: a hearing aid in one ear, another device in the other. |

In bimodal mode:

- The A2DP stream is unchanged.
- The hearing aid plays its own side.
- The hearing aid can be delayed so that both ears hear the sound at the same time.

Sound quality:

- G.722 at 16 kHz, mono per hearing aid.
- Frequencies up to 7 kHz: good for speech, limited for music.
- ASHA has no microphone path.

## In the window

Hearing aids have no switch of their own. BlueCaster uses them only in
developer mode, where it finds them by their advertising. Hearing aids need
Bluetooth LE but not LE Audio, so the adapter does not need LE Audio support.
While Windows sharing is set up, hearing aids are off (see
[Windows BLE sharing](shared-radio-dev)).

1. Turn on **Developer mode** in Settings.
2. Turn off Bluetooth on the phone. A hearing aid advertises only while it
   is not connected to a phone.
3. Scan on Audio Devices. A hearing aid is listed with the tag **Hearing
   aid**. A pair appears as one entry.
4. Add the hearing aid and connect to it. BlueCaster finds the other side of
   a pair automatically.

If BlueCaster does not find the other side within 4 seconds:

- the connected hearing aid plays both sides mixed
- the status shows that only one is connected

The saved hearing aid of a pair doesn't have to be nearby. If BlueCaster finds
only the other hearing aid within 4 seconds, it plays through that one alone.

The same happens when one hearing aid of a pair disconnects during playback.
The other one keeps playing. With auto-reconnect on, BlueCaster searches for
the missing hearing aid and adds it back to the stream once it returns.

Other controls:

- The volume slider and Windows Volume Sync set the hearing aids' own volume.
- The hearing aids start at the volume they last played at, or at -20 the first time.
- Muting Windows also mutes the hearing aids.
- The capture source can be a single application, as with classic devices.
  While that application isn't running, the hearing aids get no sound data.
- The Codecs screen shows only G.722; there is nothing to choose.

### Bimodal in the window

Open a classic device's card on Audio Devices and choose a saved hearing aid
under **Hearing aid for the other ear**. The hearing aid then connects whenever
that device streams.

| Setting | What it does |
|:--|:--|
| **Hearing aid volume** | sets how loud the hearing aid plays |
| **Hearing aid delay** | delays the hearing aid's sound by up to 500 ms |

Changes to either setting take effect immediately, even while the device is streaming.

The volume slider and Windows Volume Sync change both sides. The hearing aid's
setting applies at the volume the A2DP device had when you chose the setting.
When the A2DP device gets louder or quieter, so does the hearing aid. At 0,
the hearing aid is muted. This only works if BlueCaster can set the A2DP
device's volume (AVRCP absolute volume). With any other device, the hearing
aid stays at its setting.

### Status line

- **Connected. Connecting to the hearing aid...**
- **Connected. The hearing aid is playing too.**
- **Connected. The hearing aid was not found.** BlueCaster keeps searching
  every 5 seconds.
- **Connected. To use the hearing aid, turn on developer mode in Settings.**

## From the command line

{: .note }
Quit BlueCaster from the tray first. Only one program can use the adapter
at a time.

1. Turn off Bluetooth on the phone. A hearing aid advertises only while
   it is not connected to a phone.
2. List the LE devices nearby to find the hearing aid's address:

   ```powershell
   bluecaster-core.exe --cli --le-probe
   ```

3. Start the stream.

   A hearing aid, or a pair by the address of either side, with system audio:

   ```powershell
   bluecaster-core.exe --cli --asha <address>
   ```

   One hearing aid alongside an A2DP device, delayed 60 ms:

   ```powershell
   bluecaster-core.exe --cli -d <A2DP address> --asha <address> --asha-delay 60
   ```

| Option | What it does |
|:--|:--|
| `--asha-volume <n>` | sets the hearing aid volume, from -128 (muted) to 0. Without this option, the hearing aids start at their last volume (-20 the first time). Can't be used with `-d`. |
| `--asha-delay <ms>` | delays the hearing aids by 0 to 500 ms |
| `--volume-at <s>:<level>` | sets the volume (0 to 127) after `<s>` seconds, like moving the volume slider |
| `--source-at <s>:<source>` | switches to another source after `<s>` seconds: `tone`, `loopback`, `app` (the application given with `--app`) or `bluetooth` |
| `--test-tone` | plays 1 kHz on the left and 1.5 kHz on the right instead of system audio |

The first connection pairs the hearing aid with BlueCaster. A hearing aid
that is paired with a phone may need to be put in pairing mode.

## How it works

| Part | File |
|------|------|
| LE credit based channels in BTstack | `crates/stack/btstack-sys/csrc/shim.c`, `src/le.rs` |
| The audio channel of each hearing aid and its send queue | `crates/stack/bt-host/src/le/modules/asha.rs` |
| The same two parts on BlueCaster's own stack | `crates/stack/bt-engine/src/le/coc.rs`, `crates/stack/bt-stack-host/src/le_audio/modules/asha.rs` |
| G.722 encoder | `crates/codecs/codec-g722/src/lib.rs` |
| Downmix, low-pass, 16 kHz, 20 ms frames, delay | `crates/processing/pipeline/src/asha.rs` |
| Connecting, starting, stopping; the hearing aid beside an A2DP stream | `crates/app/core/src/asha.rs` |
| The capture and its encode thread, started and stopped together | `crates/audio/audio-capture/src/path.rs` |
| The session of a hearing aid or a pair | `crates/app/core/src/asha_stream.rs` |
| Hearing aids in a scan (`hearing_aid_entries`) | `crates/app/core/src/service.rs` |
| The hearing aid for the other ear on a device's card | `app/src/ui/src/ui/hearing_aid.rs` |
| `--asha` options | `app/src/core/src/cli.rs` |
| When hearing aids are on: developer mode, no Windows sharing (`Settings::hearing_aids()`, `HostConfig::asha`) | `crates/app/core/src/settings.rs`, `crates/stack/bt-config/src/lib.rs` |

### Saved settings

The window and the command line start the same sessions.

- A saved hearing aid is an LE entry whose profile has `hearing_aid` set.
- A classic device's profile stores:
  - its hearing aid in `hearing_aid_beside`
  - the delay in `hearing_aid_delay_ms`
  - the volume in `hearing_aid_volume`
- `pairing\hearing_aid_references.txt` stores the volume the A2DP device had
  when you chose the hearing aid's volume. The hearing aid therefore still
  follows the A2DP device after a restart. `pairing\hearing_aid_volumes.txt`
  stores the volume each hearing aid played at last. When you remove a device,
  its lines are removed from both files.

### Connection steps

The steps follow Android's
[ASHA specification](https://source.android.com/docs/core/connect/bluetooth/asha).
Where the specification leaves a choice, BlueCaster follows what Android itself sends.

```mermaid
sequenceDiagram
    participant B as BlueCaster
    participant H as Hearing aid
    B->>H: Connect at a 20 ms interval, pair,<br>read the GATT services
    B->>H: Request the 2M PHY and<br>167-byte packets
    B->>H: Read ReadOnlyProperties and LE_PSM_OUT
    B->>H: Open the audio channel on that PSM
    B->>H: Status 2 (new interval)
    B->>H: AudioControlPoint: Start
    H-->>B: AudioStatus
    loop Every 20 ms
        B->>H: SDU: counter and 160 bytes of G.722
    end
```

1. Connect with the parameters ASHA streams on (20 ms interval, latency 10,
   supervision timeout 1 s), pair the hearing aid, then read its GATT
   services.
   - Some hearing aids drop a new link within the first few connection events (0x3E).
   - When this happens, BlueCaster searches for the hearing aid again and
     reconnects, for up to a minute.
   - Many hearing aids advertise with a new private address after such a drop.
2. Request the link parameters ASHA streams on:
   - a 20 ms connection interval (latency 10, supervision timeout 1 s,
     connection event length 7.5 ms)
   - the 2M PHY
   - 167-byte link layer packets

   The changes take effect in the background. For experiments, **ASHA
   connection event length** (1 to 31, in 0.625 ms units) and **ASHA peripheral
   latency** (0 to 23) in the developer settings change this request from the
   next connection. Every connection still starts with
   the parameters in step 1.
   The log shows what was requested, what the controller granted, and the
   values each hearing aid played with. The controller does not report the
   event length it uses.
3. Read ReadOnlyProperties (side, pair, HiSyncId, render delay, codecs) and
   LE_PSM_OUT, and open the audio channel on that PSM.
4. Wait for the 20 ms interval, then tell each hearing aid about the new
   interval (status 2).
5. Write Start to AudioControlPoint, one hearing aid after the other, and
   wait for AudioStatus each time.
   - Start carries the codec, audio type 0, the volume, and whether the other
     side is already streaming.
   - Then tell the side that started first that the other side is connected (status 1).
6. Send one SDU per hearing aid every 20 ms: a sequence counter byte and 160
   bytes of G.722. Both sides of a pair use the same counter, which starts
   at 0.

Fallbacks:

- A controller without the 2M PHY rejects the PHY request, and the stream runs on 1M.
- If the interval does not reach 20 ms within 3 seconds, BlueCaster
  logs a warning and starts anyway.

### Remembering the pair

Once both hearing aids of a pair are connected, BlueCaster saves the pair in
`pairing\hearing_aid_pairs.txt`. The file holds the full HiSyncId and the
address each hearing aid is bonded with. For the file format, see
`crates/stack/bt-store/src/asha_pairs.rs`.

The next time, BlueCaster tries the saved address of the other side first:

- If the hearing aid has a fixed address, BlueCaster connects to it directly.
- If the hearing aid uses private addresses, BlueCaster scans for it and
  recognizes it by its bond.
- If the hearing aid doesn't answer within 2 seconds, BlueCaster searches for
  it by side and HiSyncId for another 2 seconds.

Removing one of the hearing aids from BlueCaster also removes the pair.

### When one of a pair disconnects

1. BlueCaster tells the remaining hearing aid that the other side is gone
   (status 0). The remaining hearing aid's channel stays open. From the next
   frame on, that hearing aid gets both sides mixed.
2. A separate thread searches for the missing hearing aid by its side and
   HiSyncId.
   - Each search takes up to 5 seconds. The pause between two searches grows
     from 2 to 30 seconds.
   - The scan uses little radio time, because the other hearing aid is
     playing.
3. When the hearing aid is back, the thread connects it, opens its audio
   channel and starts it. The Start command tells it that the other side is
   already streaming.
4. BlueCaster tells the remaining hearing aid that the other side is back
   (status 1). Each hearing aid plays its own side again. The returning one
   starts at the current SDU counter, with a new G.722 encoder.

When both hearing aids are gone, the stream ends. With auto-reconnect on,
BlueCaster makes up to 3 attempts to set the stream up again.

### Private addresses

Many hearing aids advertise with a private address that changes every few
minutes. BlueCaster still finds them:

- During a scan, BlueCaster remembers the side and HiSyncId that each hearing
  aid advertises.
- When a saved address no longer appears, BlueCaster connects to the hearing
  aid with the same side and HiSyncId.
- The scan list then shows that hearing aid under its saved entry. A hearing
  aid that changes its address during a scan is listed only once.
- BlueCaster saves the side and HiSyncId of each connected hearing aid in
  `pairing\hearing_aids.txt`, so it still recognizes saved hearing aids
  after a restart.
- After the first pairing, the stored keys also identify the hearing aid's
  new addresses.
- If a hearing aid does not answer at its last seen address within 4 seconds,
  BlueCaster searches for the hearing aid again, because the address may have
  changed. BlueCaster gives up after about 30 seconds in total.
- When BlueCaster closes, it forgets the hearing aids it only saw nearby.

### Send queue

Each hearing aid has a queue of four SDUs (80 ms). When a hearing aid cannot
keep up, BlueCaster drops the oldest SDU, so the sound never falls behind.

### Bimodal

- The hearing aid's encode thread gets a copy of what the A2DP stream captures.
- BlueCaster does not measure the delay between the two paths. Set the delay by ear.
- When the hearing aid disconnects, BlueCaster searches for it every 5 seconds
  while the A2DP stream keeps playing.

## Testing

```
target/release/bluecaster-emu-test "asha/*"
```

This runs 19 cases against emulated hearing aids
(`tools/bluecaster-emu-hearing-aid`). The [test runner note](emu-test-dev.md)
explains how to build the programs. The cases are:

- a pair
- a pair whose volume slider moves during playback
- a pair that switches to another source during playback
- a pair that switches to the sound of one application during playback
  (Windows only)
- a pair whose right hearing aid disconnects during playback and returns after
  3 seconds
- the same with private addresses: the hearing aid returns with a new address
- a pair connected a second time: with fixed addresses, with private
  addresses, and with only one hearing aid nearby (two cases)
- a single hearing aid
- a hearing aid alongside an A2DP sink
- the same while the volume slider moves
- the same, connected a second time after a restart
- a hearing aid that drops its first link (0x3E)
- the same with a new private address after the drop
- a hearing aid that takes a new private address after the scan that found
  it
- a hearing aid that takes a new private address just before BlueCaster
  connects
- a second run without `--asha-volume`, which starts at the volume of the first

Each case checks:

- the start command
- the number of SDUs and their counters
- the tone each hearing aid received
- that every link starts at 20 ms, latency 10 and a 1 s supervision timeout
  (an emulated hearing aid drops every link that does not start at 20 ms)

When one of a pair returns, the case also checks that the other one played
without a gap, which status values it got, and that it played both sides only
while it was alone.

## Not done yet

- **Testing with real hearing aids.** Expect differences in pairing, private
  addresses and connection parameters.
- **Bimodal sides and delay.** The A2DP device still gets both sides. Still to
  do: send the A2DP device only its own side, and measure the delay between
  the two paths.
