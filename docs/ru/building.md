---
title: Сборка
layout: default
parent: Главная
nav_order: 3
---

# Сборка из исходного кода
{: .no_toc }

## Содержание
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Требования {#requirements}

- **Rust** через [rustup](https://rustup.rs/). При первой сборке автоматически устанавливается версия, которую использует проект (задана в `rust-toolchain.toml`).
- **Visual Studio 2022 или новее** (или её Build Tools) с рабочей нагрузкой «Разработка классических приложений на C++»: MSVC компилирует библиотеки на C (BTstack, кодеки)
- **Git** (для подмодулей)
- **PowerShell 7** (`pwsh`) для `build.ps1` / `build.bat` (`winget install Microsoft.PowerShell`)
- **Python 3.11 или новее** для проверок (`tools/check_lang.py`)
- **Для сборки под ARM64**:
  - компонент Visual Studio «MSVC v143 - VS 2022 C++ ARM64 build tools»;
  - на компьютере x64 также «C++ Clang Compiler for Windows». `ring` из rustls собирает свой код ARM64 с помощью clang; `installer/build-release.ps1` сам находит clang из Visual Studio.

## Быстрая сборка {#quick-build}

```bash
git clone --recursive https://github.com/SeiyaFunaokaJP/BlueCaster.git
cd BlueCaster
pwsh ./build.ps1
```

Или дважды щёлкните `build.bat` в проводнике. `build.bat` запускает `build.ps1` и передаёт ему свои параметры (`build.bat -Test`). Без параметров окно консоли остаётся открытым, пока вы не нажмёте клавишу.

`build.ps1` собирает три программы в `target/release/`:

| Программа | Назначение |
|:--------|:-----|
| `bluecaster-core.exe` | Фоновое ядро: Bluetooth, звук, область уведомлений. `bluecaster-core.exe --cli` передаёт звук без окна |
| `bluecaster.exe` | Окно |
| `bluecaster-driver.exe` | Вспомогательная программа с правами администратора, которая назначает адаптеру драйвер и восстанавливает прежний: по умолчанию WinUSB, а с `--method driver` — собственный драйвер BlueCaster. Её [команды `audio-cable`](../virtual-audio-driver-dev#commands-of-bluecasters-helper) управляют собственными виртуальными аудиокабелями BlueCaster, пока экспериментальными |

{: .note }
Все три программы должны лежать в одной папке.

Для `bluecaster-driver.exe assign <instance-id> --method driver` нужен пакет собственного драйвера BlueCaster в папке `driver` рядом с программой. `build.ps1` этот пакет не собирает. Драйвер пока экспериментальный, он описан в [заметке для разработчиков](../driver-method-dev).

### Параметры {#switches}

| Параметр | Действие |
|:-------|:-------|
| `-Debug` | Профиль dev, `target/debug/` |
| `-Test` | Дополнительно запускает проверки из раздела [Тесты](#tests), кроме `check_layers.py` |
| `-Decoder` | Дополнительно собирает инструмент декодирования |
| `-Emu` | Дополнительно запускает [тест с эмулятором](#emu); `-Emu -Codecs sbc,ldac` проверяет только эти кодеки |
| `-Release -Arch x64` или `-Release -Arch arm64` | Запускает только скрипт выпуска, см. [Пакеты выпуска](#release-packages) |

**Без скрипта** (то, что запускает `build.ps1`):

```bash
cargo build --release -p bluecaster-core-exe -p bluecaster-driver -p bluecaster-ui
```

## Сборка в Linux {#linux}

В Linux можно собрать окно (`bluecaster`), программу командной строки (`bluecaster-core`) и её вспомогательную программу (`bluecaster-hci-open`). На реальном рабочем столе Linux окно ещё не проверялось. В Ubuntu 24.04 или Debian установите нужные пакеты, затем запустите сборку:

```bash
sudo apt install build-essential cmake pkg-config libpipewire-0.3-dev libclang-dev \
    libwayland-dev libxkbcommon-x11-dev libfontconfig-dev fonts-dejavu-core
cargo build --release -p bluecaster-ui -p bluecaster-core-exe -p bluecaster-hci-open
```

Тестам, которые захватывают и воспроизводят звук, нужны ещё пакеты `pipewire`, `pipewire-bin` и `wireplumber`. Тесты работают в собственном сеансе PipeWire, отдельном от сеанса рабочего стола:

```bash
cargo build --release -p bluecaster-emu-test
target/release/bluecaster-emu-pipewire cargo test -p audio-capture -p audio-render --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p audio-devices --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p bluecaster-core --test pipewire_volume -- --test-threads 1
```

Окно открывается командой `target/release/bluecaster`. Если закрыть окно, звук не прервётся. Чтобы выйти из BlueCaster, выполните `target/release/bluecaster-core --quit`.

Чтобы работать с BlueCaster из командной строки, выполните `target/release/bluecaster-core --cli`. Как настроить доступ к адаптеру и выбрать звук для передачи, описано в [руководстве по настройке](setup#linux).

Чтобы BlueCaster появился в меню приложений, соберите и установите [пакеты Debian](setup#linux-package).

## Сборка в macOS {#macos}

Для приложения нужна macOS 14.6 или новее. Установите инструменты командной строки Xcode (`xcode-select --install`) и Rust, затем запустите сборку:

```bash
export MACOSX_DEPLOYMENT_TARGET=14.6
cargo build --release -p bluecaster-core-exe -p bluecaster-ui
```

Чтобы упаковать `BlueCaster.app` в файл `.dmg`, установите cargo-about и запустите скрипт упаковки:

```bash
cargo install cargo-about --locked
sh packaging/macos/build-bundle.sh
```

Файл `.dmg` сохраняется в `target/dist`. О подписи и о том, что пользователи видят при первом запуске приложения, рассказано в `installer/README.md`.

## Если вы уже клонировали без `--recursive` {#if-you-already-cloned-without---recursive}

```bash
git submodule update --init --recursive
```

- Запускайте эту команду снова после каждого pull, который обновляет библиотеку.
- Если библиотека в `extern/` не на том коммите, что указан в `extern/versions.txt`, сборка останавливается. В сообщении об ошибке сказано, как всё же собрать с другой версией.

## Структура проекта {#project-structure}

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
    ├── bluecaster-lea-probe/ Выдаёт себя за наушники LE Audio и записывает, что настраивает и передаёт источник
    ├── bluecaster-sink/   Измерительный приёмник A2DP для второго ПК с Linux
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

## Тесты {#tests}

```bash
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
python tools/check_docs.py
python tools/check_lang.py
python tools/check_layers.py
python tools/check_lproj.py
```

`cargo test --workspace` проверяет и окно. `ui-model` содержит правила экранов, переводы и форматирование, и для его тестов окно не нужно.

В Linux или WSL команда `sh tools/check_macos.sh` проверяет код для macOS с помощью Clippy. Mac для этого не нужен. CI запускает этот скрипт для каждого pull request.

### Экраны без ядра и адаптера {#screens-without-a-core-or-an-adapter}

Запустите `bluecaster.exe` с такими переменными среды:

| Переменная | Действие |
|:---------|:-------|
| `BLUECASTER_UI_DEMO` | Путь к JSON-файлу со снимком состояния ядра. Формат файла описан в `app/src/ui/src/demo.rs` |
| `BLUECASTER_UI_ROUTE` | Открывает один экран |
| `BLUECASTER_UI_SIZE` | Задаёт размер окна |

## Пакеты выпуска {#release-packages}

```powershell
pwsh installer/build-release.ps1 -Arch x64
```

Скрипт создаёт в `target/dist` такие файлы:

- установщик (`BlueCaster-<version>-win64-setup.exe`);
- портативный ZIP-архив;
- ZIP-архив символов (файлы `.pdb`, для дампов сбоев);
- манифест обновлений.

**Требуется** Inno Setup 7.1.0 (`winget install JRSoftware.InnoSetup.7 --version 7.1.0`).

Подпись обновлений внутри приложения и остальные подробности описаны в `installer/README.md`.

## Тестирование без оборудования {#emu}

`bluecaster-emu-test` передаёт звук из BlueCaster на эмулируемые наушники на том же компьютере. Ни адаптер Bluetooth, ни наушники не нужны.

- Работает в Windows, Linux и macOS. Команды ниже приведены для Windows.
- Для инструмента декодирования нужен **CMake** (входит в Visual Studio).

```bash
cmake -S tools/a2dp_decode -B build/a2dp_decode     # once: the decoder tool
cmake --build build/a2dp_decode --config Release
cargo build --release -p bluecaster-core-exe -p bluecaster-emu -p bluecaster-emu-headset -p bluecaster-emu-test
target/release/bluecaster-emu-test "codecs/*"             # every codec
target/release/bluecaster-emu-test "codecs/*" --jobs 8    # the same, 8 cases at a time
target/release/bluecaster-emu-test sbc ldac               # only these cases
```

### Как это работает {#how-it-works}

```mermaid
flowchart LR
    subgraph emu["bluecaster-emu"]
        c1["Виртуальный адаптер 1"] <-->|"виртуальное<br>соединение"| c2["Виртуальный адаптер 2"]
    end
    core["bluecaster-core.exe<br>--cli"] <-->|"H4 через TCP<br>(127.0.0.1)"| c1
    c2 <--> sink["Эмулируемые наушники<br>(bluecaster-emu-headset)"]
    core -->|"bluecaster.pklg"| dec["bluecaster_decode"]
    sink -->|"sink.pklg"| dec
```

1. `bluecaster-emu` предоставляет два виртуальных адаптера: один для BlueCaster, другой для эмулируемых наушников.
2. `bluecaster-emu-test` запускает `bluecaster-core.exe --cli` для каждого случая. Вместо системного звука BlueCaster воспроизводит тестовый сигнал (1 кГц слева, 1,5 кГц справа).
3. `bluecaster_decode` проверяет, что отправил BlueCaster и что получили наушники.

У каждого случая своя папка настроек, поэтому тесты не затрагивают ваши настоящие ключи сопряжения.

### Когда кодек проходит тест {#when-a-codec-passes}

Кодек проходит тест, если выполнены все условия:

- BlueCaster и наушники согласовали запрошенный кодек.
- `bluecaster_decode` не находит проблем ни на одной из сторон.
- Наушники получили все пакеты, и отправлено не менее 90% запрошенной длительности.
- Декодированный звук одинаков на обеих сторонах и совпадает с тестовым сигналом. Звук LDAC, LHDC V5 и aptX Adaptive не сравнивается, потому что `bluecaster_decode` не может его декодировать.

### Параметры теста {#options}

| Параметр | Описание |
|:-------|:------------|
| `<case> ...` | Выполнить только эти случаи. `*` заменяет любой текст, а `"link/*"` выбирает целую группу |
| `--list` | Показать все случаи по группам |
| `--jobs <n>` | Сколько случаев выполнять одновременно (по умолчанию 1) |
| `--duration <s>` | Длительность передачи на случай в секундах (по умолчанию 5) |
| `--bluecaster <file>` | Проверяемый `bluecaster-core` |
| `--decoder <file>` | Инструмент декодирования (по умолчанию `build/a2dp_decode/Release/bluecaster_decode.exe`) |
| `--out <folder>` | Папка результатов (по умолчанию `tools/emu/out`) |

Все параметры показывает `--help`. Другие группы проверяют LE Audio, Auracast, микрофон гарнитуры, слуховые аппараты, клавиатуры и многое другое. Каждая группа и нужные ей программы описаны в [заметке о программе тестирования](../emu-test-dev).

### Результаты {#results}

- В `tools/emu/out/<case>/` лежат записи Bluetooth, журналы, отчёты `bluecaster_decode` и декодированные файлы WAV.
- Код выхода равен 0, если ни один случай не завершился ошибкой.

{: .note }
В виртуальном соединении нет радиоканала. Тесты не показывают, как BlueCaster работает при плохом приёме и как звучат настоящие наушники.

### Приёмник в Linux {#linux-receiver}

`bluecaster-emu` может предоставить виртуальный адаптер и самой Linux. Измерительный приёмник `tools/bluecaster-sink` использует его как настоящий, поэтому приёмник можно проверить без оборудования. См. `tools/bluecaster-sink/README.md`.

## Зависимости {#dependencies}

Крейты Rust загружает Cargo. Их версии зафиксированы в `Cargo.lock`, а `cargo deny check` проверяет их лицензии.

| Библиотека | Способ | Зафиксированная версия | Лицензия |
|:--------|:-------|:---------------|:--------|
| BTstack | подмодуль git | v1.8.3-39-g9edb5d82e | BTstack License (в духе BSD-3-Clause с условием о некоммерческом использовании) |
| Кодек SBC из Bluedroid | кодировщик перенесён на Rust; декодер и кодек mSBC для микрофона — из копии в BTstack | как в BTstack | Apache-2.0 |
| rijndael | входит в BTstack (`3rd-party/rijndael`) | как в BTstack | Общественное достояние (Public Domain) |
| liblc3 (lc3-google) | входит в BTstack (`3rd-party/lc3-google`) | как в BTstack | Apache-2.0 |
| micro-ecc | входит в BTstack (`3rd-party/micro-ecc`) | как в BTstack | BSD-2-Clause |
| libldac (AOSP) | подмодуль git | android-15.0.0_r36-4-geeee1a3 | Apache-2.0 |
| libopenaptx | подмодуль git | 0.2.0 (не обновлять) | LGPL-2.1+ |
| fdk-aac | подмодуль git | v3.0.0 | FDK AAC License |
| Кодировщик LHDC V5 | подмодуль git | как зафиксировано | Apache-2.0 |
| Декодер LHDC V5 | копия в `crates/codecs/lhdcv5-dec-sys` | как скопировано | Apache-2.0 |
| Декодер LDAC (libldacdec) | подмодуль git | как зафиксировано | MIT |
| libopus | подмодуль git | v1.6.1 | BSD-3-Clause |
| Кодировщик SSC | подмодуль git | как зафиксировано | BSD-3-Clause |
| GPUI, крейты Rust | Cargo | `Cargo.lock` | MIT / Apache-2.0 и другие (`licenses/third-party/rust-crates.txt` в выпуске) |

{: .warning }
BTstack компонуется в программу, поэтому любую собранную вами копию BlueCaster можно использовать и распространять только в личных некоммерческих целях. Это так, хотя сам исходный код BlueCaster распространяется по двойной лицензии Apache-2.0 или MIT.

Полные сведения о лицензиях см. в [THIRD_PARTY_LICENSES.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/THIRD_PARTY_LICENSES.md).
