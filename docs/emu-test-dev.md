---
title: The emulator test runner (developer note)
layout: default
nav_exclude: true
english_only: true
---

# The emulator test runner (developer note)

`kikulink-emu-test` runs KikuLink against emulated Bluetooth devices, then
checks what KikuLink sent and what the device received. It is written in Rust
and will replace `tools/emu/run_test.py` suite by suite. Until then, both exist.

## Running it

Build KikuLink, the virtual adapters and the runner:

```
cargo build --release -p kikulink-core-exe -p kikulink-emu -p kikulink-emu-headset -p kikulink-emu-le-headset -p kikulink-emu-hearing-aid -p kikulink-emu-peer -p kikulink-emu-test
```

Then run some cases:

```
target/release/kikulink-emu-test --list              # every case, by suite
target/release/kikulink-emu-test "b2b/*"
target/release/kikulink-emu-test sbc aac "huawei-*"
target/release/kikulink-emu-test "codecs/*" --jobs 8
target/release/kikulink-emu-test "peer/*" --kikulink target/debug/kikulink-core
```

`--help` lists the options. On Windows, add `.exe` to the path after
`--kikulink`.

| Suite | Needs |
|---|---|
| `b2b` | `kikulink-emu` |
| `codecs` | `kikulink-emu`, `kikulink-emu-headset` and `kikulink_decode` (see [Building](building.md)) |
| `peer` | `kikulink-emu`, `kikulink-emu-peer`, and a debug build of `kikulink-core` for most cases. The cases that stream audio, such as `share-audio`, also need `kikulink-emu-headset`. |
| `hid` | `kikulink-emu`, `kikulink-emu-peer` and Windows. The two `-helper` cases need a debug build. |
| `le-audio` | `kikulink-emu`, `kikulink-emu-le-headset` and `kikulink_decode`. `stereo-agent` needs Windows. |
| `le-pairing` | `kikulink-emu` and `kikulink-emu-headset` |
| `asha` | `kikulink-emu`, `kikulink-emu-hearing-aid` and `kikulink-emu-headset` |

None of the suites needs Python. The runner looks for the other programs in its
own folder first, then in `target/release`.

To compare the results with the old Python devices, run the cases with
`--python-headset` or `--python-peer`. These options need the Python environment. In a git worktree without `tools/emu/.venv`, set
`KIKULINK_EMU_VENV` to an existing environment.

Each case writes its logs, captures and audio to its own folder under `--out`.
With `--jobs` above 1, a failed case is retried once on its own, because the
load from other cases can cause failures. Files from the first attempt are kept
in a folder ending in `-try1`. The summary names the cases that needed
a second attempt.

## Processes

All programs in a case belong to one group: a job object on Windows, a process
group on Linux and macOS. When the case ends, the runner terminates the whole
group.
This also happens when the runner itself crashes or is killed.

If a program is still running 5 seconds after its case ends, the case fails and
the result names the program. `run_test.py` does not check this.

## The emulated headphones

`kikulink-emu-headset` emulates the headphones. A description in JSON sets
what they offer and how they behave. For example, these headphones offer only
SBC and AAC and report a delay of 150 ms:

```json
{ "codecs": ["sbc", "aac"], "delay_report": 150 }
```

For the full list of fields, see `src/description.rs` in
`tools/kikulink-emu-headset`. Unknown fields cause an error.

The runner builds the description from the arguments in `codec_table.rs`. These
are the same arguments that `emu_sink.py` takes. `src/headphones.rs` translates
them. A case with an unknown argument fails.

The headphones do not decode audio. They record the Bluetooth traffic for
`kikulink_decode` to check. They also count the audio packets themselves. A
case fails if the count differs from the recording. It also fails if packets are
lost or out of order.

## The emulated LE Audio headphones

`kikulink-emu-le-headset` emulates a headset, one earbud or a mono headset.
Its options set what the device supports and which problems it simulates. To list
them, use `--help`. In the runner, `src/le_audio/devices.rs` translates the
arguments of `emu_le_audio_sink.py` into these options. Adapter problems, such as
a refused stream, are [faults](virtual-controller-dev.md#control-channel) that the runner installs
in the virtual controller.

A case fails if KikuLink sends audio data too late for its interval. Heavy
load on the PC can cause this. If a case fails only for this reason and
`--jobs` is 1, the runner retries it once.

## Adding a case

Until `run_test.py` is gone, add codec cases to both programs: to its tables, and
to `tools/kikulink-emu-test/src/suites/codec_table.rs`. The test
`python_table.rs` compares the two and lists every difference.

Other cases are `Case` values (`src/case.rs`). Each one defines the programs to
start, when to stop them, and what to check. `src/suites/b2b.rs` is the shortest example.

The runner's own tests are in `tests/broken_cases.rs`. They run cases that must
fail and check the reason for each failure. If you add a check, add a case there that breaks it.
These tests use a stand-in for KikuLink and need neither Python nor a
Bluetooth stack. One more test breaks real cases:

```
KIKULINK_EMU_TEST_ARGS="--kikulink PATH --controllers PATH --decoder PATH" \
    cargo test -p kikulink-emu-test --test broken_cases -- --ignored --nocapture
```

## Porting status

| `run_test.py` | Cases | In the runner | Devices |
|---|---|---|---|
| Default (`--codecs`) | 199 | 197, suite `codecs` | `kikulink-emu-headset`, no Python |
| `--sink b2b-*` | 3 | 3, suite `b2b` | `kikulink-emu` and a second KikuLink, no Python |
| Other `--sink` cases | 32 | – | |
| `--peer` | 21 | 20, suite `peer` | `kikulink-emu-peer` and `kikulink-emu-headset`, no Python |
| `--le-audio` | 73 | 26, suite `le-audio` | `kikulink-emu-le-headset`, no Python |
| `--link` | 40 | – | |
| `--hid` | 25 | 25, suite `hid` | `kikulink-emu-peer`, no Python |
| `--auracast` | 16 | – | |
| `--voice` | 13 | – | |
| `--multi` | 13 | – | |
| `--asha` | 7 | 7, suite `asha` | `kikulink-emu-hearing-aid`, no Python |
| `--le-pairing` | 6 | 6, suite `le-pairing` | `kikulink-emu-headset`, no Python |
| `--scan` | 3 | – | |

The remaining case of `--peer`, `peer-unit`, runs the unit tests of the Python
peer. For the Rust peer, run
`cargo test -p kikulink-emu-peer -p kikulink-emu-host`. `peer-gamepad` exists
only in the runner.

The other 47 cases of `--le-audio` need features that
`kikulink-emu-le-headset` does not have yet:

| Cases | Missing feature |
|---|---|
| `mic-*` (9) | Microphone streams |
| `csip-*` (8) | Sets of two earbuds |
| `mcp-*` (8) and `ccp-*` (4) | Reading and controlling media and calls on the PC |
| `tmap-*` and `gmap-*` (7) | The roles for telephony, media and gaming |
| `vcp-*` (6) | Volume control |
| `gatt-*` (5) | Services that change, and a device that does not respond |

`--auracast` needs broadcast support in the virtual controller and an emulated
device that receives broadcasts.

### Python files to remove

The suites `peer` and `hid` cover everything that `run_test.py --peer` and
`run_test.py --hid` check, except `peer-unit`. CI no longer runs either option.

You can remove these now:

- `peer_scenario.py`. `kikulink-emu-scenario` replaces it. Only a comment in
  `debug_peer.py` still mentions it.
- The code behind `--hid` in `run_test.py`: everything from `HID_ADDRESS` to
  `main_hid`, except `run_cli`, which `asha_tests.py` uses, and the
  `PASSKEY_LINE` that `run_cli` needs. `peer_tests.py` uses `parse_hid_line`, so remove the code behind `--peer` first or keep that function.
- The code behind `--peer` in `run_test.py`, and `peer_tests.py` except for
  `start_peer` and `HEADSET_ADDRESS`. `share_linux_test.py` imports these two, so
  move them there first. Then remove `peer_tests.py` completely.

When you remove `--hid` and `--peer`, also remove them from `building.md` and its
translations, `hid-host-dev.md`, `virtual-controller-dev.md` and `debug-peer.md`.

The suites `le-pairing` and `asha` replace the following code, so you can
remove it too:

- `asha_tests.py` and `g722.py`, with the option `--asha` in `run_test.py`
- `emu_asha.py`, with `--asha` and `--asha-out` in `emu_sink.py`
- The code behind `--le-pairing` in `run_test.py`

When you remove them, also remove `tests/python_le_tables.rs` in
`kikulink-emu-test`, except for its LE Audio part.

Keep these for now:

- `debug_peer.py` and all of `peer/*.py`. `share_linux_test.py` starts the Python peer
  and uses `peer/keys.py`. The option `--python-peer` and the
  [steps for a real adapter](debug-peer.md#using-a-real-adapter-or-a-second-pc) need them too.
- `emu_hid.py` and `emu_hid_le.py`. `peer/device.py` imports parts of both.
- `hid_reports.py`. `peer/keys.py` and the two files above import it.

Remove these files together once `share_linux_test.py` uses
`kikulink-emu-peer`. `kikulink-emu-peer` must also be able to open a real
adapter, unless nobody needs that. Remove the option `--python-peer` at the same
time. Keep `peer/scenarios/`, which the runner uses.

In the suite `codecs`, `sbc-system-sound` and `sbc-own-device` still need
`run_test.py`.

The suites that are not ported still need `emu_sink.py`, `emu_headset2.py`, the
rest of `run_test.py` and the Bumble environment. LE Audio and Auracast still need
`emu_le_audio_sink.py`, `le_audio/` and `le_audio_tests/`. These features of
`emu_sink.py` are not ported to Rust yet:

- Calls and the microphone (`--hfp`, `--phone`), for `--voice`
- Links that fail or connect at a bad moment, such as `--opens-a2dp`,
  `--pages-first` and `--hangs-after-suspend`, for `--link`
- Noise control and equalizer settings (`--sony-nc`, `--sony-eq`,
  `--earfun-nc`, `--tozo`) and buttons (`--avrcp-key`)
- The names that a device scan finds, for `--scan`

`emu_headset2.py` is the second headset of `--multi`. Once the runner supports
`--multi`, a second `kikulink-emu-headset` can replace it.

`sbc-system-sound` and `sbc-own-device` are listed but always skipped. They play
audio through PipeWire on Linux, which the runner does not support yet.

## Behavior kept from `run_test.py`

The checks and their limits are the same as in Python, with one exception: in
the `b2b` cases, the receiver must decode every packet that was sent. Python
accepts up to 5 missing packets.

These details are also the same:

- The `b2b` cases continue if the receiver never reports that it is ready.
- `airpods-other-vendor` and `airpods-developer-off` search for `(?m)^Buds:` as
  plain text, so that check can never fail.
- The `peer` cases always run one at a time.
- With a release build, a `peer` case that needs a debug build is skipped, or
  fails if you requested the case by name.
- A run passes even if every case is skipped.
