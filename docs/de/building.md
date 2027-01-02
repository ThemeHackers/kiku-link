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
- **Python 3.11 oder neuer** für die Prüfungen (`tools/check_lang.py`)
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
| `bluecaster-driver.exe` | Das Hilfsprogramm mit Administratorrechten, das einem Adapter einen Treiber zuweist und den vorherigen wiederherstellt: standardmäßig WinUSB, mit `--method driver` den eigenen Treiber von BlueCaster. Seine [`audio-cable`-Befehle](../virtual-audio-driver-dev#commands-of-bluecasters-helper) verwalten die virtuellen Audiokabel von BlueCaster, die noch experimentell sind |

{: .note }
Lassen Sie alle drei Programme im selben Ordner.

`bluecaster-driver.exe assign <instance-id> --method driver` braucht das Paket mit dem eigenen Treiber von BlueCaster in einem Ordner `driver` neben dem Programm. `build.ps1` erstellt dieses Paket nicht. Die [Entwicklernotiz](../driver-method-dev) beschreibt den Treiber, der noch experimentell ist.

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

Unter Linux können Sie das Fenster (`bluecaster`), das Befehlszeilenprogramm (`bluecaster-core`) und sein Hilfsprogramm (`bluecaster-hci-open`) bauen. Das Fenster wurde noch nicht auf einem echten Linux-Desktop getestet. Unter Ubuntu 24.04 oder Debian installieren Sie die nötigen Pakete und bauen dann:

```bash
sudo apt install build-essential cmake pkg-config libpipewire-0.3-dev libclang-dev \
    libwayland-dev libxkbcommon-x11-dev libfontconfig-dev fonts-dejavu-core
cargo build --release -p bluecaster-ui -p bluecaster-core-exe -p bluecaster-hci-open
```

Die Tests, die Ton aufnehmen und wiedergeben, brauchen zusätzlich die Pakete `pipewire`, `pipewire-bin` und `wireplumber`. Die Tests laufen in einer eigenen PipeWire-Sitzung, getrennt von der Sitzung Ihres Desktops:

```bash
cargo build --release -p bluecaster-emu-test
target/release/bluecaster-emu-pipewire cargo test -p audio-capture -p audio-render --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p audio-devices --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p bluecaster-core --test pipewire_volume -- --test-threads 1
```

Öffnen Sie das Fenster mit `target/release/bluecaster`. Wenn Sie das Fenster schließen, läuft der Ton weiter. Mit `target/release/bluecaster-core --quit` beenden Sie BlueCaster.

Wenn Sie BlueCaster stattdessen über die Befehlszeile verwenden möchten, starten Sie `target/release/bluecaster-core --cli`. Die [Einrichtung](setup#linux) erklärt, wie Sie den Zugriff auf den Adapter einrichten und auswählen, was gesendet wird.

Damit BlueCaster im App-Menü erscheint, bauen und installieren Sie die [Debian-Pakete](setup#linux-package).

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
    ├── bluecaster-lea-probe/ Gibt sich als LE-Audio-Kopfhörer aus und zeichnet auf, was eine Quelle einrichtet und sendet
    ├── bluecaster-sink/   Messender A2DP-Empfänger für einen zweiten PC mit Linux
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

## Tests {#tests}

```bash
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
python tools/check_docs.py
python tools/check_lang.py
python tools/check_layers.py
python tools/check_lproj.py
```

`cargo test --workspace` testet auch das Fenster. `ui-model` enthält die Regeln der Seiten, die Übersetzungen und die Formatierung und braucht zum Ausführen kein Fenster.

Unter Linux oder in WSL prüft `sh tools/check_macos.sh` den macOS-Code mit Clippy. Ein Mac ist dafür nicht nötig. Die CI führt das Skript bei jedem Pull Request aus.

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

## Test ohne Hardware {#emu}

`bluecaster-emu-test` streamt von BlueCaster an simulierte Kopfhörer auf demselben PC. Sie brauchen weder einen Bluetooth-Adapter noch Kopfhörer.

- Läuft unter Windows, Linux und macOS. Die folgenden Befehle gelten für Windows.
- Das Decoder-Werkzeug benötigt **CMake** (in Visual Studio enthalten).

```bash
cmake -S tools/a2dp_decode -B build/a2dp_decode     # once: the decoder tool
cmake --build build/a2dp_decode --config Release
cargo build --release -p bluecaster-core-exe -p bluecaster-emu -p bluecaster-emu-headset -p bluecaster-emu-test
target/release/bluecaster-emu-test "codecs/*"             # every codec
target/release/bluecaster-emu-test "codecs/*" --jobs 8    # the same, 8 cases at a time
target/release/bluecaster-emu-test sbc ldac               # only these cases
```

### Funktionsweise {#how-it-works}

```mermaid
flowchart LR
    subgraph emu["bluecaster-emu"]
        c1["Virtueller Adapter 1"] <-->|"virtuelle<br>Verbindung"| c2["Virtueller Adapter 2"]
    end
    core["bluecaster-core.exe<br>--cli"] <-->|"H4 über TCP<br>(127.0.0.1)"| c1
    c2 <--> sink["Simulierte Kopfhörer<br>(bluecaster-emu-headset)"]
    core -->|"bluecaster.pklg"| dec["bluecaster_decode"]
    sink -->|"sink.pklg"| dec
```

1. `bluecaster-emu` stellt zwei virtuelle Adapter bereit: einen für BlueCaster und einen für die simulierten Kopfhörer.
2. `bluecaster-emu-test` startet `bluecaster-core.exe --cli` für jeden Fall. BlueCaster spielt dabei statt des Systemtons einen Testton ab (1 kHz links, 1,5 kHz rechts).
3. `bluecaster_decode` prüft, was BlueCaster gesendet hat und was bei den Kopfhörern angekommen ist.

Jeder Fall hat einen eigenen Einstellungsordner. Ihre echten Kopplungsschlüssel bleiben deshalb unberührt.

### Wann ein Codec bestanden hat {#when-a-codec-passes}

Ein Codec gilt als bestanden, wenn alle folgenden Bedingungen erfüllt sind:

- BlueCaster und die Kopfhörer haben sich auf den angeforderten Codec geeinigt.
- `bluecaster_decode` findet auf keiner der beiden Seiten ein Problem.
- Die Kopfhörer haben jedes Paket empfangen, und mindestens 90 % der angeforderten Dauer wurden gesendet.
- Das dekodierte Audio ist auf beiden Seiten identisch und entspricht dem Testton. Das Audio von LDAC, LHDC V5 und aptX Adaptive wird nicht verglichen, weil `bluecaster_decode` es nicht dekodieren kann.

### Optionen {#options}

| Option | Beschreibung |
|:-------|:------------|
| `<case> ...` | Führt nur diese Fälle aus. `*` steht für beliebigen Text, und `"link/*"` wählt eine ganze Testgruppe aus |
| `--list` | Listet alle Fälle nach Testgruppe auf |
| `--jobs <n>` | Anzahl der gleichzeitig ausgeführten Fälle (Standard 1) |
| `--duration <s>` | Sekunden Streaming pro Fall (Standard 5) |
| `--bluecaster <file>` | Der zu testende `bluecaster-core` |
| `--decoder <file>` | Das Decoder-Werkzeug (Standard `build/a2dp_decode/Release/bluecaster_decode.exe`) |
| `--out <folder>` | Ausgabeordner (Standard `tools/emu/out`) |

`--help` zeigt alle Optionen. Weitere Testgruppen prüfen unter anderem LE Audio, Auracast, das Headset-Mikrofon, Hörgeräte und Tastaturen. Die [Beschreibung des Testprogramms](../emu-test-dev) erklärt jede Gruppe und nennt die nötigen Programme.

### Ergebnisse {#results}

- `tools/emu/out/<case>/` enthält die Bluetooth-Aufzeichnungen, die Protokolle, die Berichte von `bluecaster_decode` und die dekodierten WAV-Dateien.
- Der Exit-Code ist 0, wenn kein Fall fehlgeschlagen ist.

{: .note }
Die virtuelle Verbindung kommt ohne Funk aus. Die Tests zeigen daher nicht, wie sich BlueCaster bei schlechtem Empfang verhält oder wie echte Kopfhörer den Ton wiedergeben.

### Linux-Empfänger {#linux-receiver}

`bluecaster-emu` kann auch Linux selbst einen virtuellen Adapter bereitstellen. Der Messempfänger `tools/bluecaster-sink` verwendet ihn dann wie einen echten. So lässt sich der Empfänger ohne Hardware testen. Siehe `tools/bluecaster-sink/README.md`.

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
| LHDC-V5-Decoder | Kopie in `crates/codecs/lhdcv5-dec-sys` | wie kopiert | Apache-2.0 |
| LDAC-Decoder (libldacdec) | Git-Submodul | wie festgelegt | MIT |
| libopus | Git-Submodul | v1.6.1 | BSD-3-Clause |
| SSC-Encoder | Git-Submodul | wie festgelegt | BSD-3-Clause |
| GPUI, Rust-Crates | Cargo | `Cargo.lock` | MIT / Apache-2.0 und weitere (`licenses/third-party/rust-crates.txt` im Release) |

{: .warning }
Da BTstack eingebunden ist, darf jeder BlueCaster-Build, den Sie erstellen, nur für private, nicht kommerzielle Zwecke verwendet und weitergegeben werden. Das gilt, obwohl der Quellcode von BlueCaster selbst wahlweise unter Apache-2.0 oder MIT steht.

Die vollständigen Lizenzangaben finden Sie in [THIRD_PARTY_LICENSES.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/THIRD_PARTY_LICENSES.md).
