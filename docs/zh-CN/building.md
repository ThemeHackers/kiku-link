---
title: 构建
layout: default
parent: 首页
nav_order: 3
---

# 从源代码构建
{: .no_toc }

## 目录
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## 环境要求 {#requirements}

- **Rust**，通过 [rustup](https://rustup.rs/) 安装。首次构建时会自动安装本项目使用的版本（在 `rust-toolchain.toml` 中指定）
- **Visual Studio 2022 或更高版本**（或其生成工具），并安装“使用 C++ 的桌面开发”工作负载，因为 C 库（BTstack、各编解码器）由 MSVC 编译
- **Git**（用于子模块）
- 用于 `build.ps1` / `build.bat` 的 **PowerShell 7**（`pwsh`，`winget install Microsoft.PowerShell`）
- 用于检查（`tools/check_lang.py`）的 **Python 3.11 或更高版本**
- **ARM64 构建还需要**：
  - Visual Studio 组件“MSVC v143 - VS 2022 C++ ARM64 生成工具”
  - 在 x64 电脑上还需要“适用于 Windows 的 C++ Clang 编译器”。rustls 的 `ring` 用 clang 汇编其 ARM64 代码；`installer/build-release.ps1` 会自动找到 Visual Studio 的 clang。

## 快速构建 {#quick-build}

```bash
git clone --recursive https://github.com/SeiyaFunaokaJP/BlueCaster.git
cd BlueCaster
pwsh ./build.ps1
```

也可以在资源管理器中双击 `build.bat`。`build.bat` 会运行 `build.ps1`，并把开关传给它（`build.bat -Test`）。不带开关运行时，控制台窗口会保持打开，直到你按下任意键。

`build.ps1` 把三个程序构建到 `target/release/`：

| 程序 | 作用 |
|:--------|:-----|
| `bluecaster-core.exe` | 常驻核心：蓝牙、音频、托盘。`bluecaster-core.exe --cli` 可在不打开窗口的情况下串流 |
| `bluecaster.exe` | 窗口 |
| `bluecaster-driver.exe` | 以提升权限运行的辅助程序，负责分配适配器的驱动程序并恢复之前的驱动程序：默认使用 WinUSB，加上 `--method driver` 则使用 BlueCaster 自己的驱动程序。它的 [`audio-cable` 命令](../virtual-audio-driver-dev#commands-of-bluecasters-helper)用于管理 BlueCaster 自己的虚拟音频线缆，这些线缆目前仍是实验性的 |

{: .note }
请将这三个程序放在同一个文件夹中。

`bluecaster-driver.exe assign <instance-id> --method driver` 需要 BlueCaster 自己的驱动程序包，并且该程序包必须放在程序旁边的 `driver` 文件夹中。`build.ps1` 不会构建这个程序包。该驱动程序目前仍是实验性的，详情请参阅[开发者笔记](../driver-method-dev)。

### 开关 {#switches}

| 开关 | 作用 |
|:-------|:-------|
| `-Debug` | 开发配置，`target/debug/` |
| `-Test` | 同时运行[测试](#tests)中的检查，`check_layers.py` 除外 |
| `-Decoder` | 同时构建解码工具 |
| `-Emu` | 同时运行[模拟器测试](#emu)；`-Emu -Codecs sbc,ldac` 只测试这些编解码器 |
| `-Release -Arch x64` 或 `-Release -Arch arm64` | 仅运行发布脚本，请参阅[发布包](#release-packages) |

**不使用脚本构建**（即 `build.ps1` 运行的命令）：

```bash
cargo build --release -p bluecaster-core-exe -p bluecaster-driver -p bluecaster-ui
```

## 在 Linux 上构建 {#linux}

在 Linux 上可以构建窗口（`bluecaster`）、命令行程序（`bluecaster-core`）及其辅助程序（`bluecaster-hci-open`）。窗口尚未在真实的 Linux 桌面上测试过。在 Ubuntu 24.04 或 Debian 上，先安装所需的软件包，再构建：

```bash
sudo apt install build-essential cmake pkg-config libpipewire-0.3-dev libclang-dev \
    libwayland-dev libxkbcommon-x11-dev libfontconfig-dev fonts-dejavu-core
cargo build --release -p bluecaster-ui -p bluecaster-core-exe -p bluecaster-hci-open
```

捕获和播放声音的测试还需要 `pipewire`、`pipewire-bin` 和 `wireplumber` 软件包。这些测试在自己的 PipeWire 会话中运行，与桌面的会话相互独立：

```bash
cargo build --release -p bluecaster-emu-test
target/release/bluecaster-emu-pipewire cargo test -p audio-capture -p audio-render --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p audio-devices --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p bluecaster-core --test pipewire_volume -- --test-threads 1
```

使用 `target/release/bluecaster` 打开窗口。关闭窗口后，声音不会停止。要退出 BlueCaster，请运行 `target/release/bluecaster-core --quit`。

如果想在命令行中使用，请运行 `target/release/bluecaster-core --cli`。如何设置适配器的访问权限、如何选择要发送的声音，请参阅[安装与设置](setup#linux)。

要让 BlueCaster 出现在应用菜单中，请构建并安装 [Debian 软件包](setup#linux-package)。

## 在 macOS 上构建 {#macos}

应用需要 macOS 14.6 或更高版本。先安装 Xcode 命令行工具（`xcode-select --install`）和 Rust，再构建：

```bash
export MACOSX_DEPLOYMENT_TARGET=14.6
cargo build --release -p bluecaster-core-exe -p bluecaster-ui
```

要把 `BlueCaster.app` 打包成 `.dmg`，请安装 cargo-about 并运行打包脚本：

```bash
cargo install cargo-about --locked
sh packaging/macos/build-bundle.sh
```

`.dmg` 保存在 `target/dist` 中。关于签名以及用户首次打开应用时看到的内容，请参阅 `installer/README.md`。

## 如果克隆时没有使用 `--recursive` {#if-you-already-cloned-without---recursive}

```bash
git submodule update --init --recursive
```

- 如果拉取的提交更新了某个库，请再运行一次这条命令。
- 如果 `extern/` 下的某个库不在 `extern/versions.txt` 所列的提交上，构建会停止。错误消息会说明如何仍用其他版本构建。

## 项目结构 {#project-structure}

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
    ├── bluecaster-lea-probe/ 模拟 LE Audio 耳机，记录音频源所做的配置和发送的数据
    ├── bluecaster-sink/   测量用 A2DP 接收器，在另一台 Linux 电脑上运行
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

## 测试 {#tests}

```bash
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
python tools/check_docs.py
python tools/check_lang.py
python tools/check_layers.py
python tools/check_lproj.py
```

`cargo test --workspace` 也会测试窗口。各页面的规则、翻译和格式化都在 `ui-model` 中，无需打开窗口即可运行。

在 Linux 或 WSL 中，可以运行 `sh tools/check_macos.sh`，用 Clippy 检查 macOS 代码，无需 Mac。CI 会对每个 pull request 运行此脚本。

### 在没有核心和适配器的情况下查看页面 {#screens-without-a-core-or-an-adapter}

设置以下环境变量后启动 `bluecaster.exe`：

| 变量 | 作用 |
|:---------|:-------|
| `BLUECASTER_UI_DEMO` | 一个 JSON 文件的路径，该文件包含核心状态的快照。文件格式见 `app/src/ui/src/demo.rs` |
| `BLUECASTER_UI_ROUTE` | 打开某个页面 |
| `BLUECASTER_UI_SIZE` | 设置窗口大小 |

## 发布包 {#release-packages}

```powershell
pwsh installer/build-release.ps1 -Arch x64
```

该脚本会将以下文件写入 `target/dist`：

- 安装程序（`BlueCaster-<version>-win64-setup.exe`）
- 便携版 zip
- 符号 zip（`.pdb` 文件，用于崩溃转储）
- 更新程序清单

**需要** Inno Setup 7.1.0（`winget install JRSoftware.InnoSetup.7 --version 7.1.0`）。

应用内更新的签名及其他细节请参阅 `installer/README.md`。

## 无硬件测试 {#emu}

`bluecaster-emu-test` 在同一台 PC 上把 BlueCaster 的音频串流到模拟耳机。无需蓝牙适配器，也无需耳机。

- 可在 Windows、Linux 和 macOS 上运行。以下命令适用于 Windows。
- 构建解码工具需要 **CMake**（随 Visual Studio 附带）。

```bash
cmake -S tools/a2dp_decode -B build/a2dp_decode     # once: the decoder tool
cmake --build build/a2dp_decode --config Release
cargo build --release -p bluecaster-core-exe -p bluecaster-emu -p bluecaster-emu-headset -p bluecaster-emu-test
target/release/bluecaster-emu-test "codecs/*"             # every codec
target/release/bluecaster-emu-test "codecs/*" --jobs 8    # the same, 8 cases at a time
target/release/bluecaster-emu-test sbc ldac               # only these cases
```

### 工作原理 {#how-it-works}

```mermaid
flowchart LR
    subgraph emu["bluecaster-emu"]
        c1["虚拟适配器 1"] <-->|"虚拟链路"| c2["虚拟适配器 2"]
    end
    core["bluecaster-core.exe<br>--cli"] <-->|"H4 over TCP<br>(127.0.0.1)"| c1
    c2 <--> sink["模拟耳机<br>(bluecaster-emu-headset)"]
    core -->|"bluecaster.pklg"| dec["bluecaster_decode"]
    sink -->|"sink.pklg"| dec
```

1. `bluecaster-emu` 提供两个虚拟适配器：一个供 BlueCaster 使用，另一个供模拟耳机使用。
2. `bluecaster-emu-test` 为每个用例启动 `bluecaster-core.exe --cli`。BlueCaster 播放测试音（左声道 1 kHz，右声道 1.5 kHz），而不是系统声音。
3. `bluecaster_decode` 检查 BlueCaster 发送的数据和耳机收到的数据。

每个用例都有自己的设置文件夹，因此测试不会影响您真实的配对密钥。

### 通过条件 {#when-a-codec-passes}

满足以下所有条件，该编解码器才算通过测试：

- BlueCaster 与耳机协商使用了所请求的编解码器。
- `bluecaster_decode` 在两端都没有发现问题。
- 耳机收到了每个数据包，并且至少发送了所请求时长的 90%。
- 两端解码后的音频完全相同，并且与测试音一致。`bluecaster_decode` 无法解码 LDAC、LHDC V5 和 aptX Adaptive，因此不比较它们的音频。

### 选项 {#options}

| 选项 | 说明 |
|:-------|:------------|
| `<case> ...` | 只运行这些用例。`*` 匹配任意文本，`"link/*"` 选择整个测试组 |
| `--list` | 按测试组列出所有用例 |
| `--jobs <n>` | 同时运行的用例数（默认 1） |
| `--duration <s>` | 每个用例的串流秒数（默认 5） |
| `--bluecaster <file>` | 要测试的 `bluecaster-core` |
| `--decoder <file>` | 解码工具（默认 `build/a2dp_decode/Release/bluecaster_decode.exe`） |
| `--out <folder>` | 输出文件夹（默认 `tools/emu/out`） |

`--help` 列出所有选项。其他测试组涵盖 LE Audio、Auracast、耳机麦克风、助听器、键盘等。各测试组的说明和所需程序请参阅[测试程序说明](../emu-test-dev)。

### 结果 {#results}

- `tools/emu/out/<case>/` 中保存蓝牙捕获文件、日志、`bluecaster_decode` 报告和解码后的 WAV 文件。
- 没有用例失败时，退出代码为 0。

{: .note }
虚拟链路不经过无线传输。这些测试无法反映 BlueCaster 在信号不佳时的表现，也无法反映真实耳机的播放效果。

### Linux 接收器 {#linux-receiver}

`bluecaster-emu` 还可以为 Linux 系统本身提供虚拟适配器。测量用接收器 `tools/bluecaster-sink` 会像使用真实适配器一样使用它，因此无需硬件即可测试接收器。请参阅 `tools/bluecaster-sink/README.md`。

## 依赖项 {#dependencies}

Rust crate 由 Cargo 获取。版本固定在 `Cargo.lock` 中，`cargo deny check` 会检查它们的许可证。

| 库 | 方式 | 固定版本 | 许可证 |
|:--------|:-------|:---------------|:--------|
| BTstack | git 子模块 | v1.8.3-39-g9edb5d82e | BTstack License（BSD-3-Clause 风格，附带非商业条款） |
| Bluedroid SBC 编解码器 | 编码器已移植为 Rust；解码器和麦克风使用的 mSBC 编解码器取自 BTstack 附带的副本 | 与 BTstack 相同 | Apache-2.0 |
| rijndael | 随 BTstack 附带（`3rd-party/rijndael`） | 与 BTstack 相同 | 公有领域 |
| liblc3 (lc3-google) | 随 BTstack 附带（`3rd-party/lc3-google`） | 与 BTstack 相同 | Apache-2.0 |
| micro-ecc | 随 BTstack 附带（`3rd-party/micro-ecc`） | 与 BTstack 相同 | BSD-2-Clause |
| libldac (AOSP) | git 子模块 | android-15.0.0_r36-4-geeee1a3 | Apache-2.0 |
| libopenaptx | git 子模块 | 0.2.0（请勿更新） | LGPL-2.1+ |
| fdk-aac | git 子模块 | v3.0.0 | FDK AAC License |
| LHDC V5 编码器 | git 子模块 | 以子模块固定的版本为准 | Apache-2.0 |
| LHDC V5 解码器 | `crates/codecs/lhdcv5-dec-sys` 中的副本 | 以副本为准 | Apache-2.0 |
| LDAC 解码器 (libldacdec) | git 子模块 | 以子模块固定的版本为准 | MIT |
| libopus | git 子模块 | v1.6.1 | BSD-3-Clause |
| SSC 编码器 | git 子模块 | 以子模块固定的版本为准 | BSD-3-Clause |
| GPUI、Rust crate | Cargo | `Cargo.lock` | MIT / Apache-2.0 等（见发布包中的 `licenses/third-party/rust-crates.txt`） |

{: .warning }
由于链接了 BTstack，你自行构建的任何 BlueCaster 都只能出于个人、非商业目的使用和再分发，即使 BlueCaster 源代码本身采用 Apache-2.0 或 MIT 双重许可。

完整的许可证详情请参阅 [THIRD_PARTY_LICENSES.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/THIRD_PARTY_LICENSES.md)。
