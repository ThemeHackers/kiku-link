# BlueCaster

**Hi-Fi Bluetooth audio for Windows.** BlueCaster turns your Bluetooth adapter into a Hi-Fi audio transmitter. It streams Hi-Fi codecs like **LDAC@96 kHz**, **LHDC V5@192 kHz** and **aptX Adaptive** to your headphones and earbuds. Windows doesn't support any of these codecs on its own.

- **Works with the Bluetooth you already have.** The built-in Intel, Realtek or MediaTek Bluetooth on many laptops works, and so does an inexpensive USB dongle. BlueCaster takes over the adapter, and one click gives it back to Windows.
- **A headset mic that stays out of the way.** The mic turns on only while an app is recording, so your music plays at full quality the rest of the time. Noise suppression and gain control are built in.
- **No extra tools needed.** BlueCaster sets up the adapter right in the app, without Zadig ([how it works](https://seiyafunaokajp.github.io/BlueCaster/architecture)).

![BlueCaster's Codecs screen, streaming LDAC 990 kbps / 96 kHz to Sony WH-1000XM4, with its card above Windows Quick Settings](docs/images/app_sample.png)

**[Download](https://github.com/SeiyaFunaokaJP/BlueCaster/releases)** (installer `-setup.exe` or `-portable.zip`) | **[Documentation](https://seiyafunaokajp.github.io/BlueCaster/)**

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
| LC3 (LE Audio) | 32–124 kbps per channel | 16/24/32/48 kHz | 16 bit |
| LC3 LL (LE Audio) | 64–124 kbps per channel | 32/48 kHz | 16 bit |

## Requirements

- **Windows 10 or 11**, x64 or ARM64 (ARM64 not yet tested on real hardware)
- **A USB Bluetooth adapter for BlueCaster**. A separate dongle is recommended. A built-in adapter also works if it is a USB device (as on many laptops), but Windows loses its own Bluetooth while BlueCaster uses it. See [Recommended Adapters](https://seiyafunaokajp.github.io/BlueCaster/setup#adapters) and the [verified hardware](https://seiyafunaokajp.github.io/BlueCaster/hardware).

Support for [macOS 14.6 or later](https://seiyafunaokajp.github.io/BlueCaster/setup#macos) and [Linux](https://seiyafunaokajp.github.io/BlueCaster/setup#linux) is experimental, and neither has a release yet.

### Why does BlueCaster take over a whole adapter?

Windows loads only kernel drivers signed through Microsoft, and that requires an EV code signing certificate (several hundred US dollars a year, usually issued only to companies). Instead, BlueCaster switches the adapter to WinUSB, Microsoft's own signed driver, and runs the Bluetooth stack in user mode. Windows can keep using another adapter:

```mermaid
flowchart LR
    bc["BlueCaster"] -->|WinUSB| a1["Adapter for BlueCaster"] -. "LDAC, LHDC V5, ..." .-> hp["Headphones"]
    win["Windows Bluetooth"] --> a2["Another adapter,<br>such as the built-in one"] -.-> kb["Mouse, keyboard, ..."]
```

If you'd rather keep things simple, commercial software with a signed driver works with the built-in Bluetooth.

## Setup

1. **Install**: run `BlueCaster-<version>-win64-setup.exe` (`-arm64-setup.exe` on ARM64; no administrator rights needed), or extract the portable zip and run `bluecaster.exe`. Installing over v1 or A2DP Windows Bridge 2.0.x replaces the old version and keeps its settings, pairings and firmware.
2. **Plug in the adapter and follow the first-run setup**: choose the adapter, press **Set up this adapter**, then press **Connect** next to your headphones. BlueCaster assigns WinUSB to the adapter and downloads any firmware a Realtek adapter needs.
3. After that, connect from **Home** or the tray icon.

> **Warning:** While WinUSB is assigned, Windows' own Bluetooth cannot use the adapter. **Adapters > Restore original driver** returns the adapter to Windows at any time; the uninstaller offers the same option.

See the [Setup guide](https://seiyafunaokajp.github.io/BlueCaster/setup) and the [Usage guide](https://seiyafunaokajp.github.io/BlueCaster/usage). If audio drops out or connections fail, see [Dropouts and Connection Problems](https://seiyafunaokajp.github.io/BlueCaster/wireless).

## Features

- **Codec choice**: uses the best codec your headphones support, or the one you choose; ABR for LHDC V5, LDAC and aptX Adaptive
- **LE Audio**: LC3 to LE Audio headphones and earbuds with a Bluetooth 5.2 adapter. LE Audio works on some adapters, but is not reliable on the MediaTek MT7925 yet ([details](https://seiyafunaokajp.github.io/BlueCaster/usage#le-audio))
- **Auracast broadcast (experimental, developer mode only)**: LC3 to any number of Auracast receivers, as stereo, mono, left / right as two broadcasts, or a **matrix** of four speakers (front and rear, each stereo or one broadcast per speaker) from a multichannel source, with a live mixer (gains, presets, delay, polarity) and front and rear rates of their own. One broadcast per speaker needs an adapter that runs more than two BIGs: the ASUS BT600 runs two; an **nRF5340 DK** with the firmware in [tools/nrf5340-hci](tools/nrf5340-hci/README.md) runs four ([details](docs/le-audio-dev.md))
- **Capture**: all system audio, a virtual audio device (e.g. VB-CABLE), another sound device, or one application
- **Runs in the tray**: keeps streaming when the window is closed, and reconnects after a dropped link or sleep
- **Keeps Windows pairings**: headphones that Windows paired through the adapter connect without pairing again
- **Headphone controls**: volume sync and play / pause / next / previous
- **Equalizer**: up to 16 points for each device, with presets and Equalizer APO / AutoEq import ([details](https://seiyafunaokajp.github.io/BlueCaster/usage#equalizer))
- **Diagnostics**: link quality, AFH (avoids your Wi-Fi channels), connection flow, log, HCI capture
- **Command line**: `bluecaster-core.exe --cli` ([CLI Mode](https://seiyafunaokajp.github.io/BlueCaster/usage#cli-mode))
- **Updates**: checks for updates daily. **Update now** downloads the new version and installs it once the audio device disconnects
- **12 languages**: English, Japanese, Chinese (Simplified / Traditional), Korean, German, French, Spanish, Ukrainian, Russian, Turkish, Brazilian Portuguese
- **Headset microphone**: use your headphones' microphone in Windows apps through a virtual audio cable such as VB-CABLE, with gain, noise suppression, a noise gate and a compressor. While the microphone is on, classic Bluetooth headphones drop to call quality, and LE Audio headphones play at the microphone's sample rate, usually 32 kHz ([details](https://seiyafunaokajp.github.io/BlueCaster/usage#codecs))
- **Works with** third-party apps such as earbud control apps: [Works With](https://seiyafunaokajp.github.io/BlueCaster/works-with) (not supported by this project)

## Building

Requirements: **Rust** (via rustup), **Visual Studio 2022+** with the C++ desktop workload, **Git**, **PowerShell 7**.

```powershell
git clone --recursive https://github.com/SeiyaFunaokaJP/BlueCaster.git
cd BlueCaster
pwsh ./build.ps1                      # bluecaster.exe, bluecaster-core.exe, bluecaster-driver.exe in target/release/
pwsh ./build.ps1 -Release -Arch x64   # installer and portable zip (-Arch arm64 for ARM64)
```

Double-clicking `build.bat` runs the first command. The other switches (debug build, tests, emulator test) are listed at the top of [build.ps1](build.ps1). See [Building](https://seiyafunaokajp.github.io/BlueCaster/building) for step-by-step instructions and [Architecture](https://seiyafunaokajp.github.io/BlueCaster/architecture) for how the programs fit together.

The nRF5340 DK firmware for Auracast is a separate nRF Connect SDK project: see [tools/nrf5340-hci](tools/nrf5340-hci/README.md).

On Windows x64, developers can also [test the optional Blood PCM converter](crates/processing/pipeline/blood/README.md).

## License

The BlueCaster source code is dual-licensed under the **Apache License 2.0** ([LICENSE-APACHE](LICENSE-APACHE)) or the **MIT License** ([LICENSE-MIT](LICENSE-MIT)), at your option. See [LICENSE](LICENSE).

> **Important:** The distributed programs include [BTstack](https://github.com/bluekitchen/btstack), whose license allows use and redistribution only for **personal, non-commercial purposes** ("solely for personal benefit and not for any commercial purpose or for monetary gain"). Commercial licenses are available from BlueKitchen GmbH.

Third-party libraries (BTstack, libldac, libopenaptx, fdk-aac, the LHDC V5 encoder, libopus, the SSC encoder, GPUI and others) come under their own licenses; see [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).
