---
title: The emulator test runner (developer note)
layout: default
nav_exclude: true
english_only: true
---

# The emulator test runner (developer note)

`bluecaster-emu-test` runs BlueCaster against emulated Bluetooth devices, then
checks what BlueCaster sent and what the device received. The devices are
separate programs that share no code with BlueCaster.

## Running it

Build BlueCaster, the virtual adapters and the runner:

```
cargo build --release -p bluecaster-core-exe -p bluecaster-emu -p bluecaster-emu-headset -p bluecaster-emu-le-headset -p bluecaster-emu-broadcast-sink -p bluecaster-emu-hearing-aid -p bluecaster-emu-peer -p bluecaster-sink -p bluecaster-lea-probe -p bluecaster-emu-test
```

Then run some cases:

```
target/release/bluecaster-emu-test --list              # every case, by suite
target/release/bluecaster-emu-test "b2b/*"
target/release/bluecaster-emu-test sbc aac "huawei-*"
target/release/bluecaster-emu-test "codecs/*" --jobs 8
target/release/bluecaster-emu-test "asha/*" --except asha-new-address
target/release/bluecaster-emu-test "peer/*" --bluecaster target/debug/bluecaster-core
```

`--help` lists the options. On Windows, add `.exe` to the path after
`--bluecaster`.

| Suite | Needs |
|---|---|
| `b2b` | `bluecaster-emu` |
| `codecs` | `bluecaster-emu`, `bluecaster-emu-headset` and `bluecaster_decode` (see [Building](building.md)). The `sbc-agent*` cases, `aac-agent` and `sbcxq-44k-agent` need Windows, `sbc-system-sound` and `sbc-own-device` need Linux. |
| `link`, `scan` | `bluecaster-emu` and `bluecaster-emu-headset`. `link` also needs `bluecaster_decode`, and its case `avrcp-keys-agent` needs Windows. |
| `multi`, `sink` | `bluecaster-emu`, `bluecaster-emu-headset`, `bluecaster-emu-phone` and `bluecaster_decode`. `sink` also needs `bluecaster-emu-broadcast-sink`. |
| `receiver` | `bluecaster-emu` and `bluecaster-sink`. `receiver-auto` does not run on Windows. |
| `voice` | `bluecaster-emu`, `bluecaster-emu-headset` and `bluecaster_decode`. The cases with `agent` in their name need Windows. |
| `peer` | `bluecaster-emu`, `bluecaster-emu-peer`, and a debug build of `bluecaster-core` for most cases. The cases that stream audio, such as `share-audio`, also need `bluecaster-emu-headset`. |
| `hid` | `bluecaster-emu` and `bluecaster-emu-peer`. The `-helper` cases need Windows and a debug build. |
| `le-audio` | `bluecaster-emu`, `bluecaster-emu-le-headset` and `bluecaster_decode`. The four `*-agent` cases need Windows. |
| `le-probe` | `bluecaster-emu` and `bluecaster-lea-probe` |
| `auracast` | `bluecaster-emu`, `bluecaster-emu-broadcast-sink` and `bluecaster_decode` |
| `le-pairing` | `bluecaster-emu` and `bluecaster-emu-headset` |
| `asha` | `bluecaster-emu`, `bluecaster-emu-hearing-aid` and `bluecaster-emu-headset` |
| `stack` | `bluecaster-emu`, `bluecaster-emu-headset`, `bluecaster_decode` and the `host_smoke` example of `bt-stack-host` |
| `window` | A built window, see [The window](#the-window) |
| `usb`, `hci-socket`, `share-linux` | Linux and root, see [Linux's own Bluetooth](#linux-own-bluetooth) |

Building `bluecaster-emu-headset` also builds `bluecaster-emu-phone`. The
runner looks for the other programs in its own folder first, then in
`target/release`. If a program is missing, the runner names it and stops. The
suites in the last three rows are skipped instead.

Each case writes its logs, captures and audio to its own folder under `--out`.
With `--jobs` above 1, a failed case is retried once on its own, because the
load from other cases can cause failures. Files from the first attempt are kept
in a folder ending in `-try1`. The summary names the cases that needed
a second attempt.

## What CI runs {#ci}

The workflow `ci` runs these suites:

| Job | When | Suites |
|---|---|---|
| Emulator short set (Windows) | Pull requests | Some cases of `codecs` and `voice`, all of `b2b`, `hid` and `peer`, except the cases that need a debug build |
| Emulator links and LE (Windows) | Pull requests | All of `link`, `scan`, `multi`, `sink`, `receiver`, `le-audio`, `le-probe`, `auracast`, `le-pairing` and `asha` |
| Emulator end to end (Windows) | Pushes to the main branches, nightly, manual runs | Every suite that runs on Windows, except `window`. Nightly and manual runs also break real cases on purpose to check that they fail, see [Adding a case](#adding-a-case). |
| Check (Windows x64) | Pull requests, pushes to the main branches, nightly, manual runs | `window` |
| Window (Linux) | Pull requests, pushes to the main branches, nightly, manual runs | `window`, except `window-picture` |
| Linux's own Bluetooth | Nightly, manual runs | `usb`, `hci-socket` and `share-linux`, in a virtual machine |
| Check (Linux) | Pull requests, pushes to the main branches, nightly, manual runs | All of `codecs`, `b2b`, `receiver`, `le-probe`, `link`, `scan`, `voice`, `le-audio`, `le-pairing`, `asha`, `stack`, `sink`, `multi`, `auracast`, `hid` and `peer`, except the cases that need Windows |

On Windows, all suites except `stack` use BTstack. On Linux, all suites use
BlueCaster's own Bluetooth stack.

The case `hci-installed` never runs in CI, because it needs an installed helper.

The `macos` workflow runs `codecs/sbc` and the `window` suite on a Mac. This
workflow only runs when you start it manually. For pull requests, `ci` checks
the macOS code with Clippy on Linux (see [Building](building.md#tests)).

## Processes

All programs in a case belong to one group: a job object on Windows, a process
group on Linux and macOS. When the case ends, the runner terminates the whole
group.
This also happens when the runner itself crashes or is killed.

On Windows, the emulated devices run at high priority, because a real device does
not slow down when the PC is busy. BlueCaster runs at normal priority.

If a program is still running 5 seconds after its case ends, the case fails and
the result names the program.

### Audio that starts late {#late-start}

When the test tone starts, or resumes after a voice connection, `bluecaster.log`
shows how long each audio thread took to handle its first audio:

```
test tone: first block 0.4 ms after the start (running 0.2, priority 0.2 ms)
encode thread: first audio 0.7 ms after the start (running 0.2, priority 0.2, set up 0.2, waiting 0.1 ms)
```

The values in parentheses are the time spent on each step:

- **running:** the operating system starts the new thread. If all CPU cores are
  busy, this can take more than 200 ms, for any program. Repeat the case on an idle PC.
- **priority:** the thread asks for a higher priority. On Linux, the thread
  waits up to 50 ms for RealtimeKit, then continues without an answer.
- **set up:** the encode thread prepares its buffers.
- **waiting:** the encode thread waits for audio from the source.

## The emulated headphones

`bluecaster-emu-headset` emulates the headphones. A description in JSON sets
what they offer and how they behave. For example, these headphones offer only
SBC and AAC and report a delay of 150 ms:

```json
{ "codecs": ["sbc", "aac"], "delay_report": 150 }
```

For the full list of fields, see `src/description.rs` in
`tools/bluecaster-emu-headset`. Unknown fields cause an error.

In the tables of cases, short options such as `--delay-report 150` describe the
headphones. `src/headphones.rs` turns them into the description. A case with an
unknown option fails.

The headphones do not decode audio. They record the Bluetooth traffic for
`bluecaster_decode` to check. They also count the audio packets themselves. A
case fails if the count differs from the recording. It also fails if packets are
lost or out of order.

For the suite `link`, the description also covers unusual behavior: headphones that
connect first, open the audio stream themselves, stop responding after a pause,
or collide with BlueCaster when the link is encrypted. For faults in the
adapter, the headphones install a [fault rule](virtual-controller-dev.md)
in their own virtual adapter.

### Their microphone

With `"hands_free": { "codec": "msbc" }`, the headphones have a hands-free
service with CVSD and mSBC. The value `lc3_swb` adds LC3-SWB, and `cvsd` turns
off codec negotiation. Voice connections also require adapters with the
`--sco-buffers` option.

During a voice connection, the headphones send a 1.5 kHz tone. For mSBC and
LC3-SWB, that tone is a set of prepared frames in `src/voice_frames.rs`,
because the headphones have no voice codec. The headphones check the audio that
BlueCaster sends:

- With CVSD, 90% of the last 3 seconds must be the test tone. The runner also
  checks the received voice data (`sink.pklg`): the tone must be unbroken from
  its first sound to its last. Up to two silent gaps are allowed, because a busy
  PC can cause them. `cvsd-roundtrip` skips this check because its voice link
  closes during the test.
- With mSBC and LC3-SWB, the frame headers must be in sequence. At most 2% may
  be wrong.

The headphones print the result every second in a line that starts with
`HFP rx:`.

Noise suppression would remove a steady tone, so the
`cvsd-noise-suppression` case uses a different microphone sound: synthetic speech
with pauses and constant background noise (`src/speech.rs`). The runner checks
that BlueCaster keeps the speech and makes the noise in the pauses much quieter.

## The emulated phone

`bluecaster-emu-phone` finds BlueCaster, pairs with it and plays audio to the
A2DP sink tool. The phone has no encoder. The runner first runs a case of the suite
`codecs` and takes the encoded audio from the headphones' recording. The phone
then sends the same packets at the stream's average pace. If the codec case fails, the
`sink` case fails too, and the result gives that reason.

The runner calculates the pace from the timestamps in the recording. The emulated
devices read the system time only once, when a recording starts, and use a
monotonic clock from then on. Changing the system time during a test therefore
does not affect the pace.

## The measuring receiver

In the suite `receiver`, BlueCaster streams to
[`bluecaster-sink`](advanced.md#receiver) and reads its statistics. The packets
that BlueCaster sent, the packets that the receiver counted, and the numbers
that BlueCaster read must match. The receiver must also find no errors in the
stream. Dropouts do not count, because a busy PC can cause them. If the system
has a decoder library for the codec, the runner checks the test tone too.

`receiver-auto` finds the receiver with a broadcast. On Windows, this would open
a firewall prompt, so the case is skipped there.

## The LE Audio probe {#le-probe}

In the suite `le-probe`, BlueCaster streams to
[`bluecaster-lea-probe`](../tools/bluecaster-lea-probe/README.md), which records
the setup and the SDUs. The recorded SDUs must be the ones in BlueCaster's own
capture. `probe-game` then sends them again with `--le-replay` and compares both
recordings. `probe-again` restarts both programs, the probe without its
microphone. The probe must still know BlueCaster and report that the services
changed.

## The emulated LE Audio headphones

`bluecaster-emu-le-headset` emulates a headset, one earbud or a mono headset.
Its options set what the device supports and which problems it simulates. To list
them, use `--help`. In the runner, `src/le_audio/devices.rs` converts the
options in the table of cases to these options. Adapter problems, such as
a refused stream, are [faults](virtual-controller-dev.md#control-channel) that the runner installs
in the virtual controller.

With `--microphone`, the headphones send a 1 kHz tone back to BlueCaster. The
runner looks for the tone in the WAV file that BlueCaster writes. It also
compares the number of audio packets at each step.

With `--sony-quality`, the headphones have the connection quality setting of
Sony earbuds. A change ends the link. The case `sony-quality` changes the
setting over IPC and checks that the stream comes back with the new mode. It
uses `--le-app`, which streams as the app does. The other LE Audio cases use the
command line's own flow.

With `--set`, the headphones belong to a coordinated set, like a pair of
earbuds. With `--set-change`, they change the set's key, its size or their rank
while they are connected. With `--volume`, they have a volume that BlueCaster and simulated buttons
can change.

With `--client`, the headphones use one of BlueCaster's own services, for
example to pause a media player or accept a call. The option takes a list of
steps, such as `read`, `subscribe` and `ask`. The headphones print the raw
values in hexadecimal. In the runner, `src/le_audio/scripts.rs` writes the steps
and decodes the values. `src/le_audio/services.rs` checks the values.

A case fails if BlueCaster sends audio data too late for its interval. Heavy
load on the PC can cause this. If a case fails only for this reason and
`--jobs` is 1, the runner retries it once.

A busy disk can hold up a single write for a second or more. BlueCaster does not
wait for the disk while it streams: the runner writes BlueCaster's log file, and
separate threads write the captures and the trace of the shared adapter. The
emulated devices still write their own files, so put the `--out` folder on an SSD.

## The emulated Auracast receiver

`bluecaster-emu-broadcast-sink` listens to one Auracast broadcast. With
`--follow`, it picks the broadcast whose name ends with the given text. With
`--assisted`, it waits until an Auracast assistant tells it which broadcast and which streams to
play.

The receiver prints the broadcast's announcements and the amount of audio data
it received. The runner decodes each receiver's capture with
`bluecaster_decode --broadcast` and checks that every stream contains its part of
the test tone.

The receiver also prints a checksum of one audio packet from every stream.
Streams that carry the same channel must have the same checksum, and the left
and right checksums must differ.

A case fails if BlueCaster sends audio data too late, as described above.

## Adding a case

The cases are in `tools/bluecaster-emu-test/src/suites`. For the suites
`codecs`, `link` and `multi`, add a row to the table (`codec_table.rs`,
`link_table.rs`, `multi_table.rs`).

Each case becomes a `Case` value (`src/case.rs`). It defines the programs to
start, when to stop them, and what to check. `src/suites/b2b.rs` is the shortest example.

The runner's own tests are in `tests/broken_cases.rs`. They run cases that must
fail and check the reason for each failure. If you add a check, add a case there that breaks it.
These tests use a stand-in for BlueCaster and need no Bluetooth stack. One more test breaks real cases:

```
BLUECASTER_EMU_TEST_ARGS="--bluecaster PATH --controllers PATH --decoder PATH" \
    cargo test -p bluecaster-emu-test --test broken_cases -- --ignored --nocapture
```

## BlueCaster's own Bluetooth stack

The `stack` suite tests `bt-stack-host` without the rest of BlueCaster. The
`host_smoke` example connects to the emulated headphones and plays SBC. Build it
first:

```
cargo build --release -p bt-stack-host --example host_smoke
target/release/bluecaster-emu-test "stack/*"
```

In the `stack-busy` case, the PC's virtual adapter reports Realtek as its
manufacturer, and the stream is set up as one that needs most of the radio time. The case checks
that page scan is off only while the stream plays, and that the stack asks for a
short poll interval.

The `chip-probe` and `chip-script` cases run `bluecaster-core` with `--probe` and
`--script`. They use the stack the core runs on: BTstack on Windows, unless
`BLUECASTER_STACK=rust` is set, and BlueCaster's own stack elsewhere.

## Sound from PipeWire

On Linux, the cases `sbc-system-sound` and `sbc-own-device` play the test tone
in another program and let BlueCaster capture it. They run in a separate PipeWire
session, so they do not affect your desktop's sound. They need the packages
`pipewire`, `pipewire-bin` and `wireplumber`.

`bluecaster-emu-pipewire` runs any command in such a session:

```
cargo build --release -p bluecaster-emu-test
target/release/bluecaster-emu-pipewire cargo test -p audio-capture -p audio-render --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p audio-devices --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p bluecaster-core --test pipewire_volume -- --test-threads 1
```

## The window

The `window` suite opens BlueCaster's window on your desktop, so it runs only with
the `--window` option:

```
target/release/bluecaster-emu-test "window/*" --window path/to/copy/bluecaster
```

First, copy the window's executable to a folder that does not contain
`bluecaster-core`. Otherwise the window may start that core instead of finding the one under test.

The window must find a running core, and start one if there is none.
`window-picture` also takes a screenshot. That case needs a window built with
the `ui-shot` feature. On macOS, the menu bar icon is checked too, as far as the
system allows it.

## Linux's own Bluetooth {#linux-own-bluetooth}

These suites use the Bluetooth drivers of the system they run on. They run only
on Linux, as root, and with the `--system` option:

| Suite | What it tests |
|---|---|
| `usb` | Voice connections, the debug peer and the LE Audio probe on a USB adapter, including one that needs firmware |
| `hci-socket` | BlueCaster on an adapter that the system's driver controls, with the helper `bluecaster-hci-open`. `hci-receiver` and `hci-probe` run `bluecaster-sink` and `bluecaster-lea-probe` on such an adapter. |
| `share-linux` | Sharing the adapter with the system ([sharing note](shared-radio-dev.md#linux)) |

The adapter is an emulated USB adapter that the runner attaches to the kernel.

{: .warning }
These suites load kernel modules and take over the system's Bluetooth. Run them
in a virtual machine.

Two scripts start such a machine with QEMU. Each one lists what it needs at the
top of the file:

```
sudo tools/emu/hci_socket_test.sh                       # suites usb and hci-socket
sudo ROOT=/path/to/system tools/emu/share_linux_test.sh
```

`hci_socket_test.sh` is for WSL's kernel. On a regular distribution kernel,
such as Ubuntu's, use `share_linux_test.sh` for all three suites, as CI does:

```
sudo tools/emu/share_linux_test.sh 'usb/*' 'hci-socket/*'
sudo tools/emu/share_linux_test.sh
```

## Good to know

- In the four `*-agent` cases of the `le-audio` suite, the runner accepts up to
  1 second of silence at the start. The virtual controllers connect so quickly
  that the stream starts before the session agent is ready. For the same reason,
  `mic.wav` may lack audio that the headphones sent before the agent was ready.
- In the `mcp-*` cases, the headphones wait 1.5 seconds before they use the media
  player. In two of these cases, the player runs in the session agent, which
  must be ready first.
- In `msbc-reopen`, the headphones report a few out-of-sequence frames. BTstack
  fills the controller's 8 buffers with silence before the encoder starts. The
  check ignores only the silence before the first voice connection.
- The `b2b` cases continue if the receiver never reports that it is ready.
- The `peer` cases always run one at a time.
- With a release build, a `peer` case that needs a debug build is skipped, or
  fails if you requested the case by name.
- A run passes even if every case is skipped.
