---
title: Збирання
layout: default
parent: Головна
nav_order: 3
---

# Збирання з вихідного коду
{: .no_toc }

## Зміст
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Вимоги {#requirements}

- **Rust** через [rustup](https://rustup.rs/). Під час першої збірки автоматично встановлюється версія, яку використовує проєкт (задана в `rust-toolchain.toml`).
- **Visual Studio 2022 або новіша** (або її Build Tools) з робочим навантаженням «Desktop development with C++», бо бібліотеки C (BTstack, кодеки) компілює MSVC
- **Git** (для підмодулів)
- **PowerShell 7** (`pwsh`) для `build.ps1` / `build.bat` (`winget install Microsoft.PowerShell`)
- **Python 3.11 або новіший** для перевірок (`tools/check_lang.py`) і [тесту з емулятором](#emu)
- **Для збірок ARM64**:
  - Компонент Visual Studio «MSVC v143 - VS 2022 C++ ARM64 build tools»
  - На ПК x64 також «C++ Clang Compiler for Windows». `ring` із rustls асемблює свій код ARM64 за допомогою clang; `installer/build-release.ps1` автоматично знаходить clang із Visual Studio.

## Швидке збирання {#quick-build}

```bash
git clone --recursive https://github.com/SeiyaFunaokaJP/BlueCaster.git
cd BlueCaster
pwsh ./build.ps1
```

Або двічі клацніть `build.bat` у Провіднику. `build.bat` запускає `build.ps1` і передає йому свої ключі (`build.bat -Test`). Без ключів вікно консолі залишається відкритим, доки ви не натиснете будь-яку клавішу.

`build.ps1` збирає три програми в `target/release/`:

| Програма | Призначення |
|:---------|:------------|
| `bluecaster-core.exe` | Резидентне ядро: Bluetooth, звук, область сповіщень. `bluecaster-core.exe --cli` передає звук без вікна |
| `bluecaster.exe` | Вікно |
| `bluecaster-driver.exe` | Допоміжна програма з правами адміністратора, яка встановлює й відновлює драйвер WinUSB |

{: .note }
Тримайте всі три програми в одній папці.

### Ключі {#switches}

| Ключ | Дія |
|:-----|:----|
| `-Debug` | Профіль dev, `target/debug/` |
| `-Test` | Додатково запускає перевірки з розділу [Тести](#tests), крім `check_layers.py` |
| `-Decoder` | Додатково збирає інструмент декодування |
| `-Emu` | Додатково запускає [тест з емулятором](#emu); `-Emu -Codecs sbc,ldac` перевіряє лише ці кодеки |
| `-Release -Arch x64` або `-Release -Arch arm64` | Запускає лише скрипт випуску, див. [Пакети випуску](#release-packages) |

**Без скрипту** (що запускає `build.ps1`):

```bash
cargo build --release -p bluecaster-core-exe -p bluecaster-driver -p bluecaster-ui
```

## Збирання в Linux {#linux}

У Linux можна зібрати програму командного рядка `bluecaster-core` та її допоміжну програму `bluecaster-hci-open`. Версії з вікном для Linux немає. В Ubuntu 24.04 або Debian установіть потрібні пакети, потім запустіть збирання:

```bash
sudo apt install build-essential cmake pkg-config libpipewire-0.3-dev libclang-dev
cargo build --release -p bluecaster-core-exe -p bluecaster-hci-open
```

Тестам, які захоплюють звук, потрібні також пакети `pipewire`, `pipewire-bin` і `wireplumber`. Тести працюють у власному сеансі PipeWire, окремому від сеансу робочого столу:

```bash
python3 tools/emu/pipewire_session.py cargo test -p audio-capture --test pipewire -- --test-threads 1
```

Програма запускається командою `target/release/bluecaster-core --cli`. Як налаштувати доступ до адаптера й вибрати звук для передавання, пояснено в [посібнику з налаштування](setup#linux).

## Збирання в macOS {#macos}

Для програми потрібна macOS 14.6 або новіша. Установіть інструменти командного рядка Xcode (`xcode-select --install`) і Rust, потім запустіть збирання:

```bash
export MACOSX_DEPLOYMENT_TARGET=14.6
cargo build --release -p bluecaster-core-exe -p bluecaster-ui
```

Щоб запакувати `BlueCaster.app` у файл `.dmg`, установіть cargo-about і запустіть скрипт пакування:

```bash
cargo install cargo-about --locked
sh packaging/macos/build-bundle.sh
```

Файл `.dmg` зберігається в `target/dist`. Про підписування й про те, що користувачі бачать під час першого відкриття програми, див. `installer/README.md`.

## Якщо ви вже клонували без `--recursive` {#if-you-already-cloned-without---recursive}

```bash
git submodule update --init --recursive
```

- Виконайте цю команду знову після pull, який оновлює бібліотеку.
- Якщо бібліотека в `extern/` не на коміті, указаному в `extern/versions.txt`, збирання зупиняється. У повідомленні про помилку пояснено, як усе ж зібрати іншу версію.

## Структура проєкту {#project-structure}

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

## Тести {#tests}

```bash
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
python tools/check_lang.py
python tools/check_layers.py
```

`cargo test --workspace` перевіряє й вікно. `ui-model` містить правила екранів, переклади й форматування, і для його тестів вікно не потрібне.

### Екрани без ядра й адаптера {#screens-without-a-core-or-an-adapter}

Запустіть `bluecaster.exe` з такими змінними середовища:

| Змінна | Дія |
|:-------|:----|
| `BLUECASTER_UI_DEMO` | Шлях до JSON-файлу зі знімком стану ядра. Формат файлу описано в `app/src/ui/src/demo.rs` |
| `BLUECASTER_UI_ROUTE` | Відкриває один екран |
| `BLUECASTER_UI_SIZE` | Задає розмір вікна |

## Пакети випуску {#release-packages}

```powershell
pwsh installer/build-release.ps1 -Arch x64
```

Скрипт записує в `target/dist` такі файли:

- Інсталятор (`BlueCaster-<version>-win64-setup.exe`)
- Портативний ZIP-архів
- ZIP-архів символів (файли `.pdb` для аварійних дампів)
- Маніфест оновлювача

**Потрібен** Inno Setup 7.1.0 (`winget install JRSoftware.InnoSetup.7 --version 7.1.0`).

Про підписування оновлень у програмі та інші подробиці див. `installer/README.md`.

## Тестування без обладнання (tools/emu) {#emu}

`tools/emu` передає кожен кодек із BlueCaster на віртуальний Bluetooth-приймач на тому самому ПК — без адаптера й навушників.

- Працює у Windows, Linux і macOS. Наведені нижче команди призначено для Windows. У Linux CI запускає лише деякі випадки SBC і [налагоджувального пристрою (debug peer)](../debug-peer), а в macOS — лише один випадок SBC.
- Для інструмента декодування потрібен **CMake** (входить до Visual Studio).

```bash
python tools/emu/setup_env.py                       # once: creates tools/emu/.venv with pinned packages
cmake -S tools/a2dp_decode -B build/a2dp_decode     # once: the decoder tool
cmake --build build/a2dp_decode --config Release
cargo build --release -p bluecaster-core-exe
python tools/emu/run_test.py                        # every codec and negotiation case
python tools/emu/run_test.py --jobs 8               # same, but 8 cases at a time
```

### Як це працює {#how-it-works}

```mermaid
flowchart LR
    subgraph emu["emu_sink.py (Bumble)"]
        c1["Віртуальний контролер 1"] <-->|"зв'язок усередині<br>процесу"| c2["Віртуальний контролер 2"]
        c2 <--> sink["Приймач A2DP"]
    end
    core["bluecaster-core.exe<br>--cli"] <-->|"H4 over TCP<br>(127.0.0.1)"| c1
    core -->|"bluecaster.pklg"| dec["bluecaster_decode"]
    sink -->|"sink.pklg"| dec
```

1. `emu_sink.py` запускає два віртуальні контролери [Bumble](https://github.com/google/bumble), з'єднані всередині процесу.
   - Приймач пропонує SBC (з підтримкою SBC XQ), AAC, aptX, aptX HD, aptX LL, LDAC, LHDC V5, FastStream, Opus, Opus 05, aptX Adaptive і SSC.
2. `run_test.py` запускає `bluecaster-core.exe --cli` для кожного кодека з параметрами для розробки:
   - `--hci-tcp`: віртуальний контролер замість WinUSB
   - `--test-tone`: 1 kHz ліворуч / 1,5 kHz праворуч замість системного звуку
   - `--duration`
   - `--hci-capture`
   - Змінна середовища `BLUECASTER_CONFIG_DIR` спрямовує BlueCaster в окрему папку параметрів, тож сполучення з віртуальним приймачем ніколи не зачіпає ваших справжніх ключів зв'язку.
3. Потім `bluecaster_decode` перевіряє обидва записи HCI (бік приймача — з ключем `--received`).

### Коли кодек проходить тест {#when-a-codec-passes}

Кодек проходить тест, якщо виконано всі умови:

- узгоджено саме той кодек, який запитано
- `bluecaster_decode` не знаходить проблем ні на боці надсилання, ні на боці приймання
- приймач отримав кожен медіапакет і кожен кадр, надісланий BlueCaster, і надіслано щонайменше 90 % запитаної тривалості звуку
- декодований звук однаковий на обох боках і збігається з тестовим тоном (крім LDAC, LHDC V5 і aptX Adaptive, для яких немає декодера з відкритим кодом)

### Параметри {#options}

| Параметр | Опис |
|:-------|:------------|
| `--codecs sbc aac ...` | Перевірити лише ці кодеки (`sbc sbcxq aac aptx aptxhd aptxll ldac lhdcv5 faststream opus opus05`) або випадки узгодження (частоти дискретизації, низькі bitpool, конфігурації кадрів SBC, aptX Adaptive, SSC, ...; `-h` виводить їх список); за замовчуванням: усі |
| `--le-audio [case ...]` | Натомість виконати випадки LE Audio (за замовчуванням: усі) |
| `--auracast [case ...]` | Натомість виконати випадки Auracast (за замовчуванням: усі) |
| `--scan [case ...]` | Натомість виконати випадки пошуку пристроїв (`eir`, `name-request`, `le-audio`) |
| `--sink [case ...]` | Натомість виконати випадки інструмента приймача A2DP: імітований телефон відтворює для BlueCaster потік кожного кодека; також перевіряються гучність, одночасний потік на навушники й передавання з BlueCaster на BlueCaster |
| `--link [case ...]` | Натомість виконати випадки з'єднання (відключення, повторні підключення, підключення з ініціативи пристрою; `-h` виводить їх список) |
| `--voice [case ...]` | Натомість виконати випадки мікрофона гарнітури (HFP) |
| `--le-pairing [case ...]` | Натомість виконати випадки, у яких один пристрій сполучається і через LE, і через Classic |
| `--multi [case ...]` | Натомість виконати випадки з кількома навушниками |
| `--asha [case ...]` | Натомість виконати випадки слухових апаратів |
| `--hid [case ...]` | Натомість виконати випадки клавіатур і мишей |
| `--peer [case ...]` | Натомість виконати випадки [налагоджувального пристрою (debug peer)](../debug-peer) |
| `--jobs <n>` | Скільки випадків виконувати одночасно (за замовчуванням 1) |
| `--duration <s>` | Тривалість передавання для кожного кодека, с (за замовчуванням 5) |
| `--max-packet <bytes>` | Передається BlueCaster (максимальний розмір медіапакета, див. [Використання](usage)) |
| `--bluecaster <exe>` | Ядро для перевірки (за замовчуванням `target/release/bluecaster-core.exe`) |
| `--decoder <exe>` | Інструмент декодування (за замовчуванням `<build-dir>/a2dp_decode/<config>/bluecaster_decode.exe`) |
| `--rust-controller <program>` | Виконати випадки на віртуальних адаптерах указаного `bluecaster-emu` замість адаптерів Bumble (лише деякі випадки; список виводить `-h`) |
| `--build-dir <dir>`, `--config <cfg>` | Де зібрано інструмент декодування (за замовчуванням `build`, `Release`) |
| `--base-port <port>` | Перший порт TCP (за замовчуванням 9101; випадки LE Audio використовують +100); змініть його, щоб запускати кілька тестів одночасно |
| `--out <dir>` | Вихідна папка (за замовчуванням `tools/emu/out`) |

### Результати {#results}

- Для кожного кодека в `tools/emu/out/<codec>/` зберігаються записи (`bluecaster.pklg`, `sink.pklg`), журнали, звіти `bluecaster_decode` і декодовані файли WAV.
- Код виходу дорівнює 0, якщо всі кодеки пройшли тест.

{: .note }
Віртуальне з'єднання не має радіо. Тест перевіряє кодування, пакетизацію, сигналізацію AVDTP / L2CAP і сумісність із незалежним стеком Bluetooth (Bumble). Умови радіоканалу, таймінги на справжньому обладнанні чи те, як справжні навушники відтворюють звук, тест не перевіряє.

Пакети Bumble — лише засоби тестування й не входять до BlueCaster (див. THIRD_PARTY_LICENSES.md).

### Приймач у Linux (emu_vhci.py) {#linux-receiver-emu_vhcipy}

`emu_vhci.py` робить те саме для стеку Bluetooth Linux.

- У Linux `emu_vhci.py` під'єднує до BlueZ віртуальний адаптер через `/dev/vhci`.
- Вимірювальний приймач `tools/linux_sink` потім використовує цей адаптер як справжній.
- Так приймач можна тестувати без обладнання, за потреби із втраченими або затриманими медіапакетами (`--drop`, `--stall`).
- Див. `tools/linux_sink/README.md`.

## Залежності {#dependencies}

Rust-крейти завантажує Cargo. Їхні версії зафіксовано в `Cargo.lock`, а `cargo deny check` перевіряє їхні ліцензії.

| Бібліотека | Спосіб | Зафіксована версія | Ліцензія |
|:--------|:-------|:---------------|:--------|
| BTstack | підмодуль git | v1.8.3-39-g9edb5d82e | BTstack License (у стилі BSD-3-Clause з умовою щодо некомерційного використання) |
| Кодек SBC з Bluedroid | кодувальник перенесено на Rust; декодер і кодек mSBC для мікрофона — з копії в BTstack | як у BTstack | Apache-2.0 |
| rijndael | входить до BTstack (`3rd-party/rijndael`) | як у BTstack | Суспільне надбання |
| liblc3 (lc3-google) | входить до BTstack (`3rd-party/lc3-google`) | як у BTstack | Apache-2.0 |
| micro-ecc | входить до BTstack (`3rd-party/micro-ecc`) | як у BTstack | BSD-2-Clause |
| libldac (AOSP) | підмодуль git | android-15.0.0_r36-4-geeee1a3 | Apache-2.0 |
| libopenaptx | підмодуль git | 0.2.0 (не оновлювати) | LGPL-2.1+ |
| fdk-aac | підмодуль git | v3.0.0 | FDK AAC License |
| Кодувальник LHDC V5 | підмодуль git | як зафіксовано | Apache-2.0 |
| libopus | підмодуль git | v1.6.1 | BSD-3-Clause |
| Кодувальник SSC | підмодуль git | як зафіксовано | BSD-3-Clause |
| GPUI, Rust-крейти | Cargo | `Cargo.lock` | MIT / Apache-2.0 та інші (`licenses/third-party/rust-crates.txt` у випуску) |

{: .warning }
Оскільки BTstack скомпоновано з програмою, будь-яку зібрану вами копію BlueCaster можна використовувати й поширювати лише в особистих некомерційних цілях, хоча сам вихідний код BlueCaster поширюється за подвійною ліцензією Apache-2.0 або MIT.

Повні відомості про ліцензії див. у [THIRD_PARTY_LICENSES.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/THIRD_PARTY_LICENSES.md).
