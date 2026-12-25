---
title: Building
layout: default
nav_order: 4
---

# Building from Source
{: .no_toc }

## Table of contents
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Requirements

- **Rust** via [rustup](https://rustup.rs/). The first build installs the version this project uses (set in `rust-toolchain.toml`).
- **Visual Studio 2022 or later** (or its Build Tools) with the "Desktop development with C++" workload, because MSVC compiles the C libraries (BTstack, the codecs)
- **Git** (for the submodules)
- **PowerShell 7** (`pwsh`) for `build.ps1` / `build.bat` (`winget install Microsoft.PowerShell`)
- **Python 3.11 or later** for the checks (`tools/check_lang.py`) and the [emulator test](#emu)
- **For ARM64 builds**:
  - The Visual Studio component "MSVC v143 - VS 2022 C++ ARM64 build tools"
  - On an x64 PC, also "C++ Clang Compiler for Windows". rustls' `ring` assembles its ARM64 code with clang; `installer/build-release.ps1` finds Visual Studio's clang automatically.

## Quick Build

```bash
git clone --recursive https://github.com/ThemeHackers/kiku-link.git
cd KikuLink
pwsh ./build.ps1
```

Or double-click `build.bat` in Explorer. `build.bat` runs `build.ps1` and passes its switches on (`build.bat -Test`). Without switches, the console window stays open until you press a key.

`build.ps1` builds the three programs into `target/release/`:

| Program | Role |
|:--------|:-----|
| `kikulink-core.exe` | The resident core: Bluetooth, audio, tray. `kikulink-core.exe --cli` streams without the window |
| `kikulink.exe` | The window |
| `kikulink-driver.exe` | The elevated helper that assigns / restores the WinUSB driver |

{: .note }
Keep all three programs in the same folder.

### Switches

| Switch | Effect |
|:-------|:-------|
| `-Debug` | Dev profile, `target/debug/` |
| `-Test` | Also runs the checks under [Tests](#tests), except `check_layers.py` |
| `-Decoder` | Also builds the decoder tool |
| `-Emu` | Also runs the [emulator test](#emu); `-Emu -Codecs sbc,ldac` tests only these codecs |
| `-Release -Arch x64` or `-Release -Arch arm64` | Runs only the release script, see [Release Packages](#release-packages) |

**Without the script** (what `build.ps1` runs):

```bash
cargo build --release -p kikulink-core-exe -p kikulink-driver -p kikulink-ui
```

## Building on Linux {#linux}

On Linux, you can build the command-line program, `kikulink-core`, and its helper `bluecaster-hci-open`. There is no window. On Ubuntu 24.04 or Debian, install the required packages, then build:

```bash
sudo apt install build-essential cmake pkg-config libpipewire-0.3-dev libclang-dev
cargo build --release -p kikulink-core-exe -p bluecaster-hci-open
```

The tests that capture sound also need the `pipewire`, `pipewire-bin` and `wireplumber` packages. The tests run in their own PipeWire session, separate from your desktop's:

```bash
python3 tools/emu/pipewire_session.py cargo test -p audio-capture --test pipewire -- --test-threads 1
```

Start the program with `target/release/kikulink-core --cli`. The [setup guide](setup#linux) explains how to set up adapter access and choose what to send.

## Building on macOS {#macos}

The app requires macOS 14.6 or later. Install Xcode's command line tools (`xcode-select --install`) and Rust, then build:

```bash
export MACOSX_DEPLOYMENT_TARGET=14.6
cargo build --release -p kikulink-core-exe -p kikulink-ui
```

To package `KikuLink.app` in a `.dmg`, install cargo-about and run the bundle script:

```bash
cargo install cargo-about --locked
sh packaging/macos/build-bundle.sh
```

The `.dmg` is saved in `target/dist`. `installer/README.md` explains signing and what users see when they first open the app.

## If You Already Cloned Without `--recursive`

```bash
git submodule update --init --recursive
```

- Run the command again after a pull that updates a library.
- The build stops when a library under `extern/` is not at the commit listed in `extern/versions.txt`. The error message explains how to build another version anyway.

## Project Structure

```
KikuLink/
├── app/
│   ├── src/
│   │   ├── core/           kikulink-core.exe: resident core, tray, IPC server, --cli
│   │   ├── ui/             kikulink.exe: the window and the tray flyout (GPUI)
│   │   ├── driver/         kikulink-driver.exe: WinUSB assign / restore (elevated)
│   │   └── hci-open/       bluecaster-hci-open: takes over a controller from the kernel (Linux)
│   ├── lang/               Localization (en.json is the source; tools/check_lang.py checks the others)
│   └── resources/          Icon and manifest
├── crates/                 Libraries, one folder per layer
│   ├── audio/              audio-capture, audio-render, audio-devices, audio-driver-proto, pcm-link, resample, test-signal
│   ├── codecs/             codec, codec-api, codec-sbc … codec-g722, a2dp-caps, a2dp-sink, aptx-adaptive (aptX Adaptive encoder), le-game-codec,
│   │                       sbc-voice-sys and the encoders' -sys crates
│   ├── processing/         pipeline, media-queue, le-stream, multi-output, chain-api, spatial-matrix, dsp, speaker-layout
│   ├── profiles/           le-audio, auracast, voice-link, lan-audio, hid-types, hid-input, input-helper, link-api, vendor-control
│   ├── stack/              bt-api, bt-config, bt-store, bt-host, btstack-sys, bt-stack-host, bt-stack, bt-engine, bt-proto
│   ├── transport/          bt-hci, bt-chips, hci-transport, driver-proto, driver-logic, driver-info, hci-open-proto, hci-socket-sys
│   ├── platform/           win-sys, mac-sys, os-api, os-host, ipc, service-trust, session-host, extern-version
│   ├── app/                core (kikulink-core), ui-model and ui-host (the window's logic)
│   └── vendored/           nusb, gpui-pre-windows, accesskit-windows (patched third-party crates)
├── Cargo.toml              Cargo workspace
├── drivers/                KikuLink's own Windows drivers, in development, each a separate workspace
│   ├── kikulink-usb/     USB driver for the Bluetooth adapter
│   └── bluecaster-audio/   Virtual audio cable
├── installer/              Release script, Inno Setup script, updater notes (installer/README.md)
├── packaging/              Linux: udev rule and scripts for adapter access; macOS: app bundle script
├── compat/                 MSVC compatibility headers for the AOSP code
├── docs/                   Documentation (this site)
├── extern/                 Third-party C libraries (git submodules)
│   ├── btstack/            BTstack Bluetooth stack
│   ├── libldac/            AOSP LDAC encoder
│   ├── libopenaptx/        aptX / aptX HD / aptX LL encoder
│   ├── fdk-aac/            Fraunhofer AAC encoder
│   ├── lhdcv5-enc/         LHDC V5 encoder
│   ├── opus/               libopus (Opus encoder)
│   └── ssc-enc/            SSC encoder (Samsung Scalable Codec)
└── tools/
    ├── a2dp_decode/        kikulink_decode: checks / decodes the media stream in an HCI capture (.pklg)
    ├── bluecaster-emu/     Virtual Bluetooth adapters for tests without hardware
    ├── bluecaster-emu-test/ Test runner that replaces emu/run_test.py step by step
    ├── bt-virtual-controller/ Virtual Bluetooth controllers, the library behind bluecaster-emu
    ├── emu/                End-to-end test against a virtual Bluetooth sink (Python)
    ├── linux_sink/         kikulink_sink: measuring A2DP receiver on Linux (Python, Bumble)
    ├── nrf5340-hci/        Firmware that turns an nRF5340 DK into an adapter for Auracast
    ├── sign-update/        Signs the installer for in-app updates
    ├── ui-shot/            Takes screenshots of the window's screens
    ├── check_lang.py       Checks the language files
    └── check_layers.py     Checks the dependencies between the crate layers
```

## Tests

```bash
pwsh tools/check_identity.ps1
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
python tools/check_lang.py
python tools/check_layers.py
```

`tools/check_identity.ps1` fails if an upstream merge brought KikuLink names back into the installer, the settings folder, the service or the window identifier, or anywhere in the app's Rust sources, TypeScript bindings, doc comments or the `app/lang` translations (the legacy WebView2 identifier, the copyright line and the link to the original project are the only exceptions). It also checks that the own-driver contract (`driver-proto`, the `drivers/kikulink-usb` package, its service `KikuLinkUsb` and INF `kikulinkusb.inf`) keeps the KikuLink names, and enforces the unchanged 3.0.x AppId.

`cargo test --workspace` also tests the window. `ui-model` holds the screens' rules, the translations and the formatting, and needs no window to run.

### Screens without a core or an adapter

Start `kikulink.exe` with these environment variables:

| Variable | Effect |
|:---------|:-------|
| `KIKULINK_UI_DEMO` | Path of a JSON file with a snapshot of the core's state. `app/src/ui/src/demo.rs` describes the file |
| `KIKULINK_UI_ROUTE` | Opens one screen |
| `KIKULINK_UI_SIZE` | Sets the window size |

## Release Packages

```powershell
pwsh installer/build-release.ps1 -Arch x64
```

The script writes these files to `target/dist`:

- The installer (`KikuLink-<version>-win64-setup.exe`)
- The portable archive (`.7z`)
- The symbols archive (`.7z`, `.pdb` files kept locally for crash dumps)
- The updater manifest

**Requires** Inno Setup 7.1.0 (`winget install JRSoftware.InnoSetup.7 --version 7.1.0`).

`installer/README.md` covers signing the in-app updates and other details.

## Testing Without Hardware (tools/emu) {#emu}

`tools/emu` streams every codec from KikuLink to a virtual Bluetooth sink on the same PC, with no adapter or headphones.

- Runs on Windows, Linux and macOS. The commands below are for Windows. CI runs only a few SBC and [debug peer](debug-peer) cases on Linux, and only one SBC case on macOS.
- Needs **CMake** (bundled with Visual Studio) for the decoder tool.

```bash
python tools/emu/setup_env.py                       # once: creates tools/emu/.venv with pinned packages
cmake -S tools/a2dp_decode -B build/a2dp_decode     # once: the decoder tool
cmake --build build/a2dp_decode --config Release
cargo build --release -p kikulink-core-exe
python tools/emu/run_test.py                        # every codec and negotiation case
python tools/emu/run_test.py --jobs 8               # same, but 8 cases at a time
```

### How it works

```mermaid
flowchart LR
    subgraph emu["emu_sink.py (Bumble)"]
        c1["Virtual controller 1"] <-->|"in-process link"| c2["Virtual controller 2"]
        c2 <--> sink["A2DP sink"]
    end
    core["kikulink-core.exe<br>--cli"] <-->|"H4 over TCP<br>(127.0.0.1)"| c1
    core -->|"kikulink.pklg"| dec["kikulink_decode"]
    sink -->|"sink.pklg"| dec
```

1. `emu_sink.py` runs two [Bumble](https://github.com/google/bumble) virtual controllers on an in-process link.
   - The sink offers SBC (SBC XQ capable), AAC, aptX, aptX HD, aptX LL, LDAC, LHDC V5, FastStream, Opus, Opus 05, aptX Adaptive and SSC.
2. `run_test.py` runs `kikulink-core.exe --cli` for each codec with development options:
   - `--hci-tcp`: virtual controller instead of WinUSB
   - `--test-tone`: 1 kHz left / 1.5 kHz right instead of system audio
   - `--duration`
   - `--hci-capture`
   - The environment variable `KIKULINK_CONFIG_DIR` points KikuLink at a separate settings folder, so pairing with the virtual sink never touches your real link keys.
3. `kikulink_decode` then checks both HCI captures (the sink side with `--received`).

### When a codec passes

A codec passes when all of these hold:

- the requested codec was negotiated
- `kikulink_decode` finds no problem on the sent side or the received side
- the sink received every media packet and frame KikuLink sent, and at least 90% of the requested audio duration was sent
- the decoded audio is identical on both sides and matches the test tone (except LDAC, LHDC V5 and aptX Adaptive, which have no open-source decoder)

### Options

| Option | Description |
|:-------|:------------|
| `--codecs sbc aac ...` | Test only these codecs (`sbc sbcxq aac aptx aptxhd aptxll ldac lhdcv5 faststream opus opus05`) or negotiation cases (sample rates, low bitpools, SBC frame setups, aptX Adaptive, SSC, ...; `-h` lists them); default: all |
| `--le-audio [case ...]` | Run the LE Audio cases instead (default: all of them) |
| `--auracast [case ...]` | Run the Auracast cases instead (default: all of them) |
| `--scan [case ...]` | Run the device scan cases instead (`eir`, `name-request`, `le-audio`) |
| `--sink [case ...]` | Run the A2DP sink tool cases instead: a simulated phone replays each codec's stream to KikuLink, plus volume, a stream to headphones at the same time, and KikuLink to KikuLink |
| `--link [case ...]` | Run the link cases instead (disconnects, reconnects, connections that the device opens; `-h` lists them) |
| `--voice [case ...]` | Run the headset microphone cases instead (HFP) |
| `--le-pairing [case ...]` | Run the cases that pair one device over both LE and Classic instead |
| `--multi [case ...]` | Run the cases with more than one pair of headphones instead |
| `--asha [case ...]` | Run the hearing aid cases instead |
| `--hid [case ...]` | Run the keyboard and mouse cases instead |
| `--peer [case ...]` | Run the [debug peer](debug-peer) cases instead |
| `--jobs <n>` | Cases to run at a time (default 1) |
| `--duration <s>` | Seconds of streaming per codec (default 5) |
| `--max-packet <bytes>` | Passed to KikuLink (max media packet size, see [Usage](usage)) |
| `--kikulink <exe>` | The core to test (default `target/release/kikulink-core.exe`) |
| `--decoder <exe>` | The decoder tool (default `<build-dir>/a2dp_decode/<config>/kikulink_decode.exe`) |
| `--rust-controller <program>` | Run the cases on the virtual adapters of this `bluecaster-emu` instead of Bumble's (only some cases; `-h` lists them) |
| `--build-dir <dir>`, `--config <cfg>` | Where the decoder tool was built (default `build`, `Release`) |
| `--base-port <port>` | First TCP port (default 9101; LE Audio cases use +100); change it to run several tests at once |
| `--out <dir>` | Output folder (default `tools/emu/out`) |

### Results

- For each codec, `tools/emu/out/<codec>/` holds the captures (`kikulink.pklg`, `sink.pklg`), logs, the `kikulink_decode` reports and the decoded WAV files.
- The exit code is 0 when every codec passed.

{: .note }
The virtual link has no radio. The test checks encoding, packetization, AVDTP / L2CAP signaling and interoperability with an independent Bluetooth stack (Bumble). It does not check radio conditions, timing on real hardware or how real headphones play the audio.

The Bumble packages are test tooling only and are not part of KikuLink (see THIRD_PARTY_LICENSES.md).

### Linux receiver (emu_vhci.py)

`emu_vhci.py` does the same for the Linux Bluetooth stack.

- On Linux, `emu_vhci.py` attaches a virtual adapter to BlueZ through `/dev/vhci`.
- The measuring receiver `tools/linux_sink` then uses that adapter like a real one.
- This tests the receiver without hardware, optionally with lost or held-back media packets (`--drop`, `--stall`).
- See `tools/linux_sink/README.md`.

## Dependencies

Cargo fetches the Rust crates. Their versions are pinned in `Cargo.lock`, and `cargo deny check` checks their licenses.

| Library | Method | Pinned version | License |
|:--------|:-------|:---------------|:--------|
| BTstack | git submodule | v1.8.3-39-g9edb5d82e | BTstack License (BSD-3-Clause-style with a non-commercial clause) |
| Bluedroid SBC codec | encoder ported to Rust; the decoder and the microphone's mSBC codec from BTstack's copy | as in BTstack | Apache-2.0 |
| rijndael | bundled in BTstack (`3rd-party/rijndael`) | as in BTstack | Public domain |
| liblc3 (lc3-google) | bundled in BTstack (`3rd-party/lc3-google`) | as in BTstack | Apache-2.0 |
| micro-ecc | bundled in BTstack (`3rd-party/micro-ecc`) | as in BTstack | BSD-2-Clause |
| libldac (AOSP) | git submodule | android-15.0.0_r36-4-geeee1a3 | Apache-2.0 |
| libopenaptx | git submodule | 0.2.0 (do not update) | LGPL-2.1+ |
| fdk-aac | git submodule | v3.0.0 | FDK AAC License |
| LHDC V5 encoder | git submodule | as pinned | Apache-2.0 |
| libopus | git submodule | v1.6.1 | BSD-3-Clause |
| SSC encoder | git submodule | as pinned | BSD-3-Clause |
| GPUI, Rust crates | Cargo | `Cargo.lock` | MIT / Apache-2.0 and others (`licenses/third-party/rust-crates.txt` in the release) |

{: .warning }
Because BTstack is linked in, any KikuLink you build may only be used and redistributed for personal, non-commercial purposes, even though the KikuLink source code itself is dual-licensed under Apache-2.0 or MIT.

See [THIRD_PARTY_LICENSES.md](https://github.com/ThemeHackers/kiku-link/blob/main/THIRD_PARTY_LICENSES.md) for full license details.
