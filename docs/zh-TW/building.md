---
title: 建置
layout: default
parent: 首頁
nav_order: 3
---

# 從原始碼建置
{: .no_toc }

## 目錄
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## 需求 {#requirements}

- 透過 [rustup](https://rustup.rs/) 安裝的 **Rust**。首次建置時會自動安裝本專案使用的版本（於 `rust-toolchain.toml` 中指定）
- **Visual Studio 2022 以上**（或其 Build Tools），並安裝「使用 C++ 的桌面開發」工作負載，因為 C 程式庫（BTstack、各編解碼器）需以 MSVC 編譯
- **Git**（用於子模組）
- 供 `build.ps1` / `build.bat` 使用的 **PowerShell 7**（`pwsh`，`winget install Microsoft.PowerShell`）
- 供檢查（`tools/check_lang.py`）使用的 **Python 3.11 以上**
- **建置 ARM64 版本時**：
  - Visual Studio 元件「MSVC v143 - VS 2022 C++ ARM64 build tools」
  - 在 x64 電腦上，還需要「適用於 Windows 的 C++ Clang 編譯器」。rustls 的 `ring` 以 clang 組譯 ARM64 程式碼；`installer/build-release.ps1` 會自動找到 Visual Studio 的 clang。

## 快速建置 {#quick-build}

```bash
git clone --recursive https://github.com/SeiyaFunaokaJP/BlueCaster.git
cd BlueCaster
pwsh ./build.ps1
```

也可以在檔案總管中按兩下 `build.bat`。`build.bat` 會執行 `build.ps1`，並把參數一併傳入（`build.bat -Test`）。沒有加上參數時，主控台視窗會保持開啟，直到您按下任意鍵。

`build.ps1` 會把三個程式建置到 `target/release/`：

| 程式 | 用途 |
|:--------|:-----|
| `bluecaster-core.exe` | 常駐核心：藍牙、音訊、系統匣。`bluecaster-core.exe --cli` 可以不開視窗直接串流 |
| `bluecaster.exe` | 視窗 |
| `bluecaster-driver.exe` | 以提高的權限執行的輔助程式，負責指派介面卡的驅動程式並還原先前的驅動程式：預設使用 WinUSB，加上 `--method driver` 則使用 BlueCaster 自有的驅動程式。它的 [`audio-cable` 命令](../virtual-audio-driver-dev#commands-of-bluecasters-helper)可管理 BlueCaster 自有的虛擬音訊線材，這些線材目前仍為實驗性 |

{: .note }
請將這三個程式放在同一個資料夾。

`bluecaster-driver.exe assign <instance-id> --method driver` 需要 BlueCaster 自有的驅動程式套件，而且套件必須放在程式旁邊的 `driver` 資料夾中。`build.ps1` 不會建置這個套件。這個驅動程式目前仍為實驗性，詳情請參閱[開發人員筆記](../driver-method-dev)。

### 參數 {#switches}

| 參數 | 效果 |
|:-------|:-------|
| `-Debug` | dev 設定檔，輸出到 `target/debug/` |
| `-Test` | 同時執行 [測試](#tests) 中的檢查，但不包括 `check_layers.py` |
| `-Decoder` | 同時建置解碼工具 |
| `-Emu` | 同時執行 [模擬器測試](#emu)；`-Emu -Codecs sbc,ldac` 只測試這些編解碼器 |
| `-Release -Arch x64` 或 `-Release -Arch arm64` | 只執行發行指令碼，請參閱 [發行套件](#release-packages) |

**不使用指令碼**（也就是 `build.ps1` 執行的命令）：

```bash
cargo build --release -p bluecaster-core-exe -p bluecaster-driver -p bluecaster-ui
```

## 在 Linux 上建置 {#linux}

在 Linux 上可以建置視窗（`bluecaster`）、命令列程式（`bluecaster-core`）及其輔助程式（`bluecaster-hci-open`）。視窗尚未在實際的 Linux 桌面上測試過。在 Ubuntu 24.04 或 Debian 上，請先安裝所需的套件，再進行建置：

```bash
sudo apt install build-essential cmake pkg-config libpipewire-0.3-dev libclang-dev \
    libwayland-dev libxkbcommon-x11-dev libfontconfig-dev fonts-dejavu-core
cargo build --release -p bluecaster-ui -p bluecaster-core-exe -p bluecaster-hci-open
```

擷取與播放聲音的測試還需要 `pipewire`、`pipewire-bin` 與 `wireplumber` 套件。這些測試會在自己的 PipeWire 工作階段中執行，與桌面的工作階段分開：

```bash
cargo build --release -p bluecaster-emu-test
target/release/bluecaster-emu-pipewire cargo test -p audio-capture -p audio-render --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p audio-devices --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p bluecaster-core --test pipewire_volume -- --test-threads 1
```

請用 `target/release/bluecaster` 開啟視窗。關閉視窗後，聲音不會停止。若要結束 BlueCaster，請執行 `target/release/bluecaster-core --quit`。

若要在命令列中使用，請執行 `target/release/bluecaster-core --cli`。如何設定介面卡的存取權限、如何選擇要傳送的聲音，請參閱 [安裝設定](setup#linux)。

若要讓 BlueCaster 出現在應用程式選單中，請建置並安裝 [Debian 套件](setup#linux-package)。

## 在 macOS 上建置 {#macos}

應用程式需要 macOS 14.6 以上版本。請先安裝 Xcode 命令列工具（`xcode-select --install`）與 Rust，再進行建置：

```bash
export MACOSX_DEPLOYMENT_TARGET=14.6
cargo build --release -p bluecaster-core-exe -p bluecaster-ui
```

若要將 `BlueCaster.app` 封裝成 `.dmg`，請安裝 cargo-about 並執行封裝指令碼：

```bash
cargo install cargo-about --locked
sh packaging/macos/build-bundle.sh
```

`.dmg` 會儲存在 `target/dist`。關於簽署以及使用者第一次開啟應用程式時看到的內容，請參閱 `installer/README.md`。

## 若複製時未使用 `--recursive` {#if-you-already-cloned-without---recursive}

```bash
git submodule update --init --recursive
```

- 拉取更新了程式庫的提交後，請再執行一次這個命令。
- 如果 `extern/` 下的程式庫不在 `extern/versions.txt` 所列的提交上，建置會停止。錯誤訊息會說明如何仍以其他版本建置。

## 專案結構 {#project-structure}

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
    ├── bluecaster-lea-probe/ 模擬 LE Audio 耳機，記錄音訊來源所做的設定與傳送的資料
    ├── bluecaster-sink/   測量用 A2DP 接收器，在另一台 Linux 電腦上執行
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

## 測試 {#tests}

```bash
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
python tools/check_docs.py
python tools/check_lang.py
python tools/check_layers.py
python tools/check_lproj.py
```

`cargo test --workspace` 也會測試視窗。`ui-model` 包含各畫面的規則、翻譯與格式化，執行時不需要視窗。

在 Linux 或 WSL 中，可以執行 `sh tools/check_macos.sh`，用 Clippy 檢查 macOS 程式碼，不需要 Mac。CI 會對每個 pull request 執行此指令碼。

### 不使用核心或介面卡檢視畫面 {#screens-without-a-core-or-an-adapter}

設定以下環境變數，再啟動 `bluecaster.exe`：

| 變數 | 效果 |
|:---------|:-------|
| `BLUECASTER_UI_DEMO` | 包含核心狀態快照的 JSON 檔案路徑。檔案格式請參閱 `app/src/ui/src/demo.rs` |
| `BLUECASTER_UI_ROUTE` | 開啟單一畫面 |
| `BLUECASTER_UI_SIZE` | 設定視窗大小 |

## 發行套件 {#release-packages}

```powershell
pwsh installer/build-release.ps1 -Arch x64
```

這個指令碼會把以下檔案輸出到 `target/dist`：

- 安裝程式（`BlueCaster-<version>-win64-setup.exe`）
- 免安裝版 zip
- 符號 zip（`.pdb` 檔案，供分析當機傾印使用）
- 更新程式資訊清單

**需要** Inno Setup 7.1.0（`winget install JRSoftware.InnoSetup.7 --version 7.1.0`）。

應用程式內更新的簽署與其他細節，請參閱 `installer/README.md`。

## 不使用硬體進行測試 {#emu}

`bluecaster-emu-test` 會在同一台電腦上，把 BlueCaster 的音訊串流到模擬耳機。不需要藍牙介面卡，也不需要耳機。

- 可在 Windows、Linux 與 macOS 上執行。以下命令適用於 Windows。
- 建置解碼工具需要 **CMake**（隨附於 Visual Studio）。

```bash
cmake -S tools/a2dp_decode -B build/a2dp_decode     # once: the decoder tool
cmake --build build/a2dp_decode --config Release
cargo build --release -p bluecaster-core-exe -p bluecaster-emu -p bluecaster-emu-headset -p bluecaster-emu-test
target/release/bluecaster-emu-test "codecs/*"             # every codec
target/release/bluecaster-emu-test "codecs/*" --jobs 8    # the same, 8 cases at a time
target/release/bluecaster-emu-test sbc ldac               # only these cases
```

### 運作方式 {#how-it-works}

```mermaid
flowchart LR
    subgraph emu["bluecaster-emu"]
        c1["虛擬介面卡 1"] <-->|"虛擬連結"| c2["虛擬介面卡 2"]
    end
    core["bluecaster-core.exe<br>--cli"] <-->|"H4 over TCP<br>(127.0.0.1)"| c1
    c2 <--> sink["模擬耳機<br>(bluecaster-emu-headset)"]
    core -->|"bluecaster.pklg"| dec["bluecaster_decode"]
    sink -->|"sink.pklg"| dec
```

1. `bluecaster-emu` 提供兩張虛擬介面卡：一張給 BlueCaster，另一張給模擬耳機。
2. `bluecaster-emu-test` 會為每個案例啟動 `bluecaster-core.exe --cli`。BlueCaster 會播放測試音（左聲道 1 kHz、右聲道 1.5 kHz），而不是系統音訊。
3. `bluecaster_decode` 會檢查 BlueCaster 傳送的資料與耳機收到的資料。

每個案例都有自己的設定資料夾，因此測試不會動到您實際的配對金鑰。

### 編解碼器通過測試的條件 {#when-a-codec-passes}

符合下列所有條件時，該編解碼器即通過測試：

- BlueCaster 與耳機協商出所要求的編解碼器。
- `bluecaster_decode` 在兩端都沒有發現問題。
- 耳機收到了每個封包，且實際傳送的長度至少達到要求的 90%。
- 兩端解碼後的音訊完全相同，且與測試音一致。`bluecaster_decode` 無法解碼 LDAC、LHDC V5 與 aptX Adaptive，因此不比較其音訊。

### 選項 {#options}

| 選項 | 說明 |
|:-------|:------------|
| `<case> ...` | 只執行這些案例。`*` 可代表任何文字，`"link/*"` 會選取整個測試群組 |
| `--list` | 依測試群組列出所有案例 |
| `--jobs <n>` | 同時執行的案例數（預設 1） |
| `--duration <s>` | 每個案例的串流秒數（預設 5） |
| `--bluecaster <file>` | 要測試的 `bluecaster-core` |
| `--decoder <file>` | 解碼工具（預設 `build/a2dp_decode/Release/bluecaster_decode.exe`） |
| `--out <folder>` | 輸出資料夾（預設 `tools/emu/out`） |

`--help` 會列出所有選項。其他測試群組涵蓋 LE Audio、Auracast、耳機麥克風、助聽器、鍵盤等。各群組的說明與所需程式請參閱[測試程式說明](../emu-test-dev)。

### 結果 {#results}

- `tools/emu/out/<case>/` 中存放藍牙擷取檔、記錄、`bluecaster_decode` 的報告，以及解碼後的 WAV 檔案。
- 沒有案例失敗時，結束代碼為 0。

{: .note }
虛擬連結不經過無線傳輸。這些測試無法呈現 BlueCaster 在訊號不佳時的表現，也無法呈現實際耳機的播放效果。

### Linux 接收器 {#linux-receiver}

`bluecaster-emu` 也能為 Linux 系統本身提供虛擬介面卡。測量用接收器 `tools/bluecaster-sink` 會像使用實際介面卡一樣使用它，因此不需要硬體即可測試接收器。請參閱 `tools/bluecaster-sink/README.md`。

## 相依項目 {#dependencies}

Rust crate 由 Cargo 取得。版本固定在 `Cargo.lock`，`cargo deny check` 會檢查這些 crate 的授權。

| 程式庫 | 方式 | 固定版本 | 授權 |
|:--------|:-------|:---------------|:--------|
| BTstack | git 子模組 | v1.8.3-39-g9edb5d82e | BTstack License（類似 BSD-3-Clause，附非商業條款） |
| Bluedroid SBC codec | 編碼器移植為 Rust；解碼器與麥克風使用的 mSBC 編解碼器取自 BTstack 隨附的副本 | 同 BTstack | Apache-2.0 |
| rijndael | 隨附於 BTstack（`3rd-party/rijndael`） | 同 BTstack | 公眾領域 |
| liblc3 (lc3-google) | 隨附於 BTstack（`3rd-party/lc3-google`） | 同 BTstack | Apache-2.0 |
| micro-ecc | 隨附於 BTstack（`3rd-party/micro-ecc`） | 同 BTstack | BSD-2-Clause |
| libldac (AOSP) | git 子模組 | android-15.0.0_r36-4-geeee1a3 | Apache-2.0 |
| libopenaptx | git 子模組 | 0.2.0（請勿更新） | LGPL-2.1+ |
| fdk-aac | git 子模組 | v3.0.0 | FDK AAC License |
| LHDC V5 編碼器 | git 子模組 | 依固定的版本 | Apache-2.0 |
| LHDC V5 解碼器 | `crates/codecs/lhdcv5-dec-sys` 中的複本 | 依複製的版本 | Apache-2.0 |
| LDAC 解碼器 (libldacdec) | git 子模組 | 依固定的版本 | MIT |
| libopus | git 子模組 | v1.6.1 | BSD-3-Clause |
| SSC 編碼器 | git 子模組 | 依固定的版本 | BSD-3-Clause |
| GPUI、Rust crate | Cargo | `Cargo.lock` | MIT / Apache-2.0 等（發行版本中的 `licenses/third-party/rust-crates.txt`） |

{: .warning }
由於連結了 BTstack，即使 BlueCaster 原始碼本身採用 Apache-2.0 或 MIT 雙重授權，您自行建置的 BlueCaster 也只能為個人、非商業目的使用與再散布。

完整的授權細節請參閱 [THIRD_PARTY_LICENSES.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/THIRD_PARTY_LICENSES.md)。
