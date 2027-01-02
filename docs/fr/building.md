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
- **Python 3.11 ou ultérieur** pour les vérifications (`tools/check_lang.py`)
- **Pour les versions ARM64** :
  - Le composant Visual Studio « MSVC v143 - VS 2022 C++ ARM64 build tools »
  - Sur un PC x64, également « C++ Clang Compiler for Windows ». `ring`, utilisé par rustls, assemble son code ARM64 avec clang ; `installer/build-release.ps1` trouve automatiquement le clang de Visual Studio.

## Compilation rapide {#quick-build}

```bash
git clone --recursive https://github.com/ThemeHackers/kiku-link.git
cd KikuLink
pwsh ./build.ps1
```

Vous pouvez aussi double-cliquer sur `build.bat` dans l'Explorateur. `build.bat` lance `build.ps1` et lui transmet ses options (`build.bat -Test`). Sans option, la fenêtre de console reste ouverte jusqu'à ce que vous appuyiez sur une touche.

`build.ps1` compile les trois programmes dans `target/release/` :

| Programme | Rôle |
|:----------|:-----|
| `kikulink-core.exe` | Le cœur résident : Bluetooth, audio, zone de notification. `kikulink-core.exe --cli` diffuse sans la fenêtre |
| `kikulink.exe` | La fenêtre |
| `kikulink-driver.exe` | Le programme d'aide, exécuté avec les droits d'administrateur, qui attribue un pilote à un adaptateur et restaure le précédent : WinUSB par défaut, ou le pilote propre à KikuLink avec `--method driver`. Ses [commandes `audio-cable`](../virtual-audio-driver-dev#commands-of-kikulinks-helper) gèrent les câbles audio virtuels propres à KikuLink, encore expérimentaux |

{: .note }
Gardez les trois programmes dans le même dossier.

`kikulink-driver.exe assign <instance-id> --method driver` a besoin du paquet du pilote propre à KikuLink, dans un dossier `driver` à côté du programme. `build.ps1` ne compile pas ce paquet. La [note pour les développeurs](../driver-method-dev) décrit ce pilote, encore expérimental.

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
cargo build --release -p kikulink-core-exe -p kikulink-driver -p kikulink-ui
```

## Compiler sous Linux {#linux}

Sous Linux, vous pouvez compiler la fenêtre (`kikulink`), le programme en ligne de commande (`kikulink-core`) et son programme d'aide (`kikulink-hci-open`). La fenêtre n'a pas encore été testée sur un vrai bureau Linux. Sous Ubuntu 24.04 ou Debian, installez les paquets requis, puis compilez :

```bash
sudo apt install build-essential cmake pkg-config libpipewire-0.3-dev libclang-dev \
    libwayland-dev libxkbcommon-x11-dev libfontconfig-dev fonts-dejavu-core
cargo build --release -p kikulink-ui -p kikulink-core-exe -p kikulink-hci-open
```

Les tests qui capturent et lisent du son ont aussi besoin des paquets `pipewire`, `pipewire-bin` et `wireplumber`. Les tests s'exécutent dans leur propre session PipeWire, séparée de celle de votre bureau :

```bash
cargo build --release -p kikulink-emu-test
target/release/kikulink-emu-pipewire cargo test -p audio-capture -p audio-render --test pipewire -- --test-threads 1
target/release/kikulink-emu-pipewire cargo test -p audio-devices --test pipewire -- --test-threads 1
target/release/kikulink-emu-pipewire cargo test -p kikulink-core --test pipewire_volume -- --test-threads 1
```

Ouvrez la fenêtre avec `target/release/kikulink`. Fermer la fenêtre n'arrête pas le son. Pour quitter KikuLink, exécutez `target/release/kikulink-core --quit`.

Pour utiliser KikuLink en ligne de commande, exécutez `target/release/kikulink-core --cli`. Le [guide d'installation](setup#linux) explique comment configurer l'accès à l'adaptateur et choisir ce qui est envoyé.

Pour que KikuLink apparaisse dans le menu des applications, créez et installez les [paquets Debian](setup#linux-package).

## Compiler sous macOS {#macos}

L'application nécessite macOS 14.6 ou une version ultérieure. Installez les outils en ligne de commande de Xcode (`xcode-select --install`) et Rust, puis compilez :

```bash
export MACOSX_DEPLOYMENT_TARGET=14.6
cargo build --release -p kikulink-core-exe -p kikulink-ui
```

Pour placer `KikuLink.app` dans un fichier `.dmg`, installez cargo-about et lancez le script de création du paquet :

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
KikuLink/
├── app/
│   ├── src/
│   │   ├── core/           kikulink-core.exe: resident core, tray, IPC server, --cli
│   │   ├── ui/             kikulink.exe: the window and the tray flyout (GPUI)
│   │   ├── driver/         kikulink-driver.exe: adapter driver assign / restore, virtual audio cables (elevated)
│   │   └── hci-open/       kikulink-hci-open: takes over a controller from the kernel (Linux)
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
│   ├── app/                core (kikulink-core), ui-model and ui-host (the window's logic)
│   └── vendored/           nusb, gpui-pre-windows, accesskit-windows (patched third-party crates)
├── Cargo.toml              Cargo workspace
├── drivers/                KikuLink's own Windows drivers, in development, each a separate workspace
│   ├── kikulink-usb/     USB driver for the Bluetooth adapter
│   └── kikulink-audio/   Virtual audio cable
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
    ├── a2dp_decode/        kikulink_decode: checks / decodes the media stream in an HCI capture (.pklg)
    ├── kikulink-emu/     Virtual Bluetooth adapters for tests without hardware
    ├── kikulink-emu-*/   Emulated Bluetooth devices, and the test runner (kikulink-emu-test)
    ├── kikulink-lea-probe/ Se fait passer pour un casque LE Audio et enregistre ce qu'une source configure et envoie
    ├── kikulink-sink/   Récepteur A2DP de mesure pour un second PC sous Linux
    ├── bt-virtual-controller/ Virtual Bluetooth controllers, the library behind kikulink-emu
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

`cargo test --workspace` teste aussi la fenêtre. `ui-model` contient les règles des écrans, les traductions et la mise en forme, et s'exécute sans fenêtre.

Sous Linux ou dans WSL, `sh tools/check_macos.sh` vérifie le code macOS avec Clippy, sans qu'un Mac soit nécessaire. La CI exécute ce script pour chaque pull request.

### Écrans sans cœur ni adaptateur {#screens-without-a-core-or-an-adapter}

Lancez `kikulink.exe` avec ces variables d'environnement :

| Variable | Effet |
|:---------|:------|
| `KIKULINK_UI_DEMO` | Chemin d'un fichier JSON contenant un instantané de l'état du cœur. Le format du fichier est décrit dans `app/src/ui/src/demo.rs` |
| `KIKULINK_UI_ROUTE` | Ouvre un seul écran |
| `KIKULINK_UI_SIZE` | Définit la taille de la fenêtre |

## Paquets de version {#release-packages}

```powershell
pwsh installer/build-release.ps1 -Arch x64
```

Le script écrit ces fichiers dans `target/dist` :

- Le programme d'installation (`KikuLink-<version>-win64-setup.exe`)
- Le zip portable
- Le zip des symboles (fichiers `.pdb`, pour les vidages sur plantage)
- Le manifeste de mise à jour

**Nécessite** Inno Setup 7.1.0 (`winget install JRSoftware.InnoSetup.7 --version 7.1.0`).

La signature des mises à jour intégrées à l'application et les autres détails sont décrits dans `installer/README.md`.

## Tester sans matériel {#emu}

`kikulink-emu-test` diffuse le son de KikuLink vers un casque émulé sur le même PC. Vous n'avez besoin ni d'adaptateur Bluetooth ni de casque.

- Fonctionne sous Windows, Linux et macOS. Les commandes ci-dessous sont celles de Windows.
- L'outil de décodage nécessite **CMake** (fourni avec Visual Studio).

```bash
cmake -S tools/a2dp_decode -B build/a2dp_decode     # once: the decoder tool
cmake --build build/a2dp_decode --config Release
cargo build --release -p kikulink-core-exe -p kikulink-emu -p kikulink-emu-headset -p kikulink-emu-test
target/release/kikulink-emu-test "codecs/*"             # every codec
target/release/kikulink-emu-test "codecs/*" --jobs 8    # the same, 8 cases at a time
target/release/kikulink-emu-test sbc ldac               # only these cases
```

### Fonctionnement {#how-it-works}

```mermaid
flowchart LR
    subgraph emu["kikulink-emu"]
        c1["Adaptateur virtuel 1"] <-->|"liaison virtuelle"| c2["Adaptateur virtuel 2"]
    end
    core["kikulink-core.exe<br>--cli"] <-->|"H4 over TCP<br>(127.0.0.1)"| c1
    c2 <--> sink["Casque émulé<br>(kikulink-emu-headset)"]
    core -->|"kikulink.pklg"| dec["kikulink_decode"]
    sink -->|"sink.pklg"| dec
```

1. `kikulink-emu` fournit deux adaptateurs virtuels : un pour KikuLink et un pour le casque émulé.
2. `kikulink-emu-test` lance `kikulink-core.exe --cli` pour chaque cas. KikuLink joue un signal de test (1 kHz à gauche, 1,5 kHz à droite) au lieu du son du système.
3. `kikulink_decode` vérifie ce que KikuLink a envoyé et ce que le casque a reçu.

Chaque cas a son propre dossier de paramètres : les tests ne touchent jamais à vos vraies clés d'appairage.

### Quand un codec réussit le test {#when-a-codec-passes}

Un codec réussit le test lorsque toutes ces conditions sont remplies :

- KikuLink et le casque se sont accordés sur le codec demandé.
- `kikulink_decode` ne trouve aucun problème, d'un côté comme de l'autre.
- Le casque a reçu tous les paquets, et au moins 90 % de la durée demandée a été envoyée.
- L'audio décodé est identique des deux côtés et correspond au signal de test. L'audio LDAC, LHDC V5 et aptX Adaptive n'est pas comparé, car `kikulink_decode` ne peut pas le décoder.

### Options du test {#options}

| Option | Description |
|:-------|:------------|
| `<case> ...` | N'exécute que ces cas. `*` remplace n'importe quel texte, et `"link/*"` sélectionne un groupe entier |
| `--list` | Affiche tous les cas par groupe |
| `--jobs <n>` | Nombre de cas exécutés à la fois (1 par défaut) |
| `--duration <s>` | Secondes de diffusion par cas (5 par défaut) |
| `--kikulink <file>` | Le `kikulink-core` à tester |
| `--decoder <file>` | L'outil de décodage (par défaut `build/a2dp_decode/Release/kikulink_decode.exe`) |
| `--out <folder>` | Dossier de sortie (par défaut `tools/emu/out`) |

`--help` affiche toutes les options. D'autres groupes testent notamment LE Audio, Auracast, le micro du casque, les aides auditives et les claviers. La [note sur le programme de test](../emu-test-dev) décrit chaque groupe et les programmes nécessaires.

### Résultats {#results}

- `tools/emu/out/<case>/` contient les captures Bluetooth, les journaux, les rapports de `kikulink_decode` et les fichiers WAV décodés.
- Le code de sortie est 0 lorsqu'aucun cas n'a échoué.

{: .note }
La liaison virtuelle n'utilise pas la radio. Les tests ne montrent ni le comportement de KikuLink en cas de mauvaise réception, ni la façon dont un vrai casque restitue l'audio.

### Récepteur Linux {#linux-receiver}

`kikulink-emu` peut aussi fournir un adaptateur virtuel à Linux lui-même. Le récepteur de mesure `tools/kikulink-sink` l'utilise alors comme un vrai, ce qui permet de tester le récepteur sans matériel. Voir `tools/kikulink-sink/README.md`.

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
| Décodeur LHDC V5 | copie dans `crates/codecs/lhdcv5-dec-sys` | celle de la copie | Apache-2.0 |
| Décodeur LDAC (libldacdec) | sous-module git | celle du sous-module | MIT |
| libopus | sous-module git | v1.6.1 | BSD-3-Clause |
| Encodeur SSC | sous-module git | celle du sous-module | BSD-3-Clause |
| GPUI, crates Rust | Cargo | `Cargo.lock` | MIT / Apache-2.0 et autres (`licenses/third-party/rust-crates.txt` dans la version publiée) |

{: .warning }
Comme BTstack est lié au programme, tout KikuLink que vous compilez ne peut être utilisé et redistribué qu'à des fins personnelles et non commerciales, même si le code source de KikuLink lui-même est sous double licence Apache-2.0 ou MIT.

Voir [THIRD_PARTY_LICENSES.md](https://github.com/ThemeHackers/kiku-link/blob/main/THIRD_PARTY_LICENSES.md) pour le détail complet des licences.
