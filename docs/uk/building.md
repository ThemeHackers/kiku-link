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
- **Python 3.11 або новіший** для перевірок (`tools/check_lang.py`)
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
| `bluecaster-driver.exe` | Допоміжна програма з правами адміністратора, яка встановлює драйвер для адаптера й відновлює попередній: за замовчуванням WinUSB, а з `--method driver` — власний драйвер BlueCaster. Її [команди `audio-cable`](../virtual-audio-driver-dev#commands-of-bluecasters-helper) керують власними віртуальними аудіокабелями BlueCaster, поки що експериментальними |

{: .note }
Тримайте всі три програми в одній папці.

Для `bluecaster-driver.exe assign <instance-id> --method driver` потрібен пакет власного драйвера BlueCaster у папці `driver` поруч із програмою. `build.ps1` цей пакет не збирає. Драйвер поки що експериментальний, його описано в [нотатці для розробників](../driver-method-dev).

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

У Linux можна зібрати вікно (`bluecaster`), програму командного рядка (`bluecaster-core`) та її допоміжну програму (`bluecaster-hci-open`). На справжньому робочому столі Linux вікно ще не перевіряли. В Ubuntu 24.04 або Debian установіть потрібні пакети, потім запустіть збирання:

```bash
sudo apt install build-essential cmake pkg-config libpipewire-0.3-dev libclang-dev \
    libwayland-dev libxkbcommon-x11-dev libfontconfig-dev fonts-dejavu-core
cargo build --release -p bluecaster-ui -p bluecaster-core-exe -p bluecaster-hci-open
```

Тестам, які захоплюють і відтворюють звук, потрібні також пакети `pipewire`, `pipewire-bin` і `wireplumber`. Тести працюють у власному сеансі PipeWire, окремому від сеансу робочого столу:

```bash
cargo build --release -p bluecaster-emu-test
target/release/bluecaster-emu-pipewire cargo test -p audio-capture -p audio-render --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p audio-devices --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p bluecaster-core --test pipewire_volume -- --test-threads 1
```

Вікно відкривається командою `target/release/bluecaster`. Якщо закрити вікно, звук не перерветься. Щоб вийти з BlueCaster, виконайте `target/release/bluecaster-core --quit`.

Щоб користуватися BlueCaster з командного рядка, виконайте `target/release/bluecaster-core --cli`. Як налаштувати доступ до адаптера й вибрати звук для передавання, пояснено в [посібнику з налаштування](setup#linux).

Щоб BlueCaster з'явився в меню програм, зберіть і встановіть [пакети Debian](setup#linux-package).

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
    ├── bluecaster-lea-probe/ Видає себе за навушники LE Audio й записує, що налаштовує та передає джерело
    ├── bluecaster-sink/   Вимірювальний приймач A2DP для другого ПК з Linux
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

## Тести {#tests}

```bash
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
python tools/check_docs.py
python tools/check_lang.py
python tools/check_layers.py
python tools/check_lproj.py
```

`cargo test --workspace` перевіряє й вікно. `ui-model` містить правила екранів, переклади й форматування, і для його тестів вікно не потрібне.

У Linux або WSL команда `sh tools/check_macos.sh` перевіряє код для macOS за допомогою Clippy. Mac для цього не потрібен. CI запускає цей скрипт для кожного pull request.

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

## Тестування без обладнання {#emu}

`bluecaster-emu-test` передає звук із BlueCaster на емульовані навушники на тому самому ПК. Ні адаптер Bluetooth, ні навушники не потрібні.

- Працює у Windows, Linux і macOS. Наведені нижче команди призначено для Windows.
- Для інструмента декодування потрібен **CMake** (входить до Visual Studio).

```bash
cmake -S tools/a2dp_decode -B build/a2dp_decode     # once: the decoder tool
cmake --build build/a2dp_decode --config Release
cargo build --release -p bluecaster-core-exe -p bluecaster-emu -p bluecaster-emu-headset -p bluecaster-emu-test
target/release/bluecaster-emu-test "codecs/*"             # every codec
target/release/bluecaster-emu-test "codecs/*" --jobs 8    # the same, 8 cases at a time
target/release/bluecaster-emu-test sbc ldac               # only these cases
```

### Як це працює {#how-it-works}

```mermaid
flowchart LR
    subgraph emu["bluecaster-emu"]
        c1["Віртуальний адаптер 1"] <-->|"віртуальне<br>з'єднання"| c2["Віртуальний адаптер 2"]
    end
    core["bluecaster-core.exe<br>--cli"] <-->|"H4 over TCP<br>(127.0.0.1)"| c1
    c2 <--> sink["Емульовані навушники<br>(bluecaster-emu-headset)"]
    core -->|"bluecaster.pklg"| dec["bluecaster_decode"]
    sink -->|"sink.pklg"| dec
```

1. `bluecaster-emu` надає два віртуальні адаптери: один для BlueCaster, інший для емульованих навушників.
2. `bluecaster-emu-test` запускає `bluecaster-core.exe --cli` для кожного випадку. Замість системного звуку BlueCaster відтворює тестовий тон (1 кГц ліворуч, 1,5 кГц праворуч).
3. `bluecaster_decode` перевіряє, що надіслав BlueCaster і що отримали навушники.

Кожен випадок має власну папку налаштувань, тож тести ніколи не зачіпають ваші справжні ключі створення пари.

### Коли кодек проходить тест {#when-a-codec-passes}

Кодек проходить тест, якщо виконано всі умови:

- BlueCaster і навушники узгодили саме той кодек, який запитано.
- `bluecaster_decode` не знаходить проблем на жодному боці.
- Навушники отримали всі пакети, і надіслано щонайменше 90 % запитаної тривалості.
- Декодований звук однаковий на обох боках і збігається з тестовим тоном. Звук LDAC, LHDC V5 і aptX Adaptive не порівнюється, бо `bluecaster_decode` не може його декодувати.

### Параметри {#options}

| Параметр | Опис |
|:-------|:------------|
| `<case> ...` | Виконати лише ці випадки. `*` заміняє будь-який текст, а `"link/*"` вибирає цілу групу |
| `--list` | Показати всі випадки за групами |
| `--jobs <n>` | Скільки випадків виконувати одночасно (за замовчуванням 1) |
| `--duration <s>` | Тривалість передавання для кожного випадку, с (за замовчуванням 5) |
| `--bluecaster <file>` | `bluecaster-core` для перевірки |
| `--decoder <file>` | Інструмент декодування (за замовчуванням `build/a2dp_decode/Release/bluecaster_decode.exe`) |
| `--out <folder>` | Вихідна папка (за замовчуванням `tools/emu/out`) |

Усі параметри показує `--help`. Інші групи перевіряють LE Audio, Auracast, мікрофон гарнітури, слухові апарати, клавіатури тощо. Кожну групу та потрібні їй програми описано в [нотатці про програму тестування](../emu-test-dev).

### Результати {#results}

- У `tools/emu/out/<case>/` зберігаються записи Bluetooth, журнали, звіти `bluecaster_decode` і декодовані файли WAV.
- Код виходу дорівнює 0, якщо жоден випадок не завершився помилкою.

{: .note }
У віртуальному з'єднанні немає радіоканалу. Тести не показують, як BlueCaster працює за поганого сигналу і як звучать справжні навушники.

### Приймач у Linux {#linux-receiver}

`bluecaster-emu` може надати віртуальний адаптер і самій Linux. Вимірювальний приймач `tools/bluecaster-sink` використовує його як справжній, тож приймач можна тестувати без обладнання. Див. `tools/bluecaster-sink/README.md`.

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
| Декодер LHDC V5 | копія в `crates/codecs/lhdcv5-dec-sys` | як скопійовано | Apache-2.0 |
| Декодер LDAC (libldacdec) | підмодуль git | як зафіксовано | MIT |
| libopus | підмодуль git | v1.6.1 | BSD-3-Clause |
| Кодувальник SSC | підмодуль git | як зафіксовано | BSD-3-Clause |
| GPUI, Rust-крейти | Cargo | `Cargo.lock` | MIT / Apache-2.0 та інші (`licenses/third-party/rust-crates.txt` у випуску) |

{: .warning }
Оскільки BTstack скомпоновано з програмою, будь-яку зібрану вами копію BlueCaster можна використовувати й поширювати лише в особистих некомерційних цілях, хоча сам вихідний код BlueCaster поширюється за подвійною ліцензією Apache-2.0 або MIT.

Повні відомості про ліцензії див. у [THIRD_PARTY_LICENSES.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/THIRD_PARTY_LICENSES.md).
