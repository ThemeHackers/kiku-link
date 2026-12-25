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
cargo build --release -p kikulink-core-exe -p kikulink-emu -p kikulink-emu-peer -p kikulink-emu-test
```

Then run some cases:

```
target/release/kikulink-emu-test --list              # every case, by suite
target/release/kikulink-emu-test "b2b/*"             # no Python needed
target/release/kikulink-emu-test sbc aac "huawei-*"
target/release/kikulink-emu-test "codecs/*" --jobs 8
target/release/kikulink-emu-test "peer/*" --kikulink target/debug/kikulink-core
```

`--help` lists the options. On Windows, add `.exe` to the path after
`--kikulink`.

| Suite | Needs |
|---|---|
| `b2b` | `kikulink-emu` |
| `codecs` | The Python environment and `kikulink_decode` (see [Building](building.md)) |
| `peer` | `kikulink-emu`, `kikulink-emu-peer`, and a debug build of `kikulink-core` for most cases. `share-audio` and `share-classic-audio` also need the Python environment. |
| `hid` | `kikulink-emu`, `kikulink-emu-peer` and Windows. The two `-helper` cases need a debug build. |

The runner looks for `kikulink-core`, `kikulink-emu` and
`kikulink-emu-peer` in its own folder
first, then in `target/release`. In a git worktree without `tools/emu/.venv`,
set `KIKULINK_EMU_VENV` to an existing environment.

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
| Default (`--codecs`) | 199 | 197, suite `codecs` | Python (`emu_sink.py`) |
| `--sink b2b-*` | 3 | 3, suite `b2b` | `kikulink-emu` and a second KikuLink, no Python |
| Other `--sink` cases | 32 | – | |
| `--peer` | 13 | 12, suite `peer` | `kikulink-emu-peer`. The headset of two cases is still Python (`emu_sink.py`). |
| `--le-audio` | 73 | – | |
| `--link` | 40 | – | |
| `--hid` | 25 | 25, suite `hid` | `kikulink-emu-peer`, no Python |
| `--auracast` | 16 | – | |
| `--voice` | 13 | – | |
| `--multi` | 13 | – | |
| `--asha` | 7 | – | |
| `--le-pairing` | 6 | – | |
| `--scan` | 3 | – | |

The thirteenth case of `--peer`, `peer-unit`, runs the unit tests of the Python
peer. For the Rust peer, run
`cargo test -p kikulink-emu-peer -p kikulink-emu-host`. `peer-gamepad` exists
only in the runner.

`--python-peer` runs the `peer` cases with `debug_peer.py`, so you can compare
the two peers.

### Python files to remove

Once the suites `peer` and `hid` are green in CI, `peer_tests.py` and
`peer_scenario.py` in `tools/emu` are no longer needed. Remove the code behind
`--hid` and `--peer` in `run_test.py` at the same time, and the CI step that runs
`run_test.py --peer`.

`debug_peer.py` stays until `kikulink-emu-peer` can open a real adapter, or
until nobody needs that. Then remove it together with:

- The files it uses: `peer/*.py`, `emu_hid.py`, `emu_hid_le.py` and
  `hid_reports.py`. Keep `peer/scenarios/`, which the runner uses.
- The option `--python-peer`

The other suites still need `emu_sink.py`, the rest of `run_test.py` and the
Bumble environment.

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
