<div align="center">

<img src="docs/images/hero-banner.svg" alt="KikuLink — Hi-Fi Bluetooth audio transmitter for Windows" width="100%" />

<p>
  <a href="https://dashsecurity.kpltgroup.com/kikulink"><img src="https://img.shields.io/badge/version-0.5.0--beta.4-22d3ee?style=flat-square&amp;labelColor=0f172a" alt="Version 0.5.0-beta.4" /></a>
  <img src="https://img.shields.io/badge/platform-Windows%2010%2F11%20(x64%20%7C%20ARM64)-38bdf8?style=flat-square&amp;labelColor=0f172a" alt="Windows 10/11 x64 and ARM64" />
  <img src="https://img.shields.io/badge/experimental-macOS%2014.6%2B%20%7C%20Linux%20CLI-a78bfa?style=flat-square&amp;labelColor=0f172a" alt="Experimental macOS and Linux" />
  <img src="https://img.shields.io/badge/rust-1.100.1-f97316?style=flat-square&amp;labelColor=0f172a" alt="Rust 1.100.1" />
  <img src="https://img.shields.io/badge/languages-13-818cf8?style=flat-square&amp;labelColor=0f172a" alt="13 Languages" />
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0%20%7C%20MIT-10b981?style=flat-square&amp;labelColor=0f172a" alt="Apache-2.0 or MIT" /></a>
</p>

<p>
  <a href="https://dashsecurity.kpltgroup.com/kikulink"><strong>Download</strong></a> ·
  <a href="docs/index.md"><strong>Documentation</strong></a> ·
  <a href="docs/hardware.md"><strong>Verified Hardware</strong></a> ·
  <a href="CHANGELOG.md"><strong>Changelog</strong></a> ·
  <a href="#building-from-source"><strong>Build</strong></a> ·
  <a href="CONTRIBUTING.md"><strong>Contributing</strong></a>
</p>

</div>

> [!NOTE]
> **KikuLink is a community-modified fork of BlueCaster by Seiya Funaoka ([original project](https://github.com/SeiyaFunaokaJP/BlueCaster)).** It is maintained at [ThemeHackers/kiku-link](https://github.com/ThemeHackers/kiku-link), which is where downloads, updates, and issues for this build belong. References to old issues and pull requests in the documentation point to the original repository.

**Hi-Fi Bluetooth audio for Windows.** KikuLink turns your Bluetooth adapter into a user-mode Hi-Fi audio transmitter, streaming codecs like **LHDC V5 @ 192 kHz**, **LDAC @ 96 kHz**, **aptX Adaptive**, **SSC**, and **LE Audio (LC3)** that Windows does not support natively.

| | |
| :--- | :--- |
| **Hi-Fi codecs Windows lacks** | Full support for LHDC V5, LDAC, aptX Adaptive, aptX HD, aptX Low Latency, Opus, SBC XQ, SSC, and experimental LE Audio LC3 / LC3 LL. |
| **Works with your existing Bluetooth** | Use the built-in Intel, Realtek, or MediaTek USB Bluetooth on many laptops, or an inexpensive USB dongle — one click returns it to Windows. |
| **No Zadig or EV driver signing** | Sets up WinUSB directly inside the app and runs BTstack in user mode ([how it works](docs/architecture.md)). |
| **Smart headset mic** | Turns on only while an app is recording in **Auto** mode so music stays at full quality, with built-in noise suppression, gate, compressor, and auto-ducking. |

<div align="center">
  <img src="docs/images/app_sample.png" alt="KikuLink's Codecs screen streaming LDAC 990 kbps / 96 kHz to Sony WH-1000XM4, with its tray flyout above Windows Quick Settings" width="92%" />
  <br />
  <sub><em>Codecs screen streaming LDAC 990 kbps / 96 kHz to Sony WH-1000XM4 with the flyout card above Windows Quick Settings (screenshot from an earlier UI build).</em></sub>
</div>

<br />

<img src="docs/images/wave-divider.svg" alt="" width="100%" />

## Codecs

<div align="center">
  <img src="docs/images/codec-spectrum.svg" alt="Peak bitrate comparison across KikuLink's supported Bluetooth codecs" width="100%" />
</div>

<br />

| Codec | Bitrate | Sample rate | Bit depth | Typical latency\* | KikuLink | Win 11 built-in |
| :--- | :--- | :--- | :--- | :--- | :---: | :---: |
| **LHDC V5** | 400–1000 kbps (ABR 160–400) | 44.1–192 kHz | 16 / 24 bit | — | ✅ | ❌ |
| **LDAC** | 330 / 660 / 990 kbps | 44.1–96 kHz | 16 / 24 / 32 bit | ~200 ms | ✅ | ❌ |
| **aptX Adaptive** | 265 / 427 kbps (96 kHz: 646) | 48 / 96 kHz | 24 bit | — | ✅ | ❌ |
| **SSC** *(Samsung)* | 192 kbps (96 kHz: 584), ABR | 44.1 / 48 / 96 kHz | 16 / 24 bit | — | 🧪 (opt-in) | ❌ |
| **aptX HD** | 529 / 576 kbps | 44.1 / 48 kHz | 24 bit | ~150 ms | ✅ | ❌ |
| **SBC XQ** | up to 552 kbps | 44.1 / 48 kHz | 16 bit | ~150 ms | ✅ | ❌ |
| **aptX** | 352 / 384 kbps | 44.1 / 48 kHz | 16 bit | — | ✅ | ✅ |
| **aptX Low Latency** | 352 / 384 kbps | 44.1 / 48 kHz | 16 bit | ~32 ms | ✅ | ❌ |
| **SBC** | up to ~345 kbps | 44.1 / 48 kHz | 16 bit | ~150 ms | ✅ | ✅ |
| **AAC** | up to 256 kbps | 44.1 / 48 kHz | 16 bit | ~150 ms | ✅ | ✅ |
| **Opus** *(Android)* | 256 kbps | 48 kHz | 16 bit | — | ✅ | ❌ |
| **Opus 05** *(PipeWire)* | 256 kbps | 48 kHz | 16 bit | — | 🧪 (dev mode) | ❌ |
| **FastStream** | 198 / 216 kbps | 44.1 / 48 kHz | 16 bit | — | ✅ (music only) | ❌ |
| **LC3** *(LE Audio)* | 32–124 kbps / ch | 16 / 24 / 32 / 48 kHz | 16 bit | ~140 ms | 🧪 | ✅ (HW-dep.) |
| **LC3 LL** *(LE Audio GMAP)* | 64–124 kbps / ch | 32 / 48 kHz | 16 bit | ~30 ms | 🧪 | ❌ |

<sub>\* Typical industry figures, not measured with KikuLink. Opus, Opus 05, and FastStream have not yet been tested with real headphones. A pure-Rust **G.722** encoder (`crates/codecs/codec-g722`) is also included for ASHA hearing aids. See [Codec Notes](docs/index.md#codec-notes) and [Codec Comparison](docs/usage.md#codec-comparison).</sub>

<img src="docs/images/wave-divider.svg" alt="" width="100%" />

## How It Works

Windows loads only kernel drivers signed through Microsoft, which requires an EV code signing certificate (usually issued only to companies). Instead, KikuLink assigns **WinUSB** (Microsoft's own signed driver) to one Bluetooth adapter and runs the Bluetooth stack in **user mode** — while Windows keeps using any second adapter for mice, keyboards, and native peripherals.

<div align="center">
  <img src="docs/images/architecture-flow.svg" alt="KikuLink four-process architecture and adapter coexistence diagram" width="100%" />
</div>

| Process | Role |
| :--- | :--- |
| `kikulink-core.exe` | Resident engine: Bluetooth stack (BTstack), audio capture & DSP, codec encoding, tray icon, IPC server, and `--cli` mode. |
| `kikulink.exe` | Main window and tray flyout built with Rust + GPUI. Exits cleanly when idle; holds no state of its own. |
| `kikulink-island.exe` | Detached floating **KikuLink Island** pill overlay showing live bitrate sparkline, codec, battery/ANC/Game Mode, media controls, and artwork tint. |
| `kikulink-driver.exe` | Short-lived elevated helper (UAC) to assign/restore WinUSB (or experimental own driver) and import Windows link keys. |
| `kikulink-hci-open` | *(Linux experimental)* Helper that opens a Bluetooth controller via `hci-user-channel`. |

<img src="docs/images/wave-divider.svg" alt="" width="100%" />

## Features

### Audio, Codecs & Spatial DSP
- **Auto codec selection & ABR / VBR**: chooses the best codec your headphones accept (or the one you pin, including **SSC** and **LE Audio**); Adaptive Bit Rate for LHDC V5, LDAC, aptX Adaptive, SBC, SBC XQ, and SSC, plus VBR for AAC.
- **Multi-Adapter & A2DP 4.0 Surround**: concurrent **Multi-Adapter** secondary audio streaming with independent volume, plus **Classic A2DP 4.0 surround** *(Developer mode)* across front/rear pairs with per-pair codecs, delay controls, and mic-click calibration.
- **Flexible Capture & 16-Band EQ**: capture Windows default output, a specific sound device, a virtual cable (e.g., VB-CABLE), or a single application (Windows 11 / Windows 10 2004+); includes per-app EQ/low-latency rules, **16-band parametric EQ** with presets, **Crossfeed**, stereo L/R balance, and mono downmix.
- **Headphone Controls & Reconnect**: synced volume, play / pause / next / previous buttons, per-device option to avoid switching Windows' default output, and bounded auto-reconnect after a dropped link or sleep.

### KikuLink Island & Desktop UX
- **KikuLink Island** (`kikulink-island.exe`): frameless floating pill with live bitrate graph, codec & battery readout (L/R/Case, ANC, Game Mode), snap-dock dragging, vibrant media artwork tinting, and scroll-wheel volume (2% steps).
- **11 Global Hotkeys + Island Hotkey**: configurable system-wide shortcuts for `Connect / Disconnect`, `Next device`, `Toggle Mic Mute`, `Reset audio delay`, `Toggle Low Latency`, `Cycle EQ Preset`, and 5 noise-control actions (`ANC`, `Transparency`, `Adaptive`, `Cycle`, `Off`), with bidirectional conflict detection against the Island hotkey.
- **Process Tuning Split**: configure UI/Island priority independently from the audio process priority, with Background EcoQoS, dynamic streaming boost, battery eco mode, and one-click presets.
- **Tray-First & 13 Languages**: keeps streaming when closed, and ships in **English, Japanese, Chinese (Simplified / Traditional), Korean, German, French, Spanish, Ukrainian, Russian, Thai, Turkish, and Brazilian Portuguese** (`3,176` keys).

### Headset Mic, LE Audio & Auracast
- **Smart Headset Mic**: use your headphones' mic in Windows apps via a virtual cable such as VB-CABLE, with **Auto** mode (turns on only while recording), presets, gain, noise suppression, noise gate, compressor, and auto-ducking ([details](docs/usage.md#codecs)).
- **LE Audio (Experimental)**: LC3 and LC3 LL (including **Game** context with microphone) over ISO-capable Bluetooth 5.2+ adapters, with per-device **Classic / LE Audio / Both** modes ([details](docs/usage.md#le-audio)).
- **Auracast Broadcast *(Experimental, Developer mode)***: LC3 broadcast to any number of receivers — stereo, mono, split L/R, or a 4-speaker **matrix** with live mixer (gains, presets, delay, polarity). Supports up to 2 BIGs on ASUS BT600 or 4 on an **nRF5340 DK** ([firmware](tools/nrf5340-hci/README.md), [details](docs/le-audio-dev.md)).

### Diagnostics, Local AI & KikuLink-Only Extras
- **Diagnostics & Developer `Verify` Tab**: link quality, live Classic/LE latency indicators, AFH (with automated A/B benchmark), Wireless Guard collision audit, Bluetooth radar & room heat map, connection flow, live `.pklg` HCI capture pipe, HID latency profiler, and the **`Verify`** hardware-test runner.
- **Local AI Assistance**: connect to **LM Studio** (default `http://127.0.0.1:1234`), Ollama, llama.cpp, or any OpenAI-compatible local server for diagnostics root-cause analysis, measurement interpretation, and natural-language Equalizer APO preset generation. Keys are never exported in plaintext backups.
- **Read-Only iSUPER Monitor**: strictly read-only 3-layer status monitor (passive BLE beacon + GATT sync + notifications) for SoundPEATS / WuQi / iSUPER earbuds — KikuLink never sends write commands to protected devices.
- **Opt-In Compatibility Telemetry**: optional anonymous hardware/codec outcome reporting (**off by default**; allowlisted adapter/OUI/codec fields only, never full MACs, keys, audio, or file paths) with daily deduplication.

### Driver Setup, Updates & CLI
- **Built-in WinUSB Setup & Clean Uninstall**: switches adapters to WinUSB and back without Zadig, imports Windows pairings, and supports clean uninstallation (`--uninstall-clean` / installer `/CLEAN`).
- **Cloudflare R2 Releases & Updater**: daily signed update checks (**Minisign** verification) across `Stable`, `Beta`, and Developer `Alpha` channels, served from Cloudflare R2 (`kikulink-releases.themehackers.workers.dev`) with zero egress.
- **CLI Mode & Third-Party Apps**: headless streaming via `kikulink-core.exe --cli` ([CLI Mode](docs/usage.md#cli-mode)); see [Works With](docs/works-with.md) for community notes on third-party earbud control apps.

<img src="docs/images/wave-divider.svg" alt="" width="100%" />

## Platform Support & Requirements

| Platform | Status | Notes |
| :--- | :---: | :--- |
| **Windows 10 / 11 (`x64`)** | ✅ Published | Installer (`-win64-setup.exe`) and portable (`-win64-portable.7z`). Windows 10 not yet tested on real hardware. |
| **Windows 10 / 11 (`ARM64`)** | ✅ Published | Installer (`-arm64-setup.exe`) and portable (`-arm64-portable.7z`). Not yet tested on real hardware. |
| **macOS `14.6+`** | 🧪 Source-only | Experimental Rust Bluetooth stack, Core Audio, GPUI Metal UI, and `.app`/`.dmg` bundle script ([setup](docs/setup.md#macos)). No release binary yet. |
| **Linux *(Ubuntu 24.04+ / Debian)*** | 🧪 Source-only | Experimental CLI-only (`kikulink-core --cli`) with PipeWire capture and `kikulink-hci-open` ([setup](docs/setup.md#linux)). No release binary yet. |

- **Bluetooth adapter**: a dedicated USB Bluetooth dongle is recommended. A built-in USB adapter also works, but Windows loses its own Bluetooth while KikuLink holds it. See [Recommended Adapters](docs/setup.md#adapters) and [Verified Hardware](docs/hardware.md).
- **Release channels**: `v0.5.0-beta.4` (`x64` + `ARM64`) is currently live on the **`beta`** and **`alpha`** channels via Cloudflare R2; **`stable`** remains on `v0.4.0` during transition.
- **Experimental kernel drivers *(source-only, unsigned, not bundled)***: KikuLink's own USB pass-through driver (`drivers/kikulink-usb`, service `KikuLinkUsb` — [notes](docs/driver-method-dev.md)) and virtual audio cable driver (`drivers/kikulink-audio`, service `KikuLinkAudio` — [notes](docs/virtual-audio-driver-dev.md)) are under active development for developer/VM testing only.

## Quick Setup (Windows)

1. **Install**: download from the [KikuLink portal](https://dashsecurity.kpltgroup.com/kikulink) and run `KikuLink-<version>-win64-setup.exe` (`-arm64-setup.exe` on ARM64; no admin rights needed), or extract the portable archive (`.7z` on `0.5.0+`, `.zip` on `0.4.0`) and launch `kikulink.exe`.
   - New installs go to `%LOCALAPPDATA%\KikuLink`.
   - Installing over v1 or A2DP Windows Bridge 2.0.x replaces it and keeps settings, pairings, and firmware.
   - Installing over BlueCaster 3.0.x updates it in place under `%LOCALAPPDATA%\BlueCaster`; 3.0.x settings are not imported ([Upgrading](docs/upgrading.md#from-3x)).
2. **Plug in your Bluetooth adapter.**
3. **Complete first-run setup**: pick the adapter and click **Set up this adapter**. KikuLink assigns WinUSB (Windows prompts for administrator permission) and downloads Realtek firmware if needed. Then click **Connect** next to your headphones.
4. **Daily use**: connect from **Home**, the tray icon, **KikuLink Island**, or a global hotkey.

> [!WARNING]
> While WinUSB is assigned, Windows' own Bluetooth cannot use that adapter. **Adapters → Restore original driver** returns the adapter to Windows at any time, and the uninstaller offers the same option.

See the [Setup guide](docs/setup.md), [Usage guide](docs/usage.md), and [Dropouts and Connection Problems](docs/wireless.md).

<img src="docs/images/wave-divider.svg" alt="" width="100%" />

## Building from Source

### Windows *(primary)*

Requirements: **Rust `1.100.1`** (installed automatically via `rust-toolchain.toml` / rustup), **Visual Studio 2022+** with the C++ desktop workload, **Git**, **PowerShell 7**, and **Python 3.11+** (for checks and emulator tests).

```powershell
git clone --recursive https://github.com/ThemeHackers/kiku-link.git
cd kiku-link

pwsh ./build.ps1                      # Builds kikulink.exe, kikulink-core.exe, kikulink-driver.exe, kikulink-island.exe
pwsh ./build.ps1 -Test                # Builds and runs identity, fmt, clippy, workspace tests, and lang checks
pwsh ./build.ps1 -Release -Arch x64   # Packages installer + portable .7z (-Arch arm64 for ARM64)
```

Double-clicking `build.bat` runs `pwsh ./build.ps1`. Run `pwsh ./tools/check.ps1` for the full PR check suite without rebuilding release artifacts.

<details>
<summary><strong>Linux (Experimental CLI) &amp; macOS 14.6+ (Experimental)</strong></summary>

#### Linux *(Ubuntu 24.04 / Debian — CLI only)*

```bash
sudo apt install build-essential cmake pkg-config libpipewire-0.3-dev libclang-dev
cargo build --release -p kikulink-core-exe -p kikulink-hci-open
```

#### macOS 14.6+

```bash
xcode-select --install
export MACOSX_DEPLOYMENT_TARGET=14.6
cargo build --release -p kikulink-core-exe -p kikulink-ui
# Optional .app / .dmg bundle:
cargo install cargo-about --locked && sh packaging/macos/build-bundle.sh
```

See [Building from Source](docs/building.md) for ARM64 cross-compile notes, submodule recovery, and repository layout. The optional nRF5340 DK Auracast firmware is documented in [tools/nrf5340-hci](tools/nrf5340-hci/README.md).

</details>

## Documentation

| Guide | What it covers |
| :--- | :--- |
| [Setup](docs/setup.md) | First-run setup, WinUSB, firmware, recommended adapters, Linux & macOS |
| [Usage](docs/usage.md) | Codecs, capture modes, equalizer, headset mic, LE Audio, CLI, updates |
| [Verified Hardware](docs/hardware.md) | Adapters and headphones tested by users |
| [Wireless & Dropouts](docs/wireless.md) | Checks for audio dropouts and connection issues |
| [Architecture](docs/architecture.md) | Process design, layered `crates/` workspace, IPC, and WinUSB |
| [Advanced & Dev Mode](docs/advanced.md) | Opus 05, SSC, Crossfeed, Radio/AFH blend, A2DP sink, emulator tests |
| [Building](docs/building.md) | Full Windows, Linux, macOS, ARM64, and emulator build guide |
| [Upgrading](docs/upgrading.md) | Migration from v1, 2.0.x, and BlueCaster 3.0.x |
| [Works With](docs/works-with.md) | Third-party earbud control apps (community notes) |
| [LE Audio / Auracast Dev](docs/le-audio-dev.md) | Technical notes on LC3, GMAP, and Auracast broadcasts |
| [USB Driver Dev](docs/driver-method-dev.md) · [Audio Driver Dev](docs/virtual-audio-driver-dev.md) | Experimental `KikuLinkUsb` and `KikuLinkAudio` KMDF driver notes |
| [Changelog](CHANGELOG.md) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) | Release history, contribution workflow, and security policy |

On Windows x64, developers can also [test the optional Blood PCM converter](crates/processing/pipeline/blood/README.md).

## License

The KikuLink source code is dual-licensed under the **Apache License 2.0** ([LICENSE-APACHE](LICENSE-APACHE)) or the **MIT License** ([LICENSE-MIT](LICENSE-MIT)), at your option. See [LICENSE](LICENSE).

> [!IMPORTANT]
> The distributed binaries include [BTstack](https://github.com/bluekitchen/btstack), whose license allows use and redistribution only for **personal, non-commercial purposes** (*"solely for personal benefit and not for any commercial purpose or for monetary gain"*). Commercial licenses are available from BlueKitchen GmbH.

Third-party libraries (BTstack, libldac, libopenaptx, fdk-aac, the LHDC V5 encoder, libopus, the SSC encoder, GPUI, and others) remain under their own licenses; see [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).

<img src="docs/images/wave-divider.svg" alt="" width="100%" />

<div align="center">
  <sub>Maintained by <strong>ThemeHackers</strong> · Forked from <a href="https://github.com/SeiyaFunaokaJP/BlueCaster">BlueCaster</a> by Seiya Funaoka</sub>
</div>
