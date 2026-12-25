---
title: The emulator test runner (developer note)
layout: default
nav_exclude: true
english_only: true
---

# The emulator test runner (developer note)

`bluecaster-emu-test` runs BlueCaster against emulated Bluetooth devices, then
checks what BlueCaster sent and what the device received. It is written in Rust
and will replace `tools/emu/run_test.py` suite by suite. Until then, both exist.

## Running it

Build BlueCaster, the virtual adapters and the runner:

```
cargo build --release -p bluecaster-core-exe -p bluecaster-emu -p bluecaster-emu-test
```

Then run some cases:

```
target/release/bluecaster-emu-test --list              # every case, by suite
target/release/bluecaster-emu-test "b2b/*"             # no Python needed
target/release/bluecaster-emu-test sbc aac "huawei-*"
target/release/bluecaster-emu-test "codecs/*" --jobs 8
target/release/bluecaster-emu-test "peer/*" --bluecaster target/debug/bluecaster-core
```

`--help` lists the options. On Windows, add `.exe` to the path after
`--bluecaster`.

| Suite | Needs |
|---|---|
| `b2b` | `bluecaster-emu` |
| `codecs` | The Python environment and `bluecaster_decode` (see [Building](building.md)) |
| `peer` | The Python environment, and a debug build of `bluecaster-core` for most cases |

The runner looks for `bluecaster-core` and `bluecaster-emu` in its own folder
first, then in `target/release`. In a git worktree without `tools/emu/.venv`,
set `BLUECASTER_EMU_VENV` to an existing environment.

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

## Adding a case

Until `run_test.py` is gone, add codec cases to both programs: to its tables, and
to `tools/bluecaster-emu-test/src/suites/codec_table.rs`. The test
`python_table.rs` compares the two and lists every difference.

Other cases are `Case` values (`src/case.rs`). Each one defines the programs to
start, when to stop them, and what to check. `src/suites/b2b.rs` is the shortest example.

The runner's own tests are in `tests/broken_cases.rs`. They run cases that must
fail and check the reason for each failure. If you add a check, add a case there that breaks it.
These tests use a stand-in for BlueCaster and need neither Python nor a
Bluetooth stack. One more test breaks real cases:

```
BLUECASTER_EMU_TEST_ARGS="--bluecaster PATH --controllers PATH --decoder PATH" \
    cargo test -p bluecaster-emu-test --test broken_cases -- --ignored --nocapture
```

## Porting status

| `run_test.py` | Cases | In the runner | Devices |
|---|---|---|---|
| Default (`--codecs`) | 199 | 197, suite `codecs` | Python (`emu_sink.py`) |
| `--sink b2b-*` | 3 | 3, suite `b2b` | `bluecaster-emu` and a second BlueCaster, no Python |
| Other `--sink` cases | 32 | – | |
| `--peer` | 13 | 10, suite `peer` | Python (`debug_peer.py`) |
| `--le-audio` | 73 | – | |
| `--link` | 40 | – | |
| `--hid` | 25 | – | |
| `--auracast` | 16 | – | |
| `--voice` | 13 | – | |
| `--multi` | 13 | – | |
| `--asha` | 7 | – | |
| `--le-pairing` | 6 | – | |
| `--scan` | 3 | – | |

The three `share-classic-*` cases of `--peer` have not been ported yet.

`sbc-system-sound` and `sbc-own-device` are listed but always skipped. They play
audio through PipeWire on Linux, which the runner does not support yet.

## Behavior kept from `run_test.py`

The checks and their limits are the same as in Python, including these details:

- The `b2b` cases accept up to 5 packets that were sent but not decoded. They
  also continue if the receiver never reports that it is ready.
- `airpods-other-vendor` and `airpods-developer-off` search for `(?m)^Buds:` as
  plain text, so that check can never fail.
- The `peer` cases always run one at a time.
- With a release build, a `peer` case that needs a debug build is skipped, or
  fails if you requested the case by name.
- A run passes even if every case is skipped.
