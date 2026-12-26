---
title: Compilation
layout: default
parent: Accueil
nav_order: 3
---

# Compilation depuis les sources
{: .no_toc }

## Table des matières
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Prérequis {#requirements}

- **Rust** via [rustup](https://rustup.rs/). La première compilation installe la version utilisée par le projet (définie dans `rust-toolchain.toml`).
- **Visual Studio 2022 ou ultérieur** (ou ses Build Tools) avec la charge de travail « Développement Desktop en C++ » : les bibliothèques C (BTstack, les codecs) sont compilées avec MSVC
- **Git** (pour les sous-modules)
- **PowerShell 7** (`pwsh`) pour `build.ps1` / `build.bat` (`winget install Microsoft.PowerShell`)
- **Python 3.11 ou ultérieur** pour les vérifications (`tools/check_lang.py`) et le [test avec l'émulateur](#emu)
- **Pour les versions ARM64** :
  - Le composant Visual Studio « MSVC v143 - VS 2022 C++ ARM64 build tools »
  - Sur un PC x64, également « C++ Clang Compiler for Windows ». `ring`, utilisé par rustls, assemble son code ARM64 avec clang ; `installer/build-release.ps1` trouve automatiquement le clang de Visual Studio.

## Compilation rapide {#quick-build}

```bash
git clone --recursive https://github.com/SeiyaFunaokaJP/BlueCaster.git
cd BlueCaster
pwsh ./build.ps1
```

Vous pouvez aussi double-cliquer sur `build.bat` dans l'Explorateur. `build.bat` lance `build.ps1` et lui transmet ses options (`build.bat -Test`). Sans option, la fenêtre de console reste ouverte jusqu'à ce que vous appuyiez sur une touche.

`build.ps1` compile les trois programmes dans `target/release/` :

| Programme | Rôle |
|:----------|:-----|
| `bluecaster-core.exe` | Le cœur résident : Bluetooth, audio, zone de notification. `bluecaster-core.exe --cli` diffuse sans la fenêtre |
| `bluecaster.exe` | La fenêtre |
| `bluecaster-driver.exe` | Le programme d'aide, exécuté avec les droits d'administrateur, qui attribue et restaure le pilote WinUSB |

{: .note }
Gardez les trois programmes dans le même dossier.

### Options {#switches}

| Option | Effet |
|:-------|:------|
| `-Debug` | Profil de développement, `target/debug/` |
| `-Test` | Exécute aussi les vérifications de la section [Tests](#tests), sauf `check_layers.py` |
| `-Decoder` | Compile aussi l'outil de décodage |
| `-Emu` | Lance aussi le [test avec l'émulateur](#emu) ; `-Emu -Codecs sbc,ldac` ne teste que ces codecs |
| `-Release -Arch x64` ou `-Release -Arch arm64` | Lance uniquement le script de publication, voir [Paquets de version](#release-packages) |

**Sans le script** (ce que lance `build.ps1`) :

```bash
cargo build --release -p bluecaster-core-exe -p bluecaster-driver -p bluecaster-ui
```

## Compiler sous Linux {#linux}

Sous Linux, vous pouvez compiler le programme en ligne de commande, `bluecaster-core`, et son programme d'aide `bluecaster-hci-open`. Il n'y a pas de fenêtre. Sous Ubuntu 24.04 ou Debian, installez les paquets requis, puis compilez :

```bash
sudo apt install build-essential cmake pkg-config libpipewire-0.3-dev libclang-dev
cargo build --release -p bluecaster-core-exe -p bluecaster-hci-open
```

Les tests qui capturent le son ont aussi besoin des paquets `pipewire`, `pipewire-bin` et `wireplumber`. Les tests s'exécutent dans leur propre session PipeWire, séparée de celle de votre bureau :

```bash
python3 tools/emu/pipewire_session.py cargo test -p audio-capture --test pipewire -- --test-threads 1
```

Démarrez le programme avec `target/release/bluecaster-core --cli`. Le [guide d'installation](setup#linux) explique comment configurer l'accès à l'adaptateur et choisir ce qui est envoyé.

## Compiler sous macOS {#macos}

L'application nécessite macOS 14.6 ou une version ultérieure. Installez les outils en ligne de commande de Xcode (`xcode-select --install`) et Rust, puis compilez :

```bash
export MACOSX_DEPLOYMENT_TARGET=14.6
cargo build --release -p bluecaster-core-exe -p bluecaster-ui
```

Pour placer `BlueCaster.app` dans un fichier `.dmg`, installez cargo-about et lancez le script de création du paquet :

```bash
cargo install cargo-about --locked
sh packaging/macos/build-bundle.sh
```

Le fichier `.dmg` est enregistré dans `target/dist`. `installer/README.md` explique la signature et ce que voient les utilisateurs à la première ouverture de l'application.

## Si vous avez déjà cloné sans `--recursive` {#if-you-already-cloned-without---recursive}

```bash
git submodule update --init --recursive
```

- Relancez cette commande après chaque pull qui met à jour une bibliothèque.
- La compilation s'arrête si une bibliothèque de `extern/` n'est pas au commit indiqué dans `extern/versions.txt`. Le message d'erreur explique comment compiler malgré tout avec une autre version.

## Structure du projet {#project-structure}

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

`cargo test --workspace` teste aussi la fenêtre. `ui-model` contient les règles des écrans, les traductions et la mise en forme, et s'exécute sans fenêtre.

### Écrans sans cœur ni adaptateur {#screens-without-a-core-or-an-adapter}

Lancez `bluecaster.exe` avec ces variables d'environnement :

| Variable | Effet |
|:---------|:------|
| `BLUECASTER_UI_DEMO` | Chemin d'un fichier JSON contenant un instantané de l'état du cœur. Le format du fichier est décrit dans `app/src/ui/src/demo.rs` |
| `BLUECASTER_UI_ROUTE` | Ouvre un seul écran |
| `BLUECASTER_UI_SIZE` | Définit la taille de la fenêtre |

## Paquets de version {#release-packages}

```powershell
pwsh installer/build-release.ps1 -Arch x64
```

Le script écrit ces fichiers dans `target/dist` :

- Le programme d'installation (`BlueCaster-<version>-win64-setup.exe`)
- Le zip portable
- Le zip des symboles (fichiers `.pdb`, pour les vidages sur plantage)
- Le manifeste de mise à jour

**Nécessite** Inno Setup 7.1.0 (`winget install JRSoftware.InnoSetup.7 --version 7.1.0`).

La signature des mises à jour intégrées à l'application et les autres détails sont décrits dans `installer/README.md`.

## Tester sans matériel (tools/emu) {#emu}

`tools/emu` diffuse chaque codec depuis BlueCaster vers un récepteur Bluetooth virtuel sur le même PC, sans adaptateur ni casque.

- Fonctionne sous Windows, Linux et macOS. Les commandes ci-dessous sont celles de Windows. Sous Linux, la CI n'exécute que quelques cas SBC et quelques cas du [pair de débogage](../debug-peer) ; sous macOS, un seul cas SBC.
- Nécessite **CMake** (fourni avec Visual Studio) pour l'outil de décodage.

```bash
python tools/emu/setup_env.py                       # once: creates tools/emu/.venv with pinned packages
cmake -S tools/a2dp_decode -B build/a2dp_decode     # once: the decoder tool
cmake --build build/a2dp_decode --config Release
cargo build --release -p bluecaster-core-exe
python tools/emu/run_test.py                        # every codec and negotiation case
python tools/emu/run_test.py --jobs 8               # same, but 8 cases at a time
```

### Fonctionnement {#how-it-works}

```mermaid
flowchart LR
    subgraph emu["emu_sink.py (Bumble)"]
        c1["Contrôleur virtuel 1"] <-->|"liaison interne<br>au processus"| c2["Contrôleur virtuel 2"]
        c2 <--> sink["Récepteur A2DP"]
    end
    core["bluecaster-core.exe<br>--cli"] <-->|"H4 over TCP<br>(127.0.0.1)"| c1
    core -->|"bluecaster.pklg"| dec["bluecaster_decode"]
    sink -->|"sink.pklg"| dec
```

1. `emu_sink.py` exécute deux contrôleurs virtuels [Bumble](https://github.com/google/bumble) reliés par une liaison interne au processus.
   - Le récepteur propose SBC (compatible SBC XQ), AAC, aptX, aptX HD, aptX LL, LDAC, LHDC V5, FastStream, Opus, Opus 05, aptX Adaptive et SSC.
2. `run_test.py` lance `bluecaster-core.exe --cli` pour chaque codec avec des options de développement :
   - `--hci-tcp` : contrôleur virtuel au lieu de WinUSB
   - `--test-tone` : 1 kHz à gauche / 1,5 kHz à droite au lieu de l'audio du système
   - `--duration`
   - `--hci-capture`
   - La variable d'environnement `BLUECASTER_CONFIG_DIR` indique à BlueCaster un dossier de paramètres séparé. L'association avec le récepteur virtuel ne touche donc jamais vos vraies clés de liaison.
3. `bluecaster_decode` vérifie ensuite les deux captures HCI (le côté récepteur avec `--received`).

### Quand un codec réussit le test {#when-a-codec-passes}

Un codec réussit le test lorsque toutes ces conditions sont remplies :

- le codec demandé a été négocié
- `bluecaster_decode` ne trouve aucun problème, ni côté envoi ni côté réception
- le récepteur a reçu chaque paquet média et chaque trame envoyés par BlueCaster, et au moins 90 % de la durée audio demandée a été envoyée
- l'audio décodé est identique des deux côtés et correspond au signal de test (sauf pour LDAC, LHDC V5 et aptX Adaptive, qui n'ont pas de décodeur open source)

### Options du test {#options}

| Option | Description |
|:-------|:------------|
| `--codecs sbc aac ...` | Tester uniquement ces codecs (`sbc sbcxq aac aptx aptxhd aptxll ldac lhdcv5 faststream opus opus05`) ou ces cas de négociation (fréquences d'échantillonnage, bitpools bas, configurations de trames SBC, aptX Adaptive, SSC, ... ; `-h` les liste) ; par défaut : tous |
| `--le-audio [case ...]` | Exécuter à la place les cas LE Audio (par défaut : tous) |
| `--auracast [case ...]` | Exécuter à la place les cas Auracast (par défaut : tous) |
| `--scan [case ...]` | Exécuter à la place les cas de recherche d'appareils (`eir`, `name-request`, `le-audio`) |
| `--sink [case ...]` | Exécuter à la place les cas de l'outil récepteur A2DP : un téléphone simulé rejoue le flux de chaque codec vers BlueCaster. S'y ajoutent le volume, un flux simultané vers un casque et une diffusion de BlueCaster à BlueCaster |
| `--link [case ...]` | Exécuter à la place les cas de liaison (déconnexions, reconnexions, connexions ouvertes par l'appareil ; `-h` les liste) |
| `--voice [case ...]` | Exécuter à la place les cas du micro du casque (HFP) |
| `--le-pairing [case ...]` | Exécuter à la place les cas qui associent un même appareil à la fois en LE et en Classic |
| `--multi [case ...]` | Exécuter à la place les cas avec plusieurs casques |
| `--asha [case ...]` | Exécuter à la place les cas des appareils auditifs |
| `--hid [case ...]` | Exécuter à la place les cas des claviers et souris |
| `--peer [case ...]` | Exécuter à la place les cas du [pair de débogage](../debug-peer) |
| `--jobs <n>` | Nombre de cas exécutés à la fois (1 par défaut) |
| `--duration <s>` | Secondes de diffusion par codec (5 par défaut) |
| `--max-packet <bytes>` | Transmis à BlueCaster (taille max. des paquets média, voir [Utilisation](usage)) |
| `--bluecaster <exe>` | Le cœur à tester (par défaut `target/release/bluecaster-core.exe`) |
| `--decoder <exe>` | L'outil de décodage (par défaut `<build-dir>/a2dp_decode/<config>/bluecaster_decode.exe`) |
| `--rust-controller <program>` | Exécuter les cas sur les adaptateurs virtuels de ce `bluecaster-emu` au lieu de ceux de Bumble (certains cas seulement ; `-h` en donne la liste) |
| `--build-dir <dir>`, `--config <cfg>` | Où l'outil de décodage a été compilé (par défaut `build`, `Release`) |
| `--base-port <port>` | Premier port TCP (9101 par défaut ; les cas LE Audio utilisent +100) ; changez-le pour lancer plusieurs tests à la fois |
| `--out <dir>` | Dossier de sortie (par défaut `tools/emu/out`) |

### Résultats {#results}

- Pour chaque codec, `tools/emu/out/<codec>/` contient les captures (`bluecaster.pklg`, `sink.pklg`), les journaux, les rapports de `bluecaster_decode` et les fichiers WAV décodés.
- Le code de sortie est 0 lorsque tous les codecs ont réussi.

{: .note }
La liaison virtuelle n'a pas de radio. Le test vérifie l'encodage, la mise en paquets, la signalisation AVDTP / L2CAP et l'interopérabilité avec une pile Bluetooth indépendante (Bumble). Il ne vérifie pas les conditions radio, le timing sur du vrai matériel ni la façon dont un vrai casque restitue l'audio.

Les paquets Bumble ne sont que des outils de test et ne font pas partie de BlueCaster (voir THIRD_PARTY_LICENSES.md).

### Récepteur Linux (emu_vhci.py) {#linux-receiver-emu_vhcipy}

`emu_vhci.py` fait de même pour la pile Bluetooth de Linux.

- Sous Linux, `emu_vhci.py` attache à BlueZ un adaptateur virtuel via `/dev/vhci`.
- Le récepteur de mesure `tools/linux_sink` utilise ensuite cet adaptateur comme un vrai.
- Le récepteur peut ainsi être testé sans matériel, éventuellement avec des paquets média perdus ou retardés (`--drop`, `--stall`).
- Voir `tools/linux_sink/README.md`.

## Dépendances {#dependencies}

Cargo récupère les crates Rust. Leurs versions sont figées dans `Cargo.lock`, et `cargo deny check` vérifie leurs licences.

| Bibliothèque | Méthode | Version figée | Licence |
|:--------|:-------|:---------------|:--------|
| BTstack | sous-module git | v1.8.3-39-g9edb5d82e | BTstack License (de type BSD-3-Clause avec une clause non commerciale) |
| Codec SBC Bluedroid | encodeur porté en Rust ; le décodeur et le codec mSBC du micro proviennent de la copie de BTstack | celle de BTstack | Apache-2.0 |
| rijndael | inclus dans BTstack (`3rd-party/rijndael`) | celle de BTstack | Domaine public |
| liblc3 (lc3-google) | inclus dans BTstack (`3rd-party/lc3-google`) | celle de BTstack | Apache-2.0 |
| micro-ecc | inclus dans BTstack (`3rd-party/micro-ecc`) | celle de BTstack | BSD-2-Clause |
| libldac (AOSP) | sous-module git | android-15.0.0_r36-4-geeee1a3 | Apache-2.0 |
| libopenaptx | sous-module git | 0.2.0 (ne pas mettre à jour) | LGPL-2.1+ |
| fdk-aac | sous-module git | v3.0.0 | FDK AAC License |
| Encodeur LHDC V5 | sous-module git | celle du sous-module | Apache-2.0 |
| libopus | sous-module git | v1.6.1 | BSD-3-Clause |
| Encodeur SSC | sous-module git | celle du sous-module | BSD-3-Clause |
| GPUI, crates Rust | Cargo | `Cargo.lock` | MIT / Apache-2.0 et autres (`licenses/third-party/rust-crates.txt` dans la version publiée) |

{: .warning }
Comme BTstack est lié au programme, tout BlueCaster que vous compilez ne peut être utilisé et redistribué qu'à des fins personnelles et non commerciales, même si le code source de BlueCaster lui-même est sous double licence Apache-2.0 ou MIT.

Voir [THIRD_PARTY_LICENSES.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/THIRD_PARTY_LICENSES.md) pour le détail complet des licences.
