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
- **Python 3.11 or later** for the checks (`tools/check_lang.py`)
- **For ARM64 builds**:
  - The Visual Studio component "MSVC v143 - VS 2022 C++ ARM64 build tools"
  - On an x64 PC, also "C++ Clang Compiler for Windows". rustls' `ring` assembles its ARM64 code with clang; `installer/build-release.ps1` finds Visual Studio's clang automatically.

## Quick Build

```bash
git clone --recursive https://github.com/SeiyaFunaokaJP/BlueCaster.git
cd BlueCaster
pwsh ./build.ps1
```

Or double-click `build.bat` in Explorer. `build.bat` runs `build.ps1` and passes its switches on (`build.bat -Test`). Without switches, the console window stays open until you press a key.

`build.ps1` builds the three programs into `target/release/`:

| Program | Role |
|:--------|:-----|
| `bluecaster-core.exe` | The resident core: Bluetooth, audio, tray. `bluecaster-core.exe --cli` streams without the window |
| `bluecaster.exe` | The window |
| `bluecaster-driver.exe` | The elevated helper that assigns an adapter's driver and restores the previous one: WinUSB by default, or BlueCaster's own driver with `--method driver`. Its [`audio-cable` commands](virtual-audio-driver-dev#commands-of-bluecasters-helper) manage BlueCaster's own virtual audio cables, which are still experimental |

{: .note }
Keep all three programs in the same folder.

`bluecaster-driver.exe assign <instance-id> --method driver` needs BlueCaster's own driver package in a `driver` folder next to the program. `build.ps1` does not build this package. The [developer note](driver-method-dev) describes the driver, which is still experimental.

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
cargo build --release -p bluecaster-core-exe -p bluecaster-driver -p bluecaster-ui
```

## Building on Linux {#linux}

On Linux, you can build the window (`bluecaster`), the command-line program (`bluecaster-core`) and its helper (`bluecaster-hci-open`). The window has not been tested on a real Linux desktop yet. On Ubuntu 24.04 or Debian, install the required packages, then build:

```bash
sudo apt install build-essential cmake pkg-config libpipewire-0.3-dev libclang-dev \
    libwayland-dev libxkbcommon-x11-dev libfontconfig-dev fonts-dejavu-core
cargo build --release -p bluecaster-ui -p bluecaster-core-exe -p bluecaster-hci-open
```

The tests that capture and play sound also need the `pipewire`, `pipewire-bin` and `wireplumber` packages. The tests run in their own PipeWire session, separate from your desktop's:

```bash
cargo build --release -p bluecaster-emu-test
target/release/bluecaster-emu-pipewire cargo test -p audio-capture -p audio-render --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p audio-devices --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p bluecaster-core --test pipewire_volume -- --test-threads 1
```

Open the window with `target/release/bluecaster`. Closing the window does not stop the audio. To quit BlueCaster, run `target/release/bluecaster-core --quit`.

To use BlueCaster from the command line instead, run `target/release/bluecaster-core --cli`. The [setup guide](setup#linux) explains how to set up adapter access and choose what to send.

To add BlueCaster to the app menu, build and install the [Debian packages](setup#linux-package).

## Building on macOS {#macos}

The app requires macOS 14.6 or later. Install Xcode's command line tools (`xcode-select --install`) and Rust, then build:

```bash
export MACOSX_DEPLOYMENT_TARGET=14.6
cargo build --release -p bluecaster-core-exe -p bluecaster-ui
```

To package `BlueCaster.app` in a `.dmg`, install cargo-about and run the bundle script:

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
BlueCaster/
├── app/
│   ├── src/
│   │   ├── core/           bluecaster-core.exe: resident core, tray, IPC server, --cli
│   │   ├── ui/             bluecaster.exe: the window and the tray flyout (GPUI)
│   │   ├── driver/         bluecaster-driver.exe: adapter driver assign / restore, virtual audio cables (elevated)
│   │   └── hci-open/       bluecaster-hci-open: takes over a controller from the kernel (Linux)
│   ├── lang/               Localization (en.json is the source; tools/check_lang.py checks the others)
│   └── resources/          Icon and manifest
├── crates/                 Libraries, one folder per layer
│   ├── audio/              audio-capture, audio-render, audio-devices, audio-driver-proto, pcm-link, resample, test-signal
│   ├── codecs/             codec, codec-api, codec-sbc … codec-g722, a2dp-caps, a2dp-sink, aptx-adaptive (aptX Adaptive encoder), le-game-codec,
│   │                       sbc-voice-sys and the encoders' -sys crates
│   ├── processing/         pipeline, media-queue, le-stream, multi-output, chain-api, spatial-matrix, dsp, speaker-layout
│   ├── profiles/           le-audio, auracast, voice-link, lan-audio, hid-types, hid-input, hid-bridge, input-helper, link-api, vendor-control
│   ├── stack/              bt-api, bt-config, bt-store, bt-host, btstack-sys, bt-stack-host, bt-stack, bt-engine, bt-proto
│   ├── transport/          bt-hci, bt-chips, hci-transport, driver-proto, driver-logic, driver-info, hci-open-proto, hci-socket-sys
│   ├── platform/           win-sys, mac-sys, linux-sys, os-api, os-host, ipc, service-trust, session-host, extern-version
│   ├── app/                core (bluecaster-core), ui-model and ui-host (the window's logic)
│   └── vendored/           nusb, gpui-pre-windows, accesskit-windows (patched third-party crates)
├── Cargo.toml              Cargo workspace
├── drivers/                BlueCaster's own Windows drivers, in development, each a separate workspace
│   ├── bluecaster-usb/     USB driver for the Bluetooth adapter
│   └── bluecaster-audio/   Virtual audio cable
├── installer/              Release script, Inno Setup script, updater notes (installer/README.md)
├── packaging/              Linux: Debian package script, desktop and service files, udev rule, scripts for adapter access; macOS: app bundle script
├── compat/                 MSVC compatibility headers for the AOSP code
├── docs/                   Documentation (this site)
├── extern/                 Third-party C libraries (git submodules)
│   ├── btstack/            BTstack Bluetooth stack
│   ├── libldac/            AOSP LDAC encoder
│   ├── libopenaptx/        aptX / aptX HD / aptX LL encoder
│   ├── fdk-aac/            Fraunhofer AAC encoder
│   ├── lhdcv5-enc/         LHDC V5 encoder
│   ├── opus/               libopus (Opus encoder)
│   ├── ssc-enc/            SSC encoder (Samsung Scalable Codec)
│   └── libldacdec/         LDAC decoder
└── tools/
    ├── a2dp_decode/        bluecaster_decode: checks / decodes the media stream in an HCI capture (.pklg)
    ├── bluecaster-emu/     Virtual Bluetooth adapters for tests without hardware
    ├── bluecaster-emu-*/   Emulated Bluetooth devices, and the test runner (bluecaster-emu-test)
    ├── bluecaster-lea-probe/ Poses as LE Audio headphones and records what a source sets up and sends
    ├── bluecaster-sink/   Measuring A2DP receiver for a second PC running Linux
    ├── bt-virtual-controller/ Virtual Bluetooth controllers, the library behind bluecaster-emu
    ├── emu/                Scenarios and virtual machine scripts for the emulator tests
    ├── nrf5340-hci/        Firmware that turns an nRF5340 DK into an adapter for Auracast
    ├── sign-update/        Signs the installer for in-app updates
    ├── ui-shot/            Takes screenshots of the window's screens
    ├── check_docs.py       Checks the links and the translations of docs/
    ├── check_lang.py       Checks the language files
    ├── check_layers.py     Checks the dependencies between the crate layers
    ├── check_lproj.py      Checks the permission texts of the macOS app
    └── check_macos.sh      Checks the macOS code on Linux
```

## Tests

```bash
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
python tools/check_docs.py
python tools/check_lang.py
python tools/check_layers.py
python tools/check_lproj.py
```

`cargo test --workspace` also tests the window. `ui-model` holds the screens' rules, the translations and the formatting, and needs no window to run.

On Linux or in WSL, `sh tools/check_macos.sh` checks the macOS code with Clippy, so you don't need a Mac. CI runs this script on every pull request.

### Screens without a core or an adapter

Start `bluecaster.exe` with these environment variables:

| Variable | Effect |
|:---------|:-------|
| `BLUECASTER_UI_DEMO` | Path of a JSON file with a snapshot of the core's state. `app/src/ui/src/demo.rs` describes the file |
| `BLUECASTER_UI_ROUTE` | Opens one screen |
| `BLUECASTER_UI_SIZE` | Sets the window size |

## Release Packages

```powershell
pwsh installer/build-release.ps1 -Arch x64
```

The script writes these files to `target/dist`:

- The installer (`BlueCaster-<version>-win64-setup.exe`)
- The portable zip
- The symbols zip (`.pdb` files, for crash dumps)
- The updater manifest

**Requires** Inno Setup 7.1.0 (`winget install JRSoftware.InnoSetup.7 --version 7.1.0`).

`installer/README.md` covers signing the in-app updates and other details.

## Testing Without Hardware {#emu}

`bluecaster-emu-test` streams audio from BlueCaster to emulated headphones on the same PC. You don't need a Bluetooth adapter or headphones.

- It runs on Windows, Linux and macOS. The commands below are for Windows.
- Building the decoder tool requires **CMake**, which comes with Visual Studio.

```bash
cmake -S tools/a2dp_decode -B build/a2dp_decode     # once: the decoder tool
cmake --build build/a2dp_decode --config Release
cargo build --release -p bluecaster-core-exe -p bluecaster-emu -p bluecaster-emu-headset -p bluecaster-emu-test
target/release/bluecaster-emu-test "codecs/*"             # every codec
target/release/bluecaster-emu-test "codecs/*" --jobs 8    # the same, 8 cases at a time
target/release/bluecaster-emu-test sbc ldac               # only these cases
```

### How it works

```mermaid
flowchart LR
    subgraph emu["bluecaster-emu"]
        c1["Virtual adapter 1"] <-->|"virtual link"| c2["Virtual adapter 2"]
    end
    core["bluecaster-core.exe<br>--cli"] <-->|"H4 over TCP<br>(127.0.0.1)"| c1
    c2 <--> sink["Emulated headphones<br>(bluecaster-emu-headset)"]
    core -->|"bluecaster.pklg"| dec["bluecaster_decode"]
    sink -->|"sink.pklg"| dec
```

1. `bluecaster-emu` provides two virtual adapters: one for BlueCaster and one for the emulated headphones.
2. `bluecaster-emu-test` starts `bluecaster-core.exe --cli` for each case. BlueCaster plays a test tone (1 kHz left, 1.5 kHz right) instead of the system's sound.
3. `bluecaster_decode` checks what BlueCaster sent and what the headphones received.

Each case has its own settings folder, so the tests never touch your real pairing keys.

### When a codec passes

A codec passes when all of these hold:

- BlueCaster and the headphones agreed on the requested codec.
- `bluecaster_decode` finds no problem on either side.
- The headphones received every packet, and at least 90% of the requested duration was sent.
- The decoded audio is identical on both sides and matches the test tone. LDAC, LHDC V5 and aptX Adaptive audio is not compared, because `bluecaster_decode` cannot decode it.

### Options

| Option | Description |
|:-------|:------------|
| `<case> ...` | Runs only these cases. `*` matches any text, and `"link/*"` selects a whole suite |
| `--list` | Lists all cases by suite |
| `--jobs <n>` | Cases to run at a time (default 1) |
| `--duration <s>` | Seconds of streaming per case (default 5) |
| `--bluecaster <file>` | The `bluecaster-core` to test |
| `--decoder <file>` | The decoder tool (default `build/a2dp_decode/Release/bluecaster_decode.exe`) |
| `--out <folder>` | Output folder (default `tools/emu/out`) |

`--help` lists all options. Other suites test LE Audio, Auracast, the headset microphone, hearing aids, keyboards and more. The [test runner note](emu-test-dev) describes each suite and the programs it needs.

### Results

- `tools/emu/out/<case>/` holds the Bluetooth captures, the logs, the reports of `bluecaster_decode` and the decoded WAV files.
- The exit code is 0 when no case failed.

{: .note }
The virtual link has no radio. The tests cannot show how BlueCaster behaves with poor reception, or how real headphones play the audio.

### Linux receiver {#linux-receiver}

`bluecaster-emu` can also provide a virtual adapter to Linux itself. The measuring receiver `tools/bluecaster-sink` then uses that adapter like a real one, so you can test the receiver without hardware. See `tools/bluecaster-sink/README.md`.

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
| LHDC V5 decoder | copy in `crates/codecs/lhdcv5-dec-sys` | as copied | Apache-2.0 |
| LDAC decoder (libldacdec) | git submodule | as pinned | MIT |
| libopus | git submodule | v1.6.1 | BSD-3-Clause |
| SSC encoder | git submodule | as pinned | BSD-3-Clause |
| GPUI, Rust crates | Cargo | `Cargo.lock` | MIT / Apache-2.0 and others (`licenses/third-party/rust-crates.txt` in the release) |

{: .warning }
Because BTstack is linked in, any BlueCaster you build may only be used and redistributed for personal, non-commercial purposes, even though the BlueCaster source code itself is dual-licensed under Apache-2.0 or MIT.

See [THIRD_PARTY_LICENSES.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/THIRD_PARTY_LICENSES.md) for full license details.
