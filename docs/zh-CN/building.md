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
- 用于检查（`tools/check_lang.py`）和[模拟器测试](#emu)的 **Python 3.11 或更高版本**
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
| `bluecaster-driver.exe` | 以提升权限运行、负责分配 / 恢复 WinUSB 驱动程序的辅助程序 |

{: .note }
请将这三个程序放在同一个文件夹中。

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

在 Linux 上可以构建命令行程序 `bluecaster-core` 及其辅助程序 `bluecaster-hci-open`。Linux 上没有窗口。在 Ubuntu 24.04 或 Debian 上，先安装所需的软件包，再构建：

```bash
sudo apt install build-essential cmake pkg-config libpipewire-0.3-dev libclang-dev
cargo build --release -p bluecaster-core-exe -p bluecaster-hci-open
```

捕获声音的测试还需要 `pipewire`、`pipewire-bin` 和 `wireplumber` 软件包。这些测试在自己的 PipeWire 会话中运行，与桌面的会话相互独立：

```bash
python3 tools/emu/pipewire_session.py cargo test -p audio-capture --test pipewire -- --test-threads 1
```

使用 `target/release/bluecaster-core --cli` 启动程序。如何设置适配器的访问权限、如何选择要发送的声音，请参阅[安装与设置](setup#linux)。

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

## 测试 {#tests}

```bash
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
python tools/check_lang.py
python tools/check_layers.py
```

`cargo test --workspace` 也会测试窗口。各页面的规则、翻译和格式化都在 `ui-model` 中，无需打开窗口即可运行。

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

## 无硬件测试（tools/emu） {#emu}

`tools/emu` 在同一台 PC 上把 BlueCaster 的每种编解码器串流到虚拟蓝牙接收端，无需适配器或耳机。

- 可在 Windows、Linux 和 macOS 上运行。以下命令适用于 Windows。在 Linux 上，CI 只运行部分 SBC 用例和[调试对端](../debug-peer)用例；在 macOS 上，只运行一个 SBC 用例。
- 构建解码工具需要 **CMake**（随 Visual Studio 附带）。

```bash
python tools/emu/setup_env.py                       # once: creates tools/emu/.venv with pinned packages
cmake -S tools/a2dp_decode -B build/a2dp_decode     # once: the decoder tool
cmake --build build/a2dp_decode --config Release
cargo build --release -p bluecaster-core-exe
python tools/emu/run_test.py                        # every codec and negotiation case
python tools/emu/run_test.py --jobs 8               # same, but 8 cases at a time
```

### 工作原理 {#how-it-works}

```mermaid
flowchart LR
    subgraph emu["emu_sink.py (Bumble)"]
        c1["虚拟控制器 1"] <-->|"进程内链路"| c2["虚拟控制器 2"]
        c2 <--> sink["A2DP 接收端"]
    end
    core["bluecaster-core.exe<br>--cli"] <-->|"H4 over TCP<br>(127.0.0.1)"| c1
    core -->|"bluecaster.pklg"| dec["bluecaster_decode"]
    sink -->|"sink.pklg"| dec
```

1. `emu_sink.py` 在进程内链路上运行两个 [Bumble](https://github.com/google/bumble) 虚拟控制器。
   - 该接收端提供 SBC（支持 SBC XQ）、AAC、aptX、aptX HD、aptX LL、LDAC、LHDC V5、FastStream、Opus、Opus 05、aptX Adaptive 和 SSC。
2. `run_test.py` 针对每种编解码器，使用开发选项运行 `bluecaster-core.exe --cli`：
   - `--hci-tcp`：使用虚拟控制器代替 WinUSB
   - `--test-tone`：以左 1 kHz / 右 1.5 kHz 的测试音代替系统音频
   - `--duration`
   - `--hci-capture`
   - 环境变量 `BLUECASTER_CONFIG_DIR` 让 BlueCaster 使用单独的设置文件夹，因此与虚拟接收端配对不会影响你真实的链接密钥。
3. 随后用 `bluecaster_decode` 检查两份 HCI 捕获（接收端一侧使用 `--received`）。

### 通过条件 {#when-a-codec-passes}

满足以下所有条件，该编解码器才算通过测试：

- 协商结果是所请求的编解码器
- `bluecaster_decode` 在发送端和接收端都没有发现问题
- 接收端收到了 BlueCaster 发送的每个媒体数据包和帧，并且至少发送了所请求音频时长的 90%
- 两端解码后的音频完全相同，并且与测试音一致（LDAC、LHDC V5 和 aptX Adaptive 除外，因为它们没有开源解码器）

### 选项 {#options}

| 选项 | 说明 |
|:-------|:------------|
| `--codecs sbc aac ...` | 只测试这些编解码器（`sbc sbcxq aac aptx aptxhd aptxll ldac lhdcv5 faststream opus opus05`）或协商用例（采样率、低 bitpool、SBC 帧配置、aptX Adaptive、SSC 等；`-h` 会列出它们）；默认：全部 |
| `--le-audio [case ...]` | 改为运行 LE Audio 用例（默认：全部） |
| `--auracast [case ...]` | 改为运行 Auracast 用例（默认：全部） |
| `--scan [case ...]` | 改为运行设备扫描用例（`eir`、`name-request`、`le-audio`） |
| `--sink [case ...]` | 改为运行 A2DP 接收工具用例：模拟手机向 BlueCaster 重放每种编解码器的流；此外还测试音量、同时向耳机串流，以及从 BlueCaster 到 BlueCaster 的串流 |
| `--link [case ...]` | 改为运行链路用例（断开连接、重新连接、由设备发起的连接；`-h` 会列出它们） |
| `--voice [case ...]` | 改为运行耳机麦克风用例（HFP） |
| `--le-pairing [case ...]` | 改为运行同一设备同时通过 LE 和经典蓝牙配对的用例 |
| `--multi [case ...]` | 改为运行使用多副耳机的用例 |
| `--asha [case ...]` | 改为运行助听器用例 |
| `--hid [case ...]` | 改为运行键盘和鼠标用例 |
| `--peer [case ...]` | 改为运行[调试对端](../debug-peer)用例 |
| `--jobs <n>` | 同时运行的用例数（默认 1） |
| `--duration <s>` | 每种编解码器的串流秒数（默认 5） |
| `--max-packet <bytes>` | 传递给 BlueCaster（最大媒体数据包大小，请参阅[使用方法](usage)） |
| `--bluecaster <exe>` | 要测试的核心（默认 `target/release/bluecaster-core.exe`） |
| `--decoder <exe>` | 解码工具（默认 `<build-dir>/a2dp_decode/<config>/bluecaster_decode.exe`） |
| `--rust-controller <program>` | 使用指定的 `bluecaster-emu` 的虚拟适配器代替 Bumble 的虚拟适配器运行用例（仅部分用例；`-h` 可列出） |
| `--build-dir <dir>`、`--config <cfg>` | 解码工具的构建位置（默认 `build`、`Release`） |
| `--base-port <port>` | 第一个 TCP 端口（默认 9101；LE Audio 用例使用 +100）；同时运行多个测试时请更改此端口 |
| `--out <dir>` | 输出文件夹（默认 `tools/emu/out`） |

### 结果 {#results}

- 每种编解码器的捕获文件（`bluecaster.pklg`、`sink.pklg`）、日志、`bluecaster_decode` 报告和解码后的 WAV 文件都保存在 `tools/emu/out/<codec>/` 中。
- 所有编解码器都通过时，退出代码为 0。

{: .note }
虚拟链路不经过无线电。该测试检查编码、分包、AVDTP / L2CAP 信令以及与独立蓝牙堆栈（Bumble）的互操作性，但不检查无线环境、真实硬件上的时序，以及真实耳机如何播放音频。

Bumble 软件包仅为测试工具，不属于 BlueCaster（请参阅 THIRD_PARTY_LICENSES.md）。

### Linux 接收器（emu_vhci.py） {#linux-receiver-emu_vhcipy}

`emu_vhci.py` 为 Linux 蓝牙堆栈做同样的事。

- 在 Linux 上，`emu_vhci.py` 通过 `/dev/vhci` 向 BlueZ 挂接一个虚拟适配器。
- 测量用接收器 `tools/linux_sink` 会像使用真实适配器一样使用该适配器。
- 这样无需硬件即可测试接收器，还可以选择模拟丢失或滞留的媒体数据包（`--drop`、`--stall`）。
- 请参阅 `tools/linux_sink/README.md`。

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
| libopus | git 子模块 | v1.6.1 | BSD-3-Clause |
| SSC 编码器 | git 子模块 | 以子模块固定的版本为准 | BSD-3-Clause |
| GPUI、Rust crate | Cargo | `Cargo.lock` | MIT / Apache-2.0 等（见发布包中的 `licenses/third-party/rust-crates.txt`） |

{: .warning }
由于链接了 BTstack，你自行构建的任何 BlueCaster 都只能出于个人、非商业目的使用和再分发，即使 BlueCaster 源代码本身采用 Apache-2.0 或 MIT 双重许可。

完整的许可证详情请参阅 [THIRD_PARTY_LICENSES.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/THIRD_PARTY_LICENSES.md)。
