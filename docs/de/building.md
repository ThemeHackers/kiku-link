---
title: Bauen
layout: default
parent: Startseite
nav_order: 3
---

# Aus dem Quellcode bauen
{: .no_toc }

## Inhalt
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Voraussetzungen {#requirements}

- **Rust** über [rustup](https://rustup.rs/). Der erste Build installiert die Version, die das Projekt verwendet (festgelegt in `rust-toolchain.toml`).
- **Visual Studio 2022 oder neuer** (oder dessen Build Tools) mit der Workload „Desktopentwicklung mit C++“, da MSVC die C-Bibliotheken (BTstack, die Codecs) kompiliert
- **Git** (für die Submodule)
- **PowerShell 7** (`pwsh`) für `build.ps1` / `build.bat` (`winget install Microsoft.PowerShell`)
- **Python 3.11 oder neuer** für die Prüfungen (`tools/check_lang.py`) und den [Emulatortest](#emu)
- **Für ARM64-Builds**:
  - Die Visual-Studio-Komponente „MSVC v143 - VS 2022 C++ ARM64 build tools“
  - Auf einem x64-PC zusätzlich „C++ Clang Compiler for Windows“. `ring` aus rustls assembliert seinen ARM64-Code mit clang. `installer/build-release.ps1` findet das clang von Visual Studio automatisch.

## Schnellstart {#quick-build}

```bash
git clone --recursive https://github.com/SeiyaFunaokaJP/BlueCaster.git
cd BlueCaster
pwsh ./build.ps1
```

Oder doppelklicken Sie im Explorer auf `build.bat`. `build.bat` führt `build.ps1` aus und reicht Schalter weiter (`build.bat -Test`). Ohne Schalter bleibt das Konsolenfenster offen, bis Sie eine Taste drücken.

`build.ps1` baut die drei Programme nach `target/release/`:

| Programm | Aufgabe |
|:--------|:-----|
| `bluecaster-core.exe` | Der residente Kern: Bluetooth, Audio, Infobereich. `bluecaster-core.exe --cli` streamt ohne das Fenster |
| `bluecaster.exe` | Das Fenster |
| `bluecaster-driver.exe` | Das Hilfsprogramm mit Administratorrechten, das den WinUSB-Treiber zuweist und wiederherstellt |

{: .note }
Lassen Sie alle drei Programme im selben Ordner.

### Schalter {#switches}

| Schalter | Wirkung |
|:-------|:-------|
| `-Debug` | Dev-Profil, `target/debug/` |
| `-Test` | Führt zusätzlich die Prüfungen unter [Tests](#tests) aus, außer `check_layers.py` |
| `-Decoder` | Baut zusätzlich das Decoder-Werkzeug |
| `-Emu` | Führt zusätzlich den [Emulatortest](#emu) aus; `-Emu -Codecs sbc,ldac` testet nur diese Codecs |
| `-Release -Arch x64` oder `-Release -Arch arm64` | Führt nur das Release-Skript aus, siehe [Release-Pakete](#release-packages) |

**Ohne das Skript** (das führt `build.ps1` aus):

```bash
cargo build --release -p bluecaster-core-exe -p bluecaster-driver -p bluecaster-ui
```

## Unter Linux bauen {#linux}

Unter Linux können Sie das Befehlszeilenprogramm `bluecaster-core` und sein Hilfsprogramm `bluecaster-hci-open` bauen. Ein Fenster gibt es dort nicht. Unter Ubuntu 24.04 oder Debian installieren Sie die nötigen Pakete und bauen dann:

```bash
sudo apt install build-essential cmake pkg-config libpipewire-0.3-dev libclang-dev
cargo build --release -p bluecaster-core-exe -p bluecaster-hci-open
```

Die Tests, die Ton aufnehmen, brauchen zusätzlich die Pakete `pipewire`, `pipewire-bin` und `wireplumber`. Die Tests laufen in einer eigenen PipeWire-Sitzung, getrennt von der Sitzung Ihres Desktops:

```bash
python3 tools/emu/pipewire_session.py cargo test -p audio-capture --test pipewire -- --test-threads 1
```

Starten Sie das Programm mit `target/release/bluecaster-core --cli`. Die [Einrichtung](setup#linux) erklärt, wie Sie den Zugriff auf den Adapter einrichten und auswählen, was gesendet wird.

## Unter macOS bauen {#macos}

Die App benötigt macOS 14.6 oder neuer. Installieren Sie die Befehlszeilenwerkzeuge von Xcode (`xcode-select --install`) und Rust und bauen Sie dann:

```bash
export MACOSX_DEPLOYMENT_TARGET=14.6
cargo build --release -p bluecaster-core-exe -p bluecaster-ui
```

Um `BlueCaster.app` in eine `.dmg`-Datei zu packen, installieren Sie cargo-about und führen das Bundle-Skript aus:

```bash
cargo install cargo-about --locked
sh packaging/macos/build-bundle.sh
```

Die `.dmg`-Datei wird in `target/dist` gespeichert. `installer/README.md` erklärt das Signieren und was Benutzer beim ersten Öffnen der App sehen.

## Wenn Sie bereits ohne `--recursive` geklont haben {#if-you-already-cloned-without---recursive}

```bash
git submodule update --init --recursive
```

- Führen Sie den Befehl auch nach einem Pull aus, der eine Bibliothek aktualisiert.
- Der Build bricht ab, wenn eine Bibliothek unter `extern/` nicht auf dem in `extern/versions.txt` eingetragenen Commit steht. Die Fehlermeldung erklärt, wie Sie trotzdem mit einer anderen Version bauen.

## Projektstruktur {#project-structure}

```
BlueCaster/
├── app/
│   ├── src/
│   │   ├── core/           bluecaster-core.exe: resident core, tray, IPC server, --cli
│   │   ├── ui/             bluecaster.exe: the window and the tray flyout (GPUI)
│   │   ├── driver/         bluecaster-driver.exe: WinUSB assign / restore (elevated)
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
│   ├── platform/           win-sys, mac-sys, linux-sys, os-api, os-host, ipc, service-trust, session-host, extern-version
│   ├── app/                core (bluecaster-core), ui-model and ui-host (the window's logic)
│   └── vendored/           nusb, gpui-pre-windows, accesskit-windows (patched third-party crates)
├── Cargo.toml              Cargo workspace
├── drivers/                BlueCaster's own Windows drivers, in development, each a separate workspace
│   ├── bluecaster-usb/     USB driver for the Bluetooth adapter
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
    ├── a2dp_decode/        bluecaster_decode: checks / decodes the media stream in an HCI capture (.pklg)
    ├── bluecaster-emu/     Virtual Bluetooth adapters for tests without hardware
    ├── bluecaster-emu-test/ Test runner that replaces emu/run_test.py step by step
    ├── bt-virtual-controller/ Virtual Bluetooth controllers, the library behind bluecaster-emu
    ├── emu/                End-to-end test against a virtual Bluetooth sink (Python)
    ├── linux_sink/         bluecaster_sink: measuring A2DP receiver on Linux (Python, Bumble)
    ├── nrf5340-hci/        Firmware that turns an nRF5340 DK into an adapter for Auracast
    ├── sign-update/        Signs the installer for in-app updates
    ├── ui-shot/            Takes screenshots of the window's screens
    ├── check_lang.py       Checks the language files
    └── check_layers.py     Checks the dependencies between the crate layers
```

## Tests {#tests}

```bash
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
python tools/check_lang.py
python tools/check_layers.py
```

`cargo test --workspace` testet auch das Fenster. `ui-model` enthält die Regeln der Seiten, die Übersetzungen und die Formatierung und braucht zum Ausführen kein Fenster.

### Seiten ohne Kern und ohne Adapter {#screens-without-a-core-or-an-adapter}

Starten Sie `bluecaster.exe` mit diesen Umgebungsvariablen:

| Variable | Wirkung |
|:---------|:-------|
| `BLUECASTER_UI_DEMO` | Pfad einer JSON-Datei mit einer Momentaufnahme des Kernzustands. `app/src/ui/src/demo.rs` beschreibt die Datei |
| `BLUECASTER_UI_ROUTE` | Öffnet eine einzelne Seite |
| `BLUECASTER_UI_SIZE` | Legt die Fenstergröße fest |

## Release-Pakete {#release-packages}

```powershell
pwsh installer/build-release.ps1 -Arch x64
```

Das Skript schreibt diese Dateien nach `target/dist`:

- Das Installationsprogramm (`BlueCaster-<version>-win64-setup.exe`)
- Das portable ZIP
- Das Symbol-ZIP (`.pdb`-Dateien, für Absturzabbilder)
- Das Updater-Manifest

**Benötigt** Inno Setup 7.1.0 (`winget install JRSoftware.InnoSetup.7 --version 7.1.0`).

Das Signieren der In-App-Updates und weitere Details beschreibt `installer/README.md`.

## Test ohne Hardware (tools/emu) {#emu}

`tools/emu` streamt jeden Codec von BlueCaster an eine virtuelle Bluetooth-Senke auf demselben PC, ganz ohne Adapter oder Kopfhörer.

- Läuft unter Windows, Linux und macOS. Die folgenden Befehle gelten für Windows. Die CI führt unter Linux nur einige Fälle für SBC und den [Debug Peer](../debug-peer) aus und unter macOS nur einen SBC-Fall.
- Benötigt **CMake** (in Visual Studio enthalten) für das Decoder-Werkzeug.

```bash
python tools/emu/setup_env.py                       # once: creates tools/emu/.venv with pinned packages
cmake -S tools/a2dp_decode -B build/a2dp_decode     # once: the decoder tool
cmake --build build/a2dp_decode --config Release
cargo build --release -p bluecaster-core-exe
python tools/emu/run_test.py                        # every codec and negotiation case
python tools/emu/run_test.py --jobs 8               # same, but 8 cases at a time
```

### Funktionsweise {#how-it-works}

```mermaid
flowchart LR
    subgraph emu["emu_sink.py (Bumble)"]
        c1["Virtueller Controller 1"] <-->|"prozessinterne<br>Verbindung"| c2["Virtueller Controller 2"]
        c2 <--> sink["A2DP-Senke"]
    end
    core["bluecaster-core.exe<br>--cli"] <-->|"H4 über TCP<br>(127.0.0.1)"| c1
    core -->|"bluecaster.pklg"| dec["bluecaster_decode"]
    sink -->|"sink.pklg"| dec
```

1. `emu_sink.py` betreibt zwei virtuelle [Bumble](https://github.com/google/bumble)-Controller, die prozessintern miteinander verbunden sind.
   - Die Senke bietet SBC (SBC-XQ-fähig), AAC, aptX, aptX HD, aptX LL, LDAC, LHDC V5, FastStream, Opus, Opus 05, aptX Adaptive und SSC an.
2. `run_test.py` führt `bluecaster-core.exe --cli` für jeden Codec mit Entwickleroptionen aus:
   - `--hci-tcp`: virtueller Controller statt WinUSB
   - `--test-tone`: 1 kHz links / 1,5 kHz rechts statt des Systemtons
   - `--duration`
   - `--hci-capture`
   - Die Umgebungsvariable `BLUECASTER_CONFIG_DIR` legt für BlueCaster einen separaten Einstellungsordner fest. So bleiben Ihre echten Link Keys von der Kopplung mit der virtuellen Senke unberührt.
3. Anschließend prüft `bluecaster_decode` beide HCI-Aufzeichnungen (die Seite der Senke mit `--received`).

### Wann ein Codec bestanden hat {#when-a-codec-passes}

Ein Codec gilt als bestanden, wenn alle folgenden Bedingungen erfüllt sind:

- der angeforderte Codec wurde ausgehandelt
- `bluecaster_decode` findet weder auf der Sende- noch auf der Empfangsseite ein Problem
- die Senke hat jedes Medienpaket und jeden Frame empfangen, den BlueCaster gesendet hat, und mindestens 90 % der angeforderten Audiodauer wurden gesendet
- das dekodierte Audio ist auf beiden Seiten identisch und entspricht dem Testton (außer bei LDAC, LHDC V5 und aptX Adaptive, für die es keinen Open-Source-Decoder gibt)

### Optionen {#options}

| Option | Beschreibung |
|:-------|:------------|
| `--codecs sbc aac ...` | Nur diese Codecs testen (`sbc sbcxq aac aptx aptxhd aptxll ldac lhdcv5 faststream opus opus05`) oder Aushandlungsfälle (Abtastraten, niedrige Bitpools, SBC-Frame-Aufbauten, aptX Adaptive, SSC, ...; `-h` listet sie auf); Standard: alle |
| `--le-audio [case ...]` | Stattdessen die Fälle für LE Audio ausführen (Standard: alle) |
| `--auracast [case ...]` | Stattdessen die Fälle für Auracast ausführen (Standard: alle) |
| `--scan [case ...]` | Stattdessen die Fälle der Gerätesuche ausführen (`eir`, `name-request`, `le-audio`) |
| `--sink [case ...]` | Stattdessen die Fälle des A2DP-Sink-Werkzeugs ausführen: Ein simuliertes Smartphone sendet den Stream jedes Codecs an BlueCaster. Weitere Fälle prüfen die Lautstärke, einen gleichzeitigen Stream an Kopfhörer und die Übertragung von BlueCaster zu BlueCaster |
| `--link [case ...]` | Stattdessen die Verbindungsfälle ausführen (Trennungen, Neuverbindungen, vom Gerät aufgebaute Verbindungen; `-h` listet sie auf) |
| `--voice [case ...]` | Stattdessen die Fälle für das Headset-Mikrofon ausführen (HFP) |
| `--le-pairing [case ...]` | Stattdessen die Fälle ausführen, die ein Gerät sowohl über LE als auch klassisch koppeln |
| `--multi [case ...]` | Stattdessen die Fälle mit mehreren Kopfhörern ausführen |
| `--asha [case ...]` | Stattdessen die Fälle für Hörgeräte ausführen |
| `--hid [case ...]` | Stattdessen die Fälle für Tastaturen und Mäuse ausführen |
| `--peer [case ...]` | Stattdessen die Fälle für den [Debug Peer](../debug-peer) ausführen |
| `--jobs <n>` | Anzahl der gleichzeitig ausgeführten Fälle (Standard 1) |
| `--duration <s>` | Sekunden Streaming pro Codec (Standard 5) |
| `--max-packet <bytes>` | Wird an BlueCaster übergeben (maximale Mediapaketgröße, siehe [Verwendung](usage)) |
| `--bluecaster <exe>` | Der zu testende Kern (Standard `target/release/bluecaster-core.exe`) |
| `--decoder <exe>` | Das Decoder-Werkzeug (Standard `<build-dir>/a2dp_decode/<config>/bluecaster_decode.exe`) |
| `--rust-controller <program>` | Die Fälle mit den virtuellen Adaptern dieses `bluecaster-emu` statt mit denen von Bumble ausführen (nur bestimmte Fälle; `-h` listet sie auf) |
| `--build-dir <dir>`, `--config <cfg>` | Wo das Decoder-Werkzeug gebaut wurde (Standard `build`, `Release`) |
| `--base-port <port>` | Erster TCP-Port (Standard 9101; LE-Audio-Fälle verwenden +100); ändern, um mehrere Tests gleichzeitig auszuführen |
| `--out <dir>` | Ausgabeordner (Standard `tools/emu/out`) |

### Ergebnisse {#results}

- Für jeden Codec enthält `tools/emu/out/<codec>/` die Aufzeichnungen (`bluecaster.pklg`, `sink.pklg`), Protokolle, die Berichte von `bluecaster_decode` und die dekodierten WAV-Dateien.
- Haben alle Codecs bestanden, ist der Exit-Code 0.

{: .note }
Die virtuelle Verbindung hat keinen Funk. Der Test prüft Kodierung, Paketierung, AVDTP- / L2CAP-Signalisierung und das Zusammenspiel mit einem unabhängigen Bluetooth-Stack (Bumble). Nicht geprüft werden Funkbedingungen, das Timing auf echter Hardware und die Wiedergabe auf echten Kopfhörern.

Die Bumble-Pakete sind reine Testwerkzeuge und nicht Teil von BlueCaster (siehe THIRD_PARTY_LICENSES.md).

### Linux-Empfänger (emu_vhci.py) {#linux-receiver-emu_vhcipy}

`emu_vhci.py` macht dasselbe für den Bluetooth-Stack von Linux.

- Unter Linux verbindet `emu_vhci.py` über `/dev/vhci` einen virtuellen Adapter mit BlueZ.
- Der Messempfänger `tools/linux_sink` verwendet diesen Adapter dann wie einen echten.
- So lässt sich der Empfänger ohne Hardware testen, wahlweise mit verlorenen oder zurückgehaltenen Medienpaketen (`--drop`, `--stall`).
- Siehe `tools/linux_sink/README.md`.

## Abhängigkeiten {#dependencies}

Die Rust-Crates lädt Cargo herunter. Ihre Versionen sind in `Cargo.lock` festgelegt, und `cargo deny check` prüft ihre Lizenzen.

| Bibliothek | Methode | Feste Version | Lizenz |
|:--------|:-------|:---------------|:--------|
| BTstack | Git-Submodul | v1.8.3-39-g9edb5d82e | BTstack License (BSD-3-Clause-artig mit einer Klausel gegen kommerzielle Nutzung) |
| Bluedroid-SBC-Codec | Encoder nach Rust portiert; der Decoder und der mSBC-Codec des Mikrofons aus der Kopie in BTstack | wie in BTstack | Apache-2.0 |
| rijndael | in BTstack enthalten (`3rd-party/rijndael`) | wie in BTstack | Gemeinfrei (Public Domain) |
| liblc3 (lc3-google) | in BTstack enthalten (`3rd-party/lc3-google`) | wie in BTstack | Apache-2.0 |
| micro-ecc | in BTstack enthalten (`3rd-party/micro-ecc`) | wie in BTstack | BSD-2-Clause |
| libldac (AOSP) | Git-Submodul | android-15.0.0_r36-4-geeee1a3 | Apache-2.0 |
| libopenaptx | Git-Submodul | 0.2.0 (nicht aktualisieren) | LGPL-2.1+ |
| fdk-aac | Git-Submodul | v3.0.0 | FDK AAC License |
| LHDC-V5-Encoder | Git-Submodul | wie festgelegt | Apache-2.0 |
| libopus | Git-Submodul | v1.6.1 | BSD-3-Clause |
| SSC-Encoder | Git-Submodul | wie festgelegt | BSD-3-Clause |
| GPUI, Rust-Crates | Cargo | `Cargo.lock` | MIT / Apache-2.0 und weitere (`licenses/third-party/rust-crates.txt` im Release) |

{: .warning }
Da BTstack eingebunden ist, darf jeder BlueCaster-Build, den Sie erstellen, nur für private, nicht kommerzielle Zwecke verwendet und weitergegeben werden. Das gilt, obwohl der Quellcode von BlueCaster selbst wahlweise unter Apache-2.0 oder MIT steht.

Die vollständigen Lizenzangaben finden Sie in [THIRD_PARTY_LICENSES.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/THIRD_PARTY_LICENSES.md).
