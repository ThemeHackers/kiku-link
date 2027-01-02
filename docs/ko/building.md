---
title: 빌드
layout: default
parent: 홈
nav_order: 3
---

# 소스에서 빌드
{: .no_toc }

## 목차
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## 요구 사항 {#requirements}

- [rustup](https://rustup.rs/)으로 설치한 **Rust**. 이 프로젝트에서 사용하는 버전(`rust-toolchain.toml`에서 지정)은 처음 빌드할 때 자동으로 설치됩니다
- "C++를 사용한 데스크톱 개발" 워크로드가 설치된 **Visual Studio 2022 이상**(또는 Build Tools). C 라이브러리(BTstack, 코덱)를 MSVC로 컴파일하기 때문입니다
- **Git** (서브모듈용)
- `build.ps1` / `build.bat`용 **PowerShell 7** (`pwsh`, `winget install Microsoft.PowerShell`)
- 검사(`tools/check_lang.py`)용 **Python 3.11 이상**
- **ARM64 빌드**:
  - Visual Studio 구성 요소 "MSVC v143 - VS 2022 C++ ARM64 build tools"
  - x64 PC에서는 "C++ Clang Compiler for Windows"도 필요합니다. rustls의 `ring`이 ARM64 코드를 clang으로 어셈블합니다. `installer/build-release.ps1`이 Visual Studio의 clang을 자동으로 찾습니다.

## 빠른 빌드 {#quick-build}

```bash
git clone --recursive https://github.com/SeiyaFunaokaJP/BlueCaster.git
cd BlueCaster
pwsh ./build.ps1
```

탐색기에서 `build.bat`을 더블클릭해도 됩니다. `build.bat`은 `build.ps1`을 실행하고 스위치도 그대로 전달합니다(`build.bat -Test`). 스위치 없이 실행하면 키를 누를 때까지 콘솔 창이 열려 있습니다.

`build.ps1`은 세 프로그램을 `target/release/`에 만듭니다.

| 프로그램 | 역할 |
|:---------|:-----|
| `bluecaster-core.exe` | 상주 코어: Bluetooth, 오디오, 트레이. `bluecaster-core.exe --cli`를 쓰면 창 없이 스트리밍합니다 |
| `bluecaster.exe` | 창 |
| `bluecaster-driver.exe` | 어댑터의 드라이버를 할당하고 이전 드라이버를 복원하는, 관리자 권한으로 실행되는 도우미. 기본값은 WinUSB이며, `--method driver`를 추가하면 BlueCaster 자체 드라이버를 할당합니다. [`audio-cable` 명령](../virtual-audio-driver-dev#commands-of-bluecasters-helper)으로는 아직 실험적인 BlueCaster 자체 가상 오디오 케이블을 관리합니다 |

{: .note }
세 프로그램은 같은 폴더에 두세요.

`bluecaster-driver.exe assign <instance-id> --method driver`를 사용하려면 프로그램과 같은 위치의 `driver` 폴더에 BlueCaster 자체 드라이버 패키지가 있어야 합니다. `build.ps1`은 이 패키지를 빌드하지 않습니다. 이 드라이버는 아직 실험적이며, 자세한 내용은 [개발자 노트](../driver-method-dev)를 참고하세요.

### 스위치 {#switches}

| 스위치 | 효과 |
|:-------|:-----|
| `-Debug` | 개발 프로필, `target/debug/` |
| `-Test` | [테스트](#tests)의 검사도 실행(`check_layers.py` 제외) |
| `-Decoder` | 디코더 도구도 빌드 |
| `-Emu` | [에뮬레이터 테스트](#emu)도 실행. `-Emu -Codecs sbc,ldac`는 지정한 코덱만 테스트 |
| `-Release -Arch x64` 또는 `-Release -Arch arm64` | 릴리스 스크립트만 실행. [릴리스 패키지](#release-packages) 참고 |

**스크립트 없이 빌드하려면** (`build.ps1`이 실행하는 명령):

```bash
cargo build --release -p bluecaster-core-exe -p bluecaster-driver -p bluecaster-ui
```

## Linux에서 빌드하기 {#linux}

Linux에서는 창(`bluecaster`), 명령줄 프로그램(`bluecaster-core`), 그 도우미(`bluecaster-hci-open`)를 빌드할 수 있습니다. 창은 아직 실제 Linux 데스크톱에서 테스트하지 않았습니다. Ubuntu 24.04나 Debian에서는 필요한 패키지를 설치한 다음 빌드하세요.

```bash
sudo apt install build-essential cmake pkg-config libpipewire-0.3-dev libclang-dev \
    libwayland-dev libxkbcommon-x11-dev libfontconfig-dev fonts-dejavu-core
cargo build --release -p bluecaster-ui -p bluecaster-core-exe -p bluecaster-hci-open
```

소리를 캡처하고 재생하는 테스트에는 `pipewire`, `pipewire-bin`, `wireplumber` 패키지도 필요합니다. 이 테스트는 데스크톱의 PipeWire 세션과 분리된 자체 세션에서 실행됩니다.

```bash
cargo build --release -p bluecaster-emu-test
target/release/bluecaster-emu-pipewire cargo test -p audio-capture -p audio-render --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p audio-devices --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p bluecaster-core --test pipewire_volume -- --test-threads 1
```

창을 열려면 `target/release/bluecaster`를 실행하세요. 창을 닫아도 소리는 멈추지 않습니다. BlueCaster를 종료하려면 `target/release/bluecaster-core --quit`을 실행하세요.

명령줄에서 사용하려면 `target/release/bluecaster-core --cli`를 실행하세요. 어댑터 접근 설정과 보낼 소리 선택은 [설치 가이드](setup#linux)에서 설명합니다.

앱 메뉴에 BlueCaster를 표시하려면 [Debian 패키지](setup#linux-package)를 빌드해서 설치하세요.

## macOS에서 빌드하기 {#macos}

앱에는 macOS 14.6 이상이 필요합니다. Xcode 명령줄 도구(`xcode-select --install`)와 Rust를 설치한 다음 빌드하세요.

```bash
export MACOSX_DEPLOYMENT_TARGET=14.6
cargo build --release -p bluecaster-core-exe -p bluecaster-ui
```

`BlueCaster.app`을 `.dmg`로 패키징하려면 cargo-about을 설치하고 번들 스크립트를 실행하세요.

```bash
cargo install cargo-about --locked
sh packaging/macos/build-bundle.sh
```

`.dmg`는 `target/dist`에 저장됩니다. 서명 방법과 앱을 처음 열 때 사용자에게 표시되는 내용은 `installer/README.md`에서 설명합니다.

## `--recursive` 없이 이미 클론한 경우 {#if-you-already-cloned-without---recursive}

```bash
git submodule update --init --recursive
```

- pull로 라이브러리가 업데이트된 뒤에도 다시 실행하세요.
- `extern/`의 라이브러리가 `extern/versions.txt`에 적힌 커밋과 다르면 빌드가 멈춥니다. 그래도 다른 버전으로 빌드하는 방법은 오류 메시지에 나옵니다.

## 프로젝트 구조 {#project-structure}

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
    ├── bluecaster-lea-probe/ LE Audio 헤드폰으로 동작하면서 송신 기기가 설정하고 보내는 내용을 기록하는 도구
    ├── bluecaster-sink/   Linux를 실행하는 두 번째 PC에서 쓰는 측정용 A2DP 수신기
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

## 테스트 {#tests}

```bash
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
python tools/check_docs.py
python tools/check_lang.py
python tools/check_layers.py
python tools/check_lproj.py
```

`cargo test --workspace`는 창도 테스트합니다. 각 화면의 규칙, 번역, 서식은 `ui-model`에 있어 창 없이 테스트할 수 있습니다.

Linux나 WSL에서 `sh tools/check_macos.sh`를 실행하면 Mac 없이도 macOS용 코드를 Clippy로 검사할 수 있습니다. CI도 풀 리퀘스트마다 이 스크립트를 실행합니다.

### 코어나 어댑터 없이 화면 확인하기 {#screens-without-a-core-or-an-adapter}

다음 환경 변수를 지정하고 `bluecaster.exe`를 실행하세요.

| 변수 | 효과 |
|:-----|:-----|
| `BLUECASTER_UI_DEMO` | 코어 상태의 스냅샷이 담긴 JSON 파일 경로. 파일 형식은 `app/src/ui/src/demo.rs`에 설명되어 있습니다 |
| `BLUECASTER_UI_ROUTE` | 특정 화면을 엽니다 |
| `BLUECASTER_UI_SIZE` | 창 크기를 정합니다 |

## 릴리스 패키지 {#release-packages}

```powershell
pwsh installer/build-release.ps1 -Arch x64
```

위 명령은 다음 파일을 `target/dist`에 만듭니다.

- 설치 프로그램(`BlueCaster-<version>-win64-setup.exe`)
- 포터블 zip
- 심볼 zip(충돌 덤프용 `.pdb` 파일)
- 업데이터 매니페스트

**필요 조건**: Inno Setup 7.1.0(`winget install JRSoftware.InnoSetup.7 --version 7.1.0`).

앱 내 업데이트 서명 등 자세한 내용은 `installer/README.md`를 참고하세요.

## 하드웨어 없이 테스트 {#emu}

`bluecaster-emu-test`는 같은 PC에서 에뮬레이션한 헤드폰으로 BlueCaster의 소리를 스트리밍합니다. Bluetooth 어댑터도 헤드폰도 필요하지 않습니다.

- Windows, Linux, macOS에서 실행됩니다. 아래 명령은 Windows용입니다.
- 디코더 도구를 빌드하려면 **CMake**(Visual Studio에 포함)가 필요합니다.

```bash
cmake -S tools/a2dp_decode -B build/a2dp_decode     # once: the decoder tool
cmake --build build/a2dp_decode --config Release
cargo build --release -p bluecaster-core-exe -p bluecaster-emu -p bluecaster-emu-headset -p bluecaster-emu-test
target/release/bluecaster-emu-test "codecs/*"             # every codec
target/release/bluecaster-emu-test "codecs/*" --jobs 8    # the same, 8 cases at a time
target/release/bluecaster-emu-test sbc ldac               # only these cases
```

### 작동 방식 {#how-it-works}

```mermaid
flowchart LR
    subgraph emu["bluecaster-emu"]
        c1["가상 어댑터 1"] <-->|"가상 링크"| c2["가상 어댑터 2"]
    end
    core["bluecaster-core.exe<br>--cli"] <-->|"H4 over TCP<br>(127.0.0.1)"| c1
    c2 <--> sink["에뮬레이션한 헤드폰<br>(bluecaster-emu-headset)"]
    core -->|"bluecaster.pklg"| dec["bluecaster_decode"]
    sink -->|"sink.pklg"| dec
```

1. `bluecaster-emu`가 가상 어댑터 두 개를 제공합니다. 하나는 BlueCaster용, 다른 하나는 에뮬레이션한 헤드폰용입니다.
2. `bluecaster-emu-test`가 케이스마다 `bluecaster-core.exe --cli`를 시작합니다. BlueCaster는 시스템 소리 대신 테스트 톤(왼쪽 1 kHz, 오른쪽 1.5 kHz)을 재생합니다.
3. `bluecaster_decode`가 BlueCaster가 보낸 데이터와 헤드폰이 받은 데이터를 검사합니다.

케이스마다 별도의 설정 폴더를 사용하므로 실제 페어링 키에는 영향을 주지 않습니다.

### 코덱 통과 조건 {#when-a-codec-passes}

다음 조건을 모두 충족하면 코덱이 통과합니다.

- BlueCaster와 헤드폰 사이에서 지정한 코덱이 선택됨
- `bluecaster_decode`가 양쪽 모두에서 문제를 찾지 못함
- 헤드폰이 모든 패킷을 받았고, 요청한 길이의 90% 이상이 전송됨
- 양쪽에서 디코딩한 오디오가 똑같고 테스트 톤과 일치함. LDAC, LHDC V5, aptX Adaptive는 `bluecaster_decode`가 디코딩할 수 없어 오디오를 비교하지 않음

### 옵션 {#options}

| 옵션 | 설명 |
|:-----|:-----|
| `<case> ...` | 지정한 케이스만 실행. `*`는 모든 문자열과 일치하며 `"link/*"`는 그룹 전체를 선택 |
| `--list` | 모든 케이스를 그룹별로 표시 |
| `--jobs <n>` | 동시에 실행할 케이스 수 (기본값 1) |
| `--duration <s>` | 케이스당 스트리밍 시간(초) (기본값 5) |
| `--bluecaster <file>` | 테스트할 `bluecaster-core` |
| `--decoder <file>` | 디코더 도구 (기본값 `build/a2dp_decode/Release/bluecaster_decode.exe`) |
| `--out <folder>` | 출력 폴더 (기본값 `tools/emu/out`) |

`--help`로 모든 옵션을 볼 수 있습니다. LE Audio, Auracast, 헤드셋 마이크, 보청기, 키보드 등을 테스트하는 그룹도 있습니다. 각 그룹의 내용과 필요한 프로그램은 [테스트 프로그램 설명](../emu-test-dev)을 참고하세요.

### 결과 {#results}

- `tools/emu/out/<case>/`에는 Bluetooth 캡처, 로그, `bluecaster_decode` 보고서, 디코딩된 WAV 파일이 저장됩니다.
- 실패한 케이스가 없으면 종료 코드는 0입니다.

{: .note }
가상 링크는 무선을 사용하지 않습니다. 이 테스트로는 수신 상태가 나쁠 때 BlueCaster가 어떻게 동작하는지, 실제 헤드폰에서 소리가 어떻게 재생되는지 확인할 수 없습니다.

### Linux 수신기 {#linux-receiver}

`bluecaster-emu`는 Linux 자체에 가상 어댑터를 추가할 수도 있습니다. 측정용 수신기 `tools/bluecaster-sink`가 이 어댑터를 실제 어댑터처럼 사용하므로 하드웨어 없이 수신기를 테스트할 수 있습니다. `tools/bluecaster-sink/README.md`를 참고하세요.

## 종속성 {#dependencies}

Rust 크레이트는 Cargo가 내려받습니다. 버전은 `Cargo.lock`에 고정되어 있고, 라이선스는 `cargo deny check`로 검사합니다.

| 라이브러리 | 방식 | 고정 버전 | 라이선스 |
|:-----------|:-----|:----------|:---------|
| BTstack | git submodule | v1.8.3-39-g9edb5d82e | BTstack License (비상업적 조항이 있는 BSD-3-Clause 형식) |
| Bluedroid SBC codec | 인코더는 Rust로 포팅, 디코더와 마이크용 mSBC 코덱은 BTstack에 포함된 사본 사용 | BTstack과 동일 | Apache-2.0 |
| rijndael | BTstack에 포함 (`3rd-party/rijndael`) | BTstack과 동일 | Public domain |
| liblc3 (lc3-google) | BTstack에 포함 (`3rd-party/lc3-google`) | BTstack과 동일 | Apache-2.0 |
| micro-ecc | BTstack에 포함 (`3rd-party/micro-ecc`) | BTstack과 동일 | BSD-2-Clause |
| libldac (AOSP) | git submodule | android-15.0.0_r36-4-geeee1a3 | Apache-2.0 |
| libopenaptx | git submodule | 0.2.0 (업데이트 금지) | LGPL-2.1+ |
| fdk-aac | git submodule | v3.0.0 | FDK AAC License |
| LHDC V5 encoder | git submodule | 고정된 버전 | Apache-2.0 |
| LHDC V5 decoder | `crates/codecs/lhdcv5-dec-sys`에 있는 사본 | 복사된 버전 | Apache-2.0 |
| LDAC decoder (libldacdec) | git submodule | 고정된 버전 | MIT |
| libopus | git submodule | v1.6.1 | BSD-3-Clause |
| SSC encoder | git submodule | 고정된 버전 | BSD-3-Clause |
| GPUI, Rust 크레이트 | Cargo | `Cargo.lock` | MIT / Apache-2.0 등 (릴리스의 `licenses/third-party/rust-crates.txt`) |

{: .warning }
BlueCaster 소스 코드 자체는 Apache-2.0 또는 MIT 이중 라이선스입니다. 하지만 BTstack이 링크되므로 직접 빌드한 BlueCaster도 개인적·비상업적 목적으로만 사용하고 재배포할 수 있습니다.

전체 라이선스 정보는 [THIRD_PARTY_LICENSES.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/THIRD_PARTY_LICENSES.md)를 참고하세요.
