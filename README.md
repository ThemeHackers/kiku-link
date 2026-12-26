# KikuLink (community-modified fork)

> **KikuLink is a community-modified fork of BlueCaster by Seiya Funaoka
> ([original project](https://github.com/SeiyaFunaokaJP/BlueCaster)).** It is maintained at
> [ThemeHackers/kiku-link](https://github.com/ThemeHackers/kiku-link), which is where downloads,
> updates and issues for this build belong. References to old issues and pull requests in the
> documentation point to the original repository.

**Hi-Fi Bluetooth audio for Windows.** KikuLink turns your Bluetooth adapter into a Hi-Fi audio transmitter. It streams Hi-Fi codecs like **LDAC@96 kHz**, **LHDC V5@192 kHz** and **aptX Adaptive** to your headphones and earbuds. Windows doesn't support any of these codecs on its own.

- **Works with the Bluetooth you already have.** The built-in Intel, Realtek or MediaTek Bluetooth on many laptops works, and so does an inexpensive USB dongle. KikuLink takes over the adapter, and one click gives it back to Windows.
- **A headset mic that stays out of the way.** The mic turns on only while an app is recording, so your music plays at full quality the rest of the time. Noise suppression and gain control are built in.
- **No extra tools needed.** KikuLink sets up the adapter right in the app, without Zadig ([how it works](https://github.com/ThemeHackers/kiku-link/blob/main/docs/architecture.md)).

![KikuLink's Codecs screen, streaming LDAC 990 kbps / 96 kHz to Sony WH-1000XM4, with its card above Windows Quick Settings](docs/images/app_sample.png)

**[Download](https://dashsecurity.kpltgroup.com/kikulink)** (installer `-setup.exe` or `-portable.7z`) | **[Documentation](https://github.com/ThemeHackers/kiku-link/tree/main/docs)**

## Codecs

| Codec | Bitrate | Sample rate | Bit depth |
|-------|---------|-------------|-----------|
| LHDC V5 | 400–1000 kbps, ABR 160–400 | 44.1–192 kHz | 16/24 bit |
| LDAC | 330/660/990 kbps | 44.1–96 kHz | 16/24/32 bit |
| aptX Adaptive | 265/427 kbps (96 kHz: 646) | 48/96 kHz | 24 bit |
| Opus (Android) | 256 kbps | 48 kHz | 16 bit |
| aptX HD | 529/576 kbps | 44.1/48 kHz | 24 bit |
| aptX | 352/384 kbps | 44.1/48 kHz | 16 bit |
| aptX Low Latency | 352/384 kbps | 44.1/48 kHz | 16 bit |
| AAC | up to 256 kbps | 44.1/48 kHz | 16 bit |
| SBC XQ | up to 552 kbps | 44.1/48 kHz | 16 bit |
| SBC | up to ~345 kbps | 44.1/48 kHz | 16 bit |
| FastStream | 198/216 kbps | 44.1/48 kHz | 16 bit |
| SSC (Samsung) | 192 kbps (96 kHz: 584) | 44.1/48/96 kHz | 16/24 bit |

## Requirements

- **Windows 10 or 11**, x64 or ARM64 (ARM64 and Windows 10 not yet tested on real hardware)
- **A USB Bluetooth adapter for KikuLink**. A separate dongle is recommended. A built-in adapter also works if it is a USB device (as on many laptops), but Windows loses its own Bluetooth while KikuLink uses it. See [Recommended Adapters](https://github.com/ThemeHackers/kiku-link/blob/main/docs/setup.md#adapters) and the [verified hardware](https://github.com/ThemeHackers/kiku-link/blob/main/docs/hardware.md).

Support for [macOS 14.6 or later](https://github.com/ThemeHackers/kiku-link/blob/main/docs/setup.md#macos) and [Linux](https://github.com/ThemeHackers/kiku-link/blob/main/docs/setup.md#linux) is experimental, and neither has a release yet.

### Why does KikuLink take over a whole adapter?

Windows loads only kernel drivers signed through Microsoft, and that requires an EV code signing certificate (several hundred US dollars a year, usually issued only to companies). Instead, KikuLink switches the adapter to WinUSB, Microsoft's own signed driver, and runs the Bluetooth stack in user mode. Windows can keep using another adapter:

```mermaid
flowchart LR
    kl["KikuLink"] -->|WinUSB| a1["Adapter for KikuLink"] -. "LDAC, LHDC V5, ..." .-> hp["Headphones"]
    win["Windows Bluetooth"] --> a2["Another adapter,<br>such as the built-in one"] -.-> kb["Mouse, keyboard, ..."]
```

If you'd rather keep things simple, commercial software with a signed driver works with the built-in Bluetooth.

## Setup

1. **Install**: run `KikuLink-<version>-win64-setup.exe` (`-arm64-setup.exe` on ARM64; no administrator rights needed), or extract the portable archive (`.7z` on 0.5.0+, `.zip` on 0.4.0) and run `kikulink.exe`. A new installation goes to `%LOCALAPPDATA%\KikuLink`. Installing over v1 or A2DP Windows Bridge 2.0.x replaces the old version and keeps its settings, pairings and firmware. Installing over BlueCaster 3.0.x updates it in place and keeps its program folder (`%LOCALAPPDATA%\BlueCaster`); BlueCaster 3.0.x settings are not imported. See [Upgrading](https://github.com/ThemeHackers/kiku-link/blob/main/docs/upgrading.md#from-3x).
2. **Plug in the adapter.**
3. **Follow the first-run setup**: choose the adapter and press **Set up this adapter**. KikuLink assigns WinUSB to the adapter (Windows asks for administrator permission) and downloads any firmware a Realtek adapter needs. Then press **Connect** next to your headphones.
4. After that, connect from **Home** or the tray icon.

> **Warning:** While WinUSB is assigned, Windows' own Bluetooth cannot use the adapter. **Adapters > Restore original driver** returns the adapter to Windows at any time; the uninstaller offers the same option.

See the [Setup guide](https://github.com/ThemeHackers/kiku-link/blob/main/docs/setup.md) and the [Usage guide](https://github.com/ThemeHackers/kiku-link/blob/main/docs/usage.md). If audio drops out or connections fail, see [Dropouts and Connection Problems](https://github.com/ThemeHackers/kiku-link/blob/main/docs/wireless.md).

## Features

- **Codec choice & Multi-Adapter**: uses the best codec your headphones support, or the one you choose (including **SSC** and **LE Audio**); ABR for LHDC V5, LDAC, aptX Adaptive, SBC and SSC; concurrent **Multi-Adapter** secondary audio streaming with independent volume
- **LE Audio**: LC3 and LC3 LL (including **Game** context with microphone) to LE Audio headphones and earbuds with an ISO-capable Bluetooth 5.2+ adapter, plus per-device **Classic / LE Audio / Both** connection modes ([details](https://github.com/ThemeHackers/kiku-link/blob/main/docs/usage.md#le-audio))
- **Auracast broadcast (experimental, developer mode only)**: LC3 to any number of Auracast receivers, as stereo, mono, left / right as two broadcasts, or a **matrix** of four speakers (front and rear, each stereo or one broadcast per speaker) from a multichannel source, with a live mixer (gains, presets, delay, polarity) and front and rear rates of their own. One broadcast per speaker needs an adapter that runs more than two BIGs: the ASUS BT600 runs two; an **nRF5340 DK** with the firmware in [tools/nrf5340-hci](tools/nrf5340-hci/README.md) runs four ([details](docs/le-audio-dev.md))
- **Capture, App Rules & DSP**: capture all system audio, a virtual audio device (e.g. VB-CABLE), or one application; configure per-app EQ / low-latency rules, stereo L/R channel balance, mono downmix, 16-band parametric EQ, and Crossfeed
- **Runs in the tray & Global Hotkeys**: keeps streaming when the window is closed, reconnects after a dropped link or sleep, and supports configurable system-wide hotkeys (`Reset audio delay`, `Connect / Disconnect`, `Toggle Low Latency`, `Cycle EQ Preset`, `Toggle Mic Mute`)
- **Driver setup & Clean Uninstall**: switches the adapter to WinUSB and back without Zadig, imports Windows pairings, and supports clean uninstallation (`--uninstall-clean` / installer `/CLEAN`) to restore drivers and remove leftover files
- **Headphone controls**: volume sync and play / pause / next / previous
- **Diagnostics & Telemetry AI**: link quality, live Classic/LE latency indicators, AFH (including automated A/B benchmark) & Wireless Guard collision audit, Bluetooth radar & room heat map, LM Studio AI diagnosis, connection flow, log, live `.pklg` HCI capture pipe, and HID latency profiler
- **Command line**: `kikulink-core.exe --cli` ([CLI Mode](https://github.com/ThemeHackers/kiku-link/blob/main/docs/usage.md#cli-mode))
- **Updates**: checks daily on `Stable` or `Beta` channels (with Minisign signature verification) and installs updates automatically
- **13 languages**: English, Japanese, Chinese (Simplified / Traditional), Korean, German, French, Spanish, Ukrainian, Russian, Thai, Turkish, Brazilian Portuguese
- **Headset microphone & Auto-Ducking**: use your headphones' microphone in Windows apps through a virtual audio cable such as VB-CABLE, with mic presets, gain, noise suppression, a noise gate, a compressor, and automatic mic ducking. In **Auto** mode, the microphone turns on only while an app is recording. While the microphone is on, classic Bluetooth headphones drop to call quality, and LE Audio headphones play at the microphone's sample rate, usually 32 kHz ([details](https://github.com/ThemeHackers/kiku-link/blob/main/docs/usage.md#codecs))
- **Works with** third-party apps such as earbud control apps: [Works With](https://github.com/ThemeHackers/kiku-link/blob/main/docs/works-with.md) (not supported by this project)

## Building

Requirements: **Rust** (via rustup), **Visual Studio 2022+** with the C++ desktop workload, **Git**, **PowerShell 7**.

```powershell
git clone --recursive https://github.com/ThemeHackers/kiku-link.git
cd KikuLink
pwsh ./build.ps1                      # kikulink.exe, kikulink-core.exe, kikulink-driver.exe, kikulink-island.exe in target/release/
pwsh ./build.ps1 -Release -Arch x64   # installer and portable .7z (-Arch arm64 for ARM64)
```

Double-clicking `build.bat` runs the first command. The other switches (debug build, tests, emulator test) are listed at the top of [build.ps1](build.ps1). See [Building](https://github.com/ThemeHackers/kiku-link/blob/main/docs/building.md) for step-by-step instructions and [Architecture](https://github.com/ThemeHackers/kiku-link/blob/main/docs/architecture.md) for how the programs fit together.

The nRF5340 DK firmware for Auracast is a separate nRF Connect SDK project: see [tools/nrf5340-hci](tools/nrf5340-hci/README.md).

## License

The KikuLink source code is dual-licensed under the **Apache License 2.0** ([LICENSE-APACHE](LICENSE-APACHE)) or the **MIT License** ([LICENSE-MIT](LICENSE-MIT)), at your option. See [LICENSE](LICENSE).

> **Important:** The distributed programs include [BTstack](https://github.com/bluekitchen/btstack), whose license allows use and redistribution only for **personal, non-commercial purposes** ("solely for personal benefit and not for any commercial purpose or for monetary gain"). Commercial licenses are available from BlueKitchen GmbH.

Third-party libraries (BTstack, libldac, libopenaptx, fdk-aac, the LHDC V5 encoder, libopus, the SSC encoder, GPUI and others) come under their own licenses; see [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).
