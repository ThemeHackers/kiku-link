---
title: 架构
layout: default
parent: 首页
nav_order: 4
---

# 架构
{: .no_toc }

## 目录
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## 概述 {#overview}

BlueCaster 让 Windows 能够使用高音质的蓝牙编解码器。BlueCaster 默认使用 Windows 自带的 WinUSB 驱动程序，因此无需另外安装内核驱动程序。

- **编解码器**：LHDC V5、LDAC、aptX Adaptive、aptX HD、aptX Low Latency、aptX、Opus、AAC、SBC XQ 和 SBC，以及通过 LE Audio 使用的 LC3。
- **Windows 自带的蓝牙堆栈**：在 A2DP 上只支持 SBC、经典 aptX 和 AAC（仅限 Windows 11）。其他编解码器由 BlueCaster 提供。
- **传输层**：默认使用 **BTstack + WinUSB**。此时 BlueCaster 的所有代码都在用户模式下运行，因此无需驱动程序签名。
  - BlueCaster 自己的适配器内核驱动程序正在开发中，将作为开发者模式下的实验性选项提供。该驱动程序会取代 WinUSB。详情请参阅[开发者笔记](../driver-method-dev)。
- **语言**：BlueCaster 自 2.0 版起使用 Rust 编写。
  - 无法替换的 C 库（BTstack 和各编解码器的编码器）从源代码编译，并通过小型 FFI crate 调用。
  - 其余部分均为 Rust，包括 SBC 编码器。

## 进程 {#processes}

BlueCaster 最多以三个程序运行：

| 程序 | 运行时机 | 作用 |
|:--------|:-----|:-----|
| `bluecaster-core.exe` | BlueCaster 运行期间（由窗口、“开始”菜单或**随 Windows 启动**启动） | 蓝牙、音频捕获和编码、配置文件和设置、托盘图标及其菜单、IPC 服务器。`--cli` 则在控制台中运行同一个核心 |
| `bluecaster.exe` | 仅在有窗口打开时（最后一个窗口关闭 3 分钟后退出） | 主窗口和托盘浮出窗口（Rust，GPUI）。自身不保存任何状态 |
| `bluecaster-driver.exe` | 更改驱动程序或导入密钥时，以管理员权限（UAC）短暂运行 | 为适配器分配 WinUSB（或 BlueCaster 自己的实验性驱动程序）、恢复适配器之前的驱动程序，或读取 Windows 蓝牙为某个适配器保存的链接密钥（`windows-keys`），然后退出。还可以管理 BlueCaster 自己的虚拟音频驱动程序的线缆（[`audio-cable`](../virtual-audio-driver-dev#commands-of-bluecasters-helper)，实验性） |

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
    subGraphTitleMargin:
      top: 4
      bottom: 16
---
flowchart TB
    ui["bluecaster.exe：<br>窗口和托盘浮出窗口<br>（GPUI）"]
    src["Windows 音频：<br>系统环回 / 虚拟设备 /<br>单个应用"]
    subgraph core["bluecaster-core.exe"]
        ctl["托盘菜单 / IPC 服务器 /<br>CLI（--cli）"] --> svc["核心服务：<br>连接状态机、编解码器选择、<br>配置文件、重新连接"]
        svc --> cap["WASAPI 捕获"]
        cap -- PCM --> enc["编码器流水线"]
        enc --> bt["BTstack"]
    end
    ui <-->|"每个用户的命名管道"| ctl
    src --> cap
    bt -->|"WinUSB（nusb）"| usb["USB 蓝牙适配器<br>（WinUSB 驱动程序）"]
    usb -. 蓝牙 .-> hp["耳机 / 音箱"]
    svc -->|UAC| drv["bluecaster-driver.exe（提升权限）：<br>分配 / 恢复适配器的驱动程序，<br>读取 Windows 的链接密钥"]
    drv -->|SetupAPI| usb
```

- **核心不是 Windows 服务。**
  - 核心以已登录用户的普通进程运行，因为 WASAPI 环回捕获的是该用户会话的音频。
  - 每个会话的互斥体保证只运行一个实例。再次启动核心会打开窗口。
  - [BlueCaster 服务](integration#the-service-pipe)是例外。这项服务是开发者模式中的原型功能，让用户可以在登录屏幕上使用蓝牙键盘和鼠标。核心由服务运行，音频则由用户会话中的会话代理捕获和播放。
- **托盘属于核心。**
  - 托盘图标的右键菜单（打开、设备、串流和适配器操作、退出）会立即打开，无需启动窗口。
  - 左键单击会打开浮出窗口或主窗口，取决于设置。
- **窗口只负责显示状态。**
  - 窗口先接收核心状态的快照，之后接收每次变更。
  - 关闭窗口或窗口崩溃都不会中断音频。
  - 关闭窗口只是将其隐藏，因此从托盘重新打开会立即显示。
- **Linux 和 macOS 与 Windows 有所不同。**
  - 在 Linux 上，只有桌面带有系统托盘时，核心才会显示托盘图标。单击图标会打开窗口。图标和窗口都尚未在真实的 Linux 桌面上测试过。
  - 在 Wayland 上，窗口能否显示到最前面由桌面决定。单击托盘图标时，核心会将桌面授予的许可（激活令牌）传给窗口。如果桌面不提供令牌，窗口可能会留在其他窗口后面。
  - 在 macOS 上，菜单栏图标取代了托盘图标。从菜单栏图标退出 BlueCaster 时，核心也会停止。
  - 在 macOS 上，由窗口进程显示核心的通知并注册快捷键，因为 macOS 只允许应用使用这两项功能。登录时启动、通知和快捷键尚未在 Mac 上测试。
  - 不带 `--cli` 启动的 `bluecaster-core` 会持续运行，其他程序通过核心的套接字控制核心。
  - 套接字只能由一个核心占用。启动第二个核心时，会提示 BlueCaster 已在运行。
  - `bluecaster-core --quit`、Ctrl+C 和 `SIGTERM` 会停止串流、释放适配器并删除套接字。
- **命令行使用同一个核心。** `bluecaster-core.exe --cli` 在没有托盘和 IPC 的情况下运行核心。模拟器测试就是以这种方式运行的。

## 传输层：BTstack + WinUSB {#transport-btstack--winusb}

BlueCaster 完全绕过 Windows 的蓝牙堆栈，直接与 USB 蓝牙适配器通信。

- **WinUSB**：Microsoft 签名的通用 USB 驱动程序。
- **BTstack**：一个源代码公开的蓝牙堆栈（非商业许可）。BTstack 在用户模式下实现 HCI、L2CAP、AVDTP 和 A2DP。

**优点**：
- 无需驱动签名费用
- 无需测试签名模式
- 无需禁用安全启动（Secure Boot）
- 所有代码都在用户模式下运行（更易于调试）

**取舍**：
- 需要一个专用的 USB 蓝牙适配器（独立于 Windows 的内置蓝牙）
- 适配器使用 WinUSB 期间，Windows 自带的蓝牙无法使用该适配器，除非[与 Windows 共享](../shared-radio-dev)（实验性，开发者模式）
- 由 USB 适配器扫描（GAP inquiry）查找设备，或由用户手动输入设备地址

**工作原理**：
1. 用户在应用中（**适配器 > 替换为 WinUSB 驱动程序**，请参阅[驱动程序分配](#driver-assignment)）或用 Zadig 为 USB 蓝牙适配器分配 WinUSB
2. `hci-transport` crate 通过 WinUSB 使用 `nusb` 打开适配器，并将其作为 HCI 传输连接到 BTstack

```mermaid
sequenceDiagram
    participant App as BlueCaster（BTstack）
    participant Ad as USB 适配器
    participant Sink as 耳机
    App->>Ad: 通过 WinUSB 打开，<br>HCI reset / 初始化
    opt 适配器需要固件
        App->>Ad: 上传固件
    end
    App->>Sink: ACL 连接
    Note over App,Sink: 首次连接时进行 SSP Just Works<br>（保存链接密钥）
    App->>Sink: L2CAP 信道，PSM 0x0019<br>（AVDTP 信令）
    App->>Sink: AVDTP DISCOVER / GET_CAPABILITIES
    Sink-->>App: 流端点和编解码器
    App->>Sink: SET_CONFIGURATION<br>（所选编解码器）、OPEN、START
    loop 串流期间
        App->>Sink: 通过 L2CAP 发送 AVDTP 媒体数据包
    end
```

### USB 恢复措施 {#usb-recovery-steps}

USB 传输层保留了 v1 中真实适配器所需的恢复措施，这样下一次会话面对的就是一个空闲的控制器：

- 打开适配器时重置事件管道和 ACL 管道
- 事件读取失败时重试
- HCI 命令设有超时
- 关闭适配器时发送 HCI Reset（仍处于 bootloader 中的控制器除外）

### 在 USB 上运行 BlueCaster 自有的协议栈 {#bluecasters-own-stack-on-usb}

BlueCaster 自有的协议栈（`bt-stack-host`）使用同一个 USB 传输层。在 Windows 以外的系统上，它是唯一的协议栈。在 Windows 上，开发时可以用环境变量 `BLUECASTER_STACK=rust` 选择这个协议栈。

- **Linux**：传输层通过 usbfs 从内核的蓝牙驱动程序手中接管适配器，关闭时再把适配器交还给该驱动程序。耳机麦克风使用等时传输，BlueCaster 自带的 `nusb` 副本增加了对它的支持。
- **macOS**：传输层通过 IOKit 访问适配器。与 Linux 上一样，耳机麦克风使用等时传输。麦克风尚未用实际适配器测试过。
- **固件**：`bt-stack` 在设置控制器之前运行 `bt-chips` 中的芯片加载程序。`realtek_common` 涵盖大多数 Realtek 芯片（RTL8761B 等）。`bt-stack` 会拒绝没有加载程序的 Realtek 芯片。
- **数据包顺序**：事件和 ACL 数据经由不同的 USB 端点到达，因此到达顺序可能错乱。`bt-engine` 会暂存新链路的数据，直到通告该链路的事件到达。
- **LE Audio**：`bt-stack-host` 还支持播放 LE Audio、Auracast 广播和助听器（ASHA）音频。LE Audio 接收器工具也可以在此协议栈上使用。这部分目前只在模拟器上运行过。`bt-engine` 根据流句柄识别从 bulk 管道收到的 ISO 数据。

### 通过内核的蓝牙驱动程序运行 BlueCaster 自有的协议栈（Linux） {#bluecasters-own-stack-over-the-kernels-bluetooth-driver-linux}

在这条路径上，适配器仍由内核的蓝牙驱动程序管理，固件也由该驱动程序加载。BlueCaster 通过用户信道模式的原始 HCI 套接字与控制器交换 HCI 数据包。在这种模式下，控制器由一个程序独占使用。

- **辅助程序**：打开信道需要 `CAP_NET_ADMIN`。只有 `bluecaster-hci-open` 拥有这项权能。核心启动辅助程序时，把一对套接字的一端作为辅助程序的标准输入。辅助程序关闭控制器，打开信道，放弃权能，把套接字传给核心，然后退出。`hci-open-proto` 定义辅助程序的参数及其给核心的答复。
- **固件**：`bt-stack` 跳过芯片加载程序，因此 Realtek 芯片也能使用。
- **数据包**：每次读取和写入都传送一个完整的数据包。套接字拒绝数据超过 1023 字节的 ACL 数据包，因此 `bt-engine` 把数据包控制在这个限制以内。
- **不支持**：语音链路。内核会接受数据包，但不会把数据包发送给适配器。
- **交还**：套接字关闭后，内核会把处于关闭状态的控制器交还给系统，崩溃后也是如此。正常退出时，BlueCaster 会先重置控制器。崩溃后，已连接的耳机会保持连接，直到控制器再次打开。

`bluecaster-emu-test` 的测试组 `hci-socket` 使用内核中的虚拟 USB 适配器测试这条路径。测试组 `usb` 使用同一个虚拟适配器测试经由 usbfs 的语音链路。

### 在两条路径之间选择（Linux） {#choosing-between-the-two-paths-linux}

`bluecaster-core` 中的 `adapter_way` 把每个物理适配器只列出一次，并决定如何打开。`adapter_way` 通过实例 ID 把内核的控制器与对应的 USB 设备关联起来。不经由 USB 连接的内置控制器只能使用内核的驱动程序。

- **自动**：如果 BlueCaster 有权访问该 USB 设备，并且芯片不需要固件，就直接打开适配器。如果芯片需要固件，则使用内核的驱动程序，因为它已经加载了固件。BlueCaster 自带的加载程序尚未在实际硬件上测试。如果只有一条路径可用，BlueCaster 就使用那条路径。
- **强制指定**：设置 `adapter_way`（`direct` 或 `system`）或选项 `--adapter-way` 可以指定其中一条路径。`--hci-socket hci0` 会跳过这一选择，通过内核的驱动程序打开指定的控制器。
- **两条路径都不可用**：适配器列表会显示原因。开始串流时会失败，并显示相同的消息。
- **重新插拔**：每次启动协议栈时，BlueCaster 都会重新选择。BlueCaster 按实例 ID 记住适配器，因为内核可能会给控制器分配不同的编号。
- **固件下载失败**：BlueCaster 在选择路径之前检查固件文件是否存在。如果之后下载失败，BlueCaster 不会改用另一条路径。

## Crate 结构 {#crate-structure}

代码是一个 Cargo 工作区（仓库根目录的 `Cargo.toml`）。

- **库**：`crates/<layer>/<crate>`，每层一个文件夹。
- **程序**：`app/src/core`、`app/src/ui`、`app/src/driver` 和 `app/src/hci-open`。
- 内置的 `aptx-adaptive` crate 是 `codec-aptx-adaptive` 的路径依赖，不在工作区内。
- 只有 `*-sys` crate（包括 `win-sys`）和 `crates/vendored` 中的第三方 crate 可以包含 `unsafe` 代码。CI 会检查这条规则。

音频按以下顺序经过各层：audio → codecs → processing → profiles → stack → transport。目前 `cargo tree` 可以确认以下规则：

- transport 中的 crate 不依赖协议栈（`btstack-sys`、`bt-host`）。
- processing 中的 crate 也不依赖协议栈。
- `vendor-control` 也不依赖协议栈。它只通过 `link-api` 中的 trait 与已连接的设备通信，这些 trait 由两个协议栈分别实现。
- `bluecaster-core` 同样只通过 `bt-api` 调用运行中的协议栈。`bt-config` 保存协议栈启动时使用的配置。只有 `stack.rs` 会指明具体的协议栈：Windows 上的 `bt-host`，或 BlueCaster 自有的 `bt-stack-host`。密钥文件来自 `bt-store`，HCI 捕获来自 `bt-hci`。
- 协议栈不依赖编码器，也不了解任何编解码器。协议栈通过 `bt-api` 以原始编解码器信息的形式接收流端点和每次配置，并以同样的形式向上传递设备的能力。
- 协议栈不直接或间接依赖任何调用操作系统的 crate。启动时，核心以 `bt-hci` 中 `TransportSource` trait 的形式把传输层交给协议栈。

实线箭头从一个 crate 指向它所使用的 crate。

```mermaid
flowchart LR
    core["bluecaster-core"] --> api["bt-api / link-api<br>（trait）"]
    vendor["vendor-control"] --> api
    host["bt-host<br>（BTstack）"] -.->|"实现"| api
    own["bt-stack-host<br>（自有协议栈）"] -.->|"实现"| api
    own --> run["bt-stack"]
    run --> eng["bt-engine"] --> proto["bt-proto"]
    host --> mq["media-queue"]
    run --> mq
    pipe["pipeline"] --> mq
    host --> hci["bt-hci<br>（TransportSource）"]
    run --> hci
    usb["hci-transport"] -.->|"实现"| hci
```

其他依赖关系尚未遵循这一顺序。例如，`auracast` 使用 `stack` 中的 `bt-api`。

调用操作系统的代码留在负责相应功能的层中：

- platform 层
- audio 层的设备 crate（`audio-capture`、`audio-render`、`audio-devices`）
- `pcm-link`，即两个进程共享的音频内存
- 负责连接适配器的 `hci-transport`
- 把键盘和鼠标输入传给 Windows 的 `input-helper`
- `app/src` 中的程序，以及属于窗口程序的 `ui-host`

其他 crate 需要操作系统的功能时，通过钩子或 trait 获取，由负责该功能的 crate 提供实现。启动时，`bluecaster-core.exe` 将 `os-api` 的实现传给核心，核心再用它设置大多数钩子（`os_hooks`）。

`python tools/check_layers.py` 会检查这些规则，CI 也会运行该脚本。脚本中列出了所有例外及其原因。

| 文件夹 | Crate | 作用 |
|:--|:--|:--|
| `crates/audio` | `audio-capture` | WASAPI 捕获（`wasapi` crate）：系统环回、虚拟设备、单个应用（进程环回）、BlueCaster 自有的虚拟线缆；在 Linux 上是 PipeWire 捕获（`pipewire` crate）：默认输出设备、BlueCaster 自有的输出设备、单个应用；在 macOS 上是 Core Audio 捕获（`cpal` crate）：输出设备、输入设备或单个应用；应用列表、测试音、重新打开已停止的音源（`supervise`） |
| `crates/audio` | `audio-render` | 播放：在输出设备上播放耳机麦克风和 A2DP 接收工具的音乐（WASAPI、Core Audio 或 PipeWire）、Linux 上 BlueCaster 自己的麦克风设备、WAV 文件、在第二个输出上播放测试信号 |
| `crates/audio` | `audio-devices` | 系统的音频设备：设备列表、默认设备、输出音量、按应用的音量（音量合成器，仅限 Windows 和 Linux） |
| `crates/audio` | `audio-driver-proto` | 应用与 BlueCaster 自有虚拟音频驱动程序之间的消息 |
| `crates/audio` | `pcm-link` | 两个进程之间的 PCM：共享内存中的无锁环形缓冲区和一个唤醒事件 |
| `crates/audio` | `resample` | 在音频 API 不转换采样率的系统上，转换流式音频的采样率。采用带限重采样，可以安全地在音频回调中运行 |
| `crates/audio` | `test-signal` | 用于测量的测试信号（音调、扫频、噪声、咔嗒声）及其 WAV 文件 |
| `crates/codecs` | `ldac-sys`、`openaptx-sys`、`fdkaac-sys`、`lhdcv5-sys`、`opus-sys`、`ssc-sys`、`lc3-sys` | 构建 C 编码器并对外提供；每个库一个 crate，使各自的许可证保持分离 |
| `crates/codecs` | `ldacdec-sys`、`lhdcv5-dec-sys` | 构建 A2DP 接收工具的 LDAC 和 LHDC V5 解码器并对外提供 |
| `crates/codecs` | `sbc-voice-sys` | 独立于协议栈构建 BTstack 自带的编解码器：SBC 解码器、mSBC 编码器和解码器、CVSD 丢包补偿 |
| `crates/codecs` | `a2dp-caps` | A2DP 编解码器及其协商所用的类型（不含编码器）：编解码器表（`CodecKind`）、SBC 和 AAC 的 Codec Information 格式、`Negotiate` trait 及其读取的 `Offer`、配置、开发者模式设置 |
| `crates/codecs` | `codec-api` | 编码器的公共接口：`Encoder` trait 及其配置和错误类型，以及描述符 trait `Codec`；不含任何编解码器专用内容 |
| `crates/codecs` | `codec-sbc`, `codec-aac`, `codec-aptx`, `codec-aptx-adaptive`, `codec-ldac`, `codec-lhdcv5`, `codec-opus`, `codec-ssc`, `codec-lc3`, `codec-g722` | 每个编解码器系列一个 crate：该系列的编码器；A2DP 系列还包含读取自身 Codec Information 的代码（始终编入）和各编解码器的描述符（`Codec`）。SBC 编码器是 Bluedroid 编码器的 Rust 移植版，也用于 SBC XQ 和 FastStream；G.722 用 Rust 编写；其他编码器是安全封装 |
| `crates/codecs` | `codec` | 注册中心：提供每个编解码器的协商和描述符（`codec::negotiation`、`codec::descriptor`），构建其编码器，保存设备提供的内容（`codec::caps::RemoteCaps`）并选择编解码器。每个编解码器系列都有一个 feature，用来编入该系列的编码器。关闭 feature 后，BlueCaster 仍会在设备提供的内容中识别该编解码器，但不会使用 |
| `crates/codecs` | `aptx-adaptive` | Rust 编写的 aptX Adaptive 编码器（内置自 AKS-Logic/aptx-adaptive-linux，MIT） |
| `crates/codecs` | `le-game-codec` | 游戏模式：LE Audio 游戏适配器的游戏编解码器，包括编码器和解码器 |
| `crates/codecs` | `a2dp-sink` | A2DP 接收工具的接收端：对音源发送的数据解包并解码 |
| `crates/processing` | `pipeline` | PCM 环形缓冲区、格式转换、缩混、编码、媒体负载、发送节奏控制、ABR |
| `crates/processing` | `media-queue` | 把编码后的音频从编码线程交给协议栈：媒体数据包环形缓冲区、LE Audio SDU 队列、链路统计 |
| `crates/processing` | `le-stream` | 编码线程与 LE Audio 代码共用的部分：流的配置（声道、编解码器、时序），以及两者之间传递编码后音频的队列 |
| `crates/processing` | `multi-output` | 将一路捕获发送到多个输出：使各输出保持同步的延迟、左右耳各用一个输出的配对、各输出之间的比特率分配 |
| `crates/processing` | `chain-api` | 音频处理模块的公共接口：一个 trait 用于音频分配到各输出之前的空间处理，一个 trait 用于单个输出的处理，以及在播放过程中更改设置的方式 |
| `crates/processing` | `spatial-matrix` | 矩阵混音器（开发者模式），首个空间处理模块：为每个输出混合音源的各声道，并应用该输出的延迟、极性、均衡器和分频 |
| `crates/processing` | `dsp`、`speaker-layout` | 均衡器、噪声门和限幅器；各声道对应的扬声器以及立体声缩混 |
| `crates/profiles` | `le-audio` | LE Audio：不依赖 BTstack 和 Windows 的逻辑（assigned numbers、LTV、PACS / ASCS PDU、预设、CSIP / VCP / MCP / CCP 模型） |
| `crates/profiles` | `auracast` | Auracast 广播：广播的配置和音量、通过两个适配器发送 5.1、指示接收器播放广播的助手 |
| `crates/profiles` | `voice-link` | 耳机麦克风的音频：把捕获的音频缩混后用于上行，以及基于 SCO 负载的语音编解码器 CVSD / mSBC / LC3-SWB。麦克风的声音由 `audio-render` 在所选的输出设备上播放；在 Linux 上，也可以作为输入设备提供给应用 |
| `crates/profiles` | `lan-audio` | 电脑音频互联：通过局域网把 PCM 从一台 PC 发送到另一台 PC，经过配对和加密 |
| `crates/profiles` | `hid-types`、`hid-input`、`hid-bridge`、`input-helper` | 键盘和鼠标：把 HID 报告解码为按键和鼠标事件，再由用户会话中的辅助进程传给 Windows。`hid-types` 提供 `bt-api` 使用的输入类型。`hid-bridge` 在 Windows 中将游戏控制器和触摸板显示为 USB 设备。 |
| `crates/profiles` | `link-api` | 协议栈之上的代码与已连接设备通信所用的 API：RFCOMM、L2CAP、GATT 和 SDP 各一个 trait，以及它们的数据类型。`bt-api` 也包含全部这些内容 |
| `crates/profiles` | `vendor-control` | 耳机厂商自己的控制协议（噪声控制、均衡器、多点连接、电量、编解码器设置），通过 RFCOMM、经典 L2CAP 和 GATT 传输 |
| `crates/stack` | `btstack-sys` | 用 `cc`（MSVC）构建 BTstack，手写的 FFI 声明和安全封装，`btstack_config.h`。BTstack 只能在其运行循环线程上调用，`!Send` 的 `Stack` 令牌保证了这一点 |
| `crates/stack` | `bt-host` | 在独立线程上运行 BTstack，由命令和类型化事件驱动：GAP、A2DP Source、AVRCP、SDP、用于直通（`rfcomm.*`）的 RFCOMM 信道、设备的 SDP 服务、AFH、运行 `bt-chips` 中的芯片加载程序、芯片探测和芯片脚本、LE Audio（`le/`） |
| `crates/stack` | `bt-config` | 协议栈启动时使用的配置，不含协议栈本身：`HostConfig`、适配器名称、AFH 信道策略、媒体刷新超时 |
| `crates/stack` | `bt-api` | 供协议栈之上的代码使用、不依赖具体协议栈的 API：按角色划分的调用（A2DP 流、音量和按键、语音链路、LE Audio、广播、助听器、键盘和鼠标、配对、设备搜索、RFCOMM、L2CAP、GATT、SDP）以 trait 形式提供，以及它们的数据类型；还有以原始编解码器信息表示的 A2DP 流端点。这些 trait 由 `bt-host`（`BtHost`）和 `bt-stack-host`（`StackHost`）实现 |
| `crates/stack` | `bt-store` | 配对文件：链接密钥、LE 绑定、从 Windows 获取的 LE 密钥、协调集、GATT 缓存和 HID 描述符。协议栈在运行期间使用这些文件；协议栈停止时由核心修改 |
| `crates/stack` | `bt-stack-host` | 以 `bt-api` 为接口的 BlueCaster 自有协议栈：连接策略、链接密钥、事件和日志行 |
| `crates/stack` | `bt-stack` | 在独立线程上运行 `bt-engine`，并负责传输层、HCI 捕获、计时器和媒体队列。首先运行 `bt-chips` 中的芯片加载程序。还负责运行芯片探测和芯片脚本 |
| `crates/stack` | `bt-engine` | BlueCaster 自有协议栈的状态机，不含 I/O、线程和时钟：HCI、ACL 链路、L2CAP、SDP、AVDTP 源端和接收端、AVRCP、RFCOMM、HFP、HID 主机，以及带有 GATT 客户端、配对和 ISO 流功能的 LE |
| `crates/stack` | `bt-proto` | 为 `bt-engine` 编码和解析蓝牙数据包：HCI、L2CAP、SDP、AVDTP、AVRCP、RFCOMM、HFP、ATT、SMP、RTP。不保存任何状态 |
| `crates/transport` | `bt-hci` | 协议栈与其 HCI 传输之间的约定：数据包、USB 控制请求、返回协议栈的路径；HCI 捕获（`.pklg`） |
| `crates/transport` | `hci-transport` | USB 上的 HCI（“H2”），使用 `nusb`（WinUSB、macOS 上的 IOKit、Linux 上的 usbfs）或 BlueCaster 自有的 Windows 驱动程序；通过 TCP 连接虚拟控制器（`tools/bluecaster-emu`）的 H4；在 Linux 上，还可通过 `bluecaster-hci-open` 打开的原始套接字收发 HCI。还可以与系统自带的蓝牙协议栈共享适配器（`shared`，实验性） |
| `crates/transport` | `bt-chips` | HCI 初始化之前的控制器准备：芯片加载程序（`bringup`）、固件查找、芯片探测和芯片脚本、芯片检测 |
| `crates/transport` | `hci-socket-sys` | 从内核的蓝牙驱动程序手中接管控制器的 Linux 系统调用：打开套接字、关闭控制器、绑定。由 `bluecaster-hci-open` 和测试接收器 `bluecaster-sink` 使用 |
| `crates/transport` | `hci-open-proto` | 核心传给 `bluecaster-hci-open` 的参数，以及辅助程序的答复 |
| `crates/transport` | `driver-proto` | 应用与 BlueCaster 自有 USB 驱动程序之间传递的消息 |
| `crates/transport` | `driver-logic` | BlueCaster 自有 USB 驱动程序中无需调用 Windows 就能做出的判断，因此不用驱动程序工具包也能测试。只有该驱动程序使用 |
| `crates/transport` | `driver-info` | 以纯数据表示 Windows 中有关 USB 适配器及其驱动程序的信息：设备的 ID 和状态、驱动程序包的 INF、Zadig 等工具生成的程序包、已安装的驱动程序。由 `win-sys` 读取，供 `bt-chips` 和核心使用 |
| `crates/platform` | `win-sys` | 没有 Rust 库可用的 Win32 API：MMCSS、默认音频设备（IPolicyConfig）、WLAN API（AFH）、电源通知、Run 注册表项、媒体键、管道的 DACL、权限提升、WinUSB 驱动程序分配（SetupAPI），以及 Windows 自带的蓝牙（其无线电、已配对设备和链接密钥） |
| `crates/platform` | `mac-sys` | 没有安全的 Rust 库可用的 macOS API：音频线程的调度、音频设备的连接方式及其音量、默认设备、设备变更通知、共享时钟、睡眠和唤醒、电源、macOS 版本、进程的 CPU 时间和线程、为进程停用 App Nap、Wi-Fi 信道、菜单栏中的图标、强调色、正在录音的应用、录制应用或设备所播放声音的 tap、应用的通知、在所有应用中都有效的快捷键，以及按下媒体键。在其他系统上为空 |
| `crates/platform` | `linux-sys` | 没有安全的 Rust 库可用的 Linux 服务：提高音频线程的优先级（通过 D-Bus 使用 RealtimeKit，或直接调用内核），并通过 D-Bus 处理睡眠和唤醒、与系统配对的设备、媒体播放器、桌面通知、托盘图标和 Wi-Fi 频率（来自 NetworkManager）。在其他系统上为空 |
| `crates/platform` | `os-api` | 核心需要操作系统提供的功能：每种角色一个 trait（加密文件、USB 适配器、Windows 自带的蓝牙、Wi-Fi、电源、系统信息、进程、输入、名称）及其数据类型 |
| `crates/platform` | `os-host` | 实现 `os-api` 的 trait：在 Windows 上使用 `win-sys`，在 macOS 上使用 `mac-sys`，在 Linux 上使用 `linux-sys`、内核和 D-Bus |
| `crates/platform` | `ipc` | 核心与窗口共享的协议类型（serde；用 `ts-rs` 生成 TypeScript 类型）、消息分帧，以及用于 Linux 和 macOS 的 Unix 域套接字 |
| `crates/platform` | `service-trust` | 向 Windows 查询 BlueCaster 服务的状态，并检查管道是否确实属于该服务 |
| `crates/platform` | `session-host` | 在统一的接口 `SessionHost` 之后运行与会话绑定的工作（设备列表、捕获、播放），可以在核心的进程中运行，也可以通过命名管道在会话代理（`--session-agent`）中运行 |
| `crates/platform` | `extern-version` | 构建时检查 `extern/` 中的每个库是否位于 `extern/versions.txt` 列出的提交 |
| `crates/app` | `bluecaster-core`（目录 `core`） | 状态机、重新连接、睡眠 / 恢复、配置文件、设置和 v1 迁移、音量同步、输出静音、更新检查、Realtek 固件下载、接收器测试客户端、统计 |
| `crates/app` | `ui-model` | 不依赖窗口本身的窗口逻辑：窗口所见的核心状态、翻译、格式化以及各页面的规则；全部可用普通的 `cargo test` 测试 |
| `crates/app` | `ui-host` | 窗口进程中与界面无关的工作：与核心的连接、应用内更新（用 `minisign-verify` 校验签名）、服务附加组件、单实例处理和日志。在 Windows 以外的系统上，没有服务附加组件，有更新时只会提示，不会安装 |
| `crates/vendored` | `nusb`、`gpui-pre-windows`、`accesskit-windows` | 经 BlueCaster 修改的第三方 crate，用来替代其 crates.io 版本 |
| `app/src` | `bluecaster-core-exe`（`app/src/core`） | `bluecaster-core.exe`：核心、托盘（`tao` 事件循环上的 `tray-icon`，Linux 上使用 D-Bus）、IPC 服务器、`--cli` |
| `app/src` | `bluecaster-ui`（`app/src/ui`） | `bluecaster.exe`：基于 GPUI（`gpui-kit`）的页面、控件和主题，以及托盘浮出窗口。在 macOS 上有菜单栏图标（`os/macos`），没有浮出窗口；不同系统的代码分别位于 `os/windows` 和 `os/portable` |
| `app/src` | `bluecaster-driver`（`app/src/driver`） | `bluecaster-driver.exe`：提升权限运行的辅助程序。它的 `audio-cable` 命令使用音频驱动程序工作区中的 `audio-cables` crate（`drivers/bluecaster-audio/cables`） |
| `app/src` | `bluecaster-hci-open`（`app/src/hci-open`） | Linux 上的辅助程序，替核心从内核的蓝牙驱动程序手中接管控制器。共享适配器时，还会打开内核中用于虚拟控制器的设备节点 |

## 音频路径与线程 {#audio-path-and-threads}

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    out["系统音频输出（环回 / 虚拟设备 / 单个应用）"]
    out --> cap["capture 线程：<br>WASAPI，事件驱动（通常为 float32，44.1–96 kHz）"]
    cap -->|"无锁环形缓冲区（PCM）"| enc["encode 线程：<br>转换、缩混、编码器、媒体负载 + RTP 标头、ABR"]
    enc -->|"无锁环形缓冲区<br>（数据包）"| stack["bt-runloop 线程：BTstack → AVDTP → L2CAP → HCI"]
    stack --> usb["hci-transport → WinUSB → USB 蓝牙适配器 → 无线电"]
    usb -.-> hp["耳机 / 音箱"]
```

| 线程 | 优先级 | 工作 |
|:-------|:---------|:-----|
| capture | MMCSS "Audio" | 读取 WASAPI；在无声的时段填充静音 |
| encode | MMCSS "Pro Audio" | 把 PCM 转换为编码器所需的输入格式，按完整的编码块进行编码（剩余部分等下一轮），并将帧打包进媒体负载；每轮约 10 ms，使数据包均匀发出 |
| bt-runloop | -- | BTstack 的运行循环；每当 L2CAP 可以发送时，就发送一个排队的数据包。每次有数据包入队时，发送队列（64 个数据包）会从最旧的开始，丢弃已等待 100 ms（适配器不丢弃数据包时为 350 ms）的数据包。只有媒体通道的数据包可刷新（flushable）：适配器会丢弃未能在 100 ms 内送达的数据包 |
| USB | -- | WinUSB 传输：每个 IN 管道（事件、ACL 数据）上同时有三个读取请求，另有一个写入器负责命令、一个负责 ACL 数据（最多同时进行 8 个传输） |
| core | Normal | 状态机、IPC（tokio；RFCOMM 直通按连接划分的队列）、设置、统计（4 Hz）、更新检查 |

- **不分配内存，不加锁**：串流开始后，音频路径不再分配内存，也不获取任何锁。
- **统计**：统计数据是原子计数器，核心每秒读取四次。
- **访问 BTstack**：BTstack 不是线程安全的，因此其他线程只向它发送命令，由 bt-runloop 线程执行。

### Linux 上的线程优先级 {#thread-priority-on-linux}

上表列出的是 Windows 上的优先级。在 Linux 上，每个音频线程启动时都会请求更高的优先级。`linux-sys` 按顺序尝试以下方法，并采用第一个成功的方法：

1. 由 RealtimeKit 授予实时优先级。RealtimeKit 是大多数桌面环境自带的系统服务，只对在本机登录的用户有效，对通过 SSH 登录的用户无效。
2. 直接设置实时优先级。适用于 root，以及限制（`ulimit -r`）允许的用户。
3. 由 RealtimeKit 设置 nice 值 -11。
4. 直接设置相同的 nice 值，前提是用户的限制（`ulimit -e`）允许。

如果所有方法都失败，线程会保持普通优先级。每种结果在日志中只显示一次。

| 线程 | 实时优先级 |
|:--------|:-------------------|
| 编码、蓝牙协议栈、USB 传输、HCI 套接字 | 20 |
| 捕获（仅填充无声的时段）、测试音、从另一台 PC 接收的声音 | 15 |
| 电脑音频互联的网络线程 | 无，仅使用 nice 值 |

- **捕获的声音**由 PipeWire 的线程送达，该线程的优先级由 PipeWire 设置。
- **失控的线程**：如果某个实时线程连续占用 CPU 达 150 ms，`linux-sys` 会把 BlueCaster 的所有音频线程恢复为普通优先级。声音会继续播放，系统的其他部分也能保持响应。

## 核心与 IPC {#core-and-ipc}

窗口通过用户的命名管道 `\\.\pipe\bluecaster-<user SID>` 与核心通信。该管道的 DACL 只允许该用户访问。消息是带长度前缀的 JSON 帧。

在 Linux 和 macOS 上，核心通过只有该用户才能打开的 Unix 域套接字提供相同的消息。套接字的路径请参阅[集成（IPC）](integration#socket)。

### 连接过程 {#connection-sequence}

窗口的连接方式与其他客户端相同。握手、事件和请求请参阅[集成（IPC）](integration#handshake)。

- 如果核心以 `reject` 应答，窗口会提示这两个程序版本不一致。
- 如果窗口漏掉了某个修订号，窗口会重新获取快照。

### 错误、订阅和其他客户端 {#errors-subscriptions-and-other-clients}

- **其他程序**也使用同一个管道或套接字，请参阅[集成（IPC）](integration)。
- **错误**是带参数的代码（例如 `adapter.driver_missing`），而不是文本。窗口会翻译这些代码，并在消息旁边显示解决方法。
- **高频数据**（链路质量、日志）只在有页面订阅时才会发送。

### 连接状态机 {#connection-state-machine}

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Connecting: 开始
    Connecting --> Streaming: 流已开始
    Connecting --> Idle: 已停止
    Connecting --> Error: 初始化 / 连接 /<br>编解码器失败
    Streaming --> Reconnecting: 连接断开
    Reconnecting --> Streaming: 已重新连接
    Reconnecting --> Error: 重新连接失败
    Reconnecting --> Idle: 停止
    Streaming --> Idle: 停止
    Error --> Connecting: 再次开始
```

| 情况 | 尝试次数 |
|:----------|:---------|
| 连接失败 | 最多 3 次 |
| 链路断开：耳机超出范围 | 立即尝试 3 次，之后在约 9 分钟内再尝试 10 次。后续的尝试可以通过开发者模式中的设置更改 |
| 链路断开：耳机关闭后又重新连接 | 最多 3 次 |
| 堆栈重启后链路断开（睡眠之后，或适配器停止工作之后） | 最多 10 次 |

如果耳机已关闭，或已切换到其他设备，BlueCaster 不会主动连接耳机，以免把耳机从手机那里抢过来。这时 BlueCaster 会等待耳机重新连接。

PC 进入睡眠时，核心会停止 BTstack，但不把断开的链路算作失败。PC 唤醒后，核心会重新连接。

## 驱动程序分配 {#driver-assignment}

Windows 8 及更高版本自带 Microsoft 签名的 WinUSB 驱动程序（`winusb.inf`）。`bluecaster-driver.exe` 通过 SetupAPI 完成设备管理器中“更新驱动程序 > 让我从列表中选取 > WinUsb Device”所做的操作：

1. 通过设备实例 ID 打开适配器。
2. 向其 `Device Parameters` 写入 `DeviceInterfaceGUIDs` 值，使 WinUSB 为其注册设备接口。
3. 选择 `%SystemRoot%\INF\winusb.inf` 中的“WinUsb Device”型号，并用 `DiInstallDevice` 安装。
   - 这个系统自带的驱动程序本身已签名，因此不会安装任何证书。
   - Zadig / libwdi 则会用自签名证书为生成的 INF 签名。
4. **恢复**：删除设备（`DiUninstallDevice`）并重新枚举。
   - Windows 随后会再次选择排名最高的驱动程序（通常是 `BthUSB` 或厂商的驱动程序）。
   - 适配器之前的驱动程序会记录在设置文件夹（`adapters\driver\`）中，并在恢复后进行比对。
   - `restore --records <folder>` 会在一次提升权限的运行中恢复所有已记录的适配器。卸载程序会在询问用户后使用这一命令。

**提升权限**：
- 核心从不以管理员身份运行。
- 分配或恢复驱动程序时，核心会通过 UAC 提示（`ShellExecuteEx` "runas"）启动辅助程序，并读取辅助程序的 JSON 结果。
- 列出适配器及其驱动程序不需要提升权限。

**BlueCaster 自己的驱动程序**（实验性，开发者模式）：
- `assign --method driver` 会在适配器上安装 BlueCaster 自己的驱动程序，而不是 WinUSB。不带 `--method` 时，辅助程序分配 WinUSB。
- 驱动程序包必须位于 `bluecaster-driver.exe` 旁边的 `driver` 文件夹中。目前还没有任何版本包含该程序包，因此分配会失败，并返回 `driver_package_missing`。
- 两种驱动程序的**恢复**方式相同。
- 该驱动程序及其当前状态请参阅[开发者笔记](../driver-method-dev)。

```mermaid
sequenceDiagram
    participant Core as bluecaster-core
    participant Drv as bluecaster-driver（提升权限）
    participant Win as Windows (SetupAPI)
    Core->>Drv: 通过 UAC 提示启动
    alt 分配
        Drv->>Win: 在 Device Parameters<br>中写入 DeviceInterfaceGUIDs
        Drv->>Win: 安装 winusb.inf（WinUsb Device）
    else 恢复
        Drv->>Win: 删除设备并重新枚举
        Win->>Win: 重新选择最合适的驱动程序
    end
    Drv-->>Core: 结果（JSON）
```

## 主要模块 {#key-modules}

### 编解码器选择（`codec::caps`） {#codec-choice-codeccaps}

`codec::caps` 读取远端提供的内容，决定串流使用哪种编解码器、采样率和音质。

```mermaid
flowchart TD
    mode{"配置文件中的编解码器"} -->|"自动"| pick["用“自动”选择的<br>编解码器串流"]
    mode -->|"指定的编解码器"| offers{"设备是否提供<br>该编解码器？"}
    offers -->|"是"| use["用所选的编解码器串流"]
    offers -->|"否"| forced{"仍在其卡片上选择了它？<br>（codec_forced）"}
    forced -->|"是"| use
    forced -->|"否（配置文件或 --fallback）"| pick
    forced -->|"否（命令行）"| err["报告错误"]
```

- **远端的能力**：解析标准的 SBC 和 AAC 元素以及厂商编解码器。
  - aptX LL 在两种厂商 ID 下都能识别。
  - aptX Adaptive 可识别 R1 和 R2 接收端，仅在支持 48 kHz 立体声时可用。
- **选择编解码器**：“自动”会选择远端提供的音质最高的编解码器。
  - 如果远端不提供某个编解码器，但用户仍在其卡片上选择了它（配置文件的 `codec_forced`），则照样请求，不回退（`RemoteCaps::forcing`）。
  - 如果某个编解码器的卡片提供的选项多于远端列出的内容（`unlisted_options`），则按 `RemoteCaps::unlisted` 配置。
- **自动选择设置**（`auto_codec`，**编解码器 > 自动选择支持的音质最高的编解码器**）：该设置开启时，每个 A2DP 配置文件都以“自动”及其默认设置串流。
  - 自 schema 5 起，这是适用于所有设备的一项设置。
  - 设备的配置文件会保留所选的编解码器，在该设置关闭时使用。
- **编解码器顺序**：遵循用户拖动设备卡片设定的顺序（配置文件的 `codec_order`；`codec::AutoOrder`，为空时表示按音质从高到低）。
  - 该顺序既用于“自动”的选择，也用于所选编解码器的回退，自动选择开启时同样适用。
  - FastStream、Opus 05 和 SSC 从不会被“自动”选中，也不会作为回退。
- **aptX 系列的采样率**：从远端通告的采样率中选择 44.1 或 48 kHz。由 WASAPI 对捕获的音频重采样。
  - aptX Adaptive 使用 48 kHz。如果选择了 96 kHz、音质为高，且接收端为 R2 并列出 96 kHz，则使用 96 kHz。
- **采样率设为“自动”**（自动选择开启时也是如此）：请求 48 kHz。如果接收端没有列出 48 kHz，各编解码器的选择逻辑会采用接收端列出的最佳采样率（issue #86：既不是列出的最高采样率，也不是 Windows 的混音采样率）。
- **音质**：配置文件的音质会映射为编解码器提供的档位（`Quality::for_codec`，issue #86）：

  | 编解码器 | 音质 |
  |:------|:----------|
  | LDAC | 高 / 中（`sq`）/ 低（`mq`） |
  | LHDC V5 | 高 / 中高（`mhq`）/ 中（`sq`）/ 低（`mq`） |
  | aptX Adaptive | 高 / 低延迟 |
  | 其他所有编解码器 | 高（设备接受的最高比特率） |

  编解码器已不再提供的音质（aptX Adaptive 的标准 / 移动，AAC 的较低档位）按高运行。
- **记录的能力**：对于设备提供的每个编解码器，`codec::caps` 会记录设备列出的内容（`KnownCodecs.caps`：采样率、位深度、最大比特率；`RemoteCaps::listed_*`）。编解码器设置随后只提供这些选项。SBC 的 bitpool 范围此前就已记录。

<details markdown="1">
<summary>从 2.0.2 beta 版本升级</summary>

2.0.2 的 beta 版本为所有设备使用同一个编解码器顺序，即 settings.json 的 `auto_order`。该设置现在已被忽略。

</details>

### 蓝牙主机（`bt-host`） {#bluetooth-host-bt-host}

**职责**：

- **堆栈**
  - 在独立线程上以 USB（或 TCP）HCI 传输运行 BTstack
  - 注册流端点：厂商编解码器（LDAC、aptX HD、aptX、aptX LL、LHDC V5、FastStream、Opus、Opus 05、aptX Adaptive、SSC）以及 SBC（SBC XQ 也使用它）和 AAC：共 12 个。BTstack 的上限（`MAX_NR_AVDTP_STREAM_ENDPOINTS`）更高，为 A2DP 接收工具和同时使用多副耳机留出余量
  - 注册 SDP 记录：A2DP Source、AVRCP Controller、AVRCP Target，以及 HFP Audio Gateway（仅用于电量，在该设置开启期间）
- **连接**
  - 管理 SSP 配对（Just Works、General Bonding；链接密钥持久保存）
  - 连接超时后拆除半开的连接，确保重试能正常进行
  - 重试失败的连接（最多 3 次），并区分失败原因：无应答、链路无数据、远端主动断开、身份验证
  - 丢弃设备已不再识别的链接密钥并重新配对
  - 用于设备扫描的 GAP inquiry
- **音频控制与链路质量**
  - AVRCP 绝对音量和耳机按键
  - AFH 主机信道分类，以及为链路质量视图读取 RSSI / AFH
- **固件加载**
  - 大多数 Realtek 芯片的固件，以及固件文件夹中的 Broadcom `.hcd` 文件，由 BTstack 的芯片组驱动加载
  - `bt-chips` 中的加载程序涵盖 Intel、MediaTek、Qualcomm（包括 AR30xx）、Broadcom 的 Windows 驱动程序中的补丁，以及固件只包含在 Realtek 的 Windows 驱动程序中的 Realtek 芯片（`realtek_btnic`）。这些加载程序由 `bt-host` 在自己的线程上运行
  - 适配器启动期间，**适配器**页面会显示加载进度
- **开发者模式**
  - 芯片探测：适配器对标准读取命令的应答，以 JSON 报告保存在 `logs\probe\`
  - 芯片脚本：以文本编写的请求，在使用 WinUSB 的适配器上运行
  - 已连接设备列出的 SDP 服务
- **HCI 捕获**（`.pklg`）：在连接中途开始捕获时，也会包含连接建立过程

**使用的主要 BTstack API**：
- `a2dp_source_create_stream_endpoint()`——注册编解码器端点
- `a2dp_source_establish_stream()`——连接到 A2DP 接收端
- `a2dp_source_set_config_other()`——配置厂商特定的编解码器
- `a2dp_source_stream_send_media_payload_rtp()`——发送带 RTP 标头的编码音频（LDAC、aptX HD、AAC、SBC、SBC XQ、LHDC V5、Opus）
- `a2dp_source_stream_send_media_packet()`——发送不带 RTP 标头的原始媒体数据包（aptX、aptX LL、FastStream），或带有 BlueCaster 自己的 RTP 标头的媒体数据包（aptX Adaptive）

### 音频捕获（`audio-capture`） {#audio-capture-audio-capture}

在 Windows 上，`audio-capture` 使用 Windows 音频会话 API：

- **来源**：默认输出设备的系统环回、所选（虚拟）设备的环回，或单个应用及其子进程的进程环回（Windows 10 内部版本 19041 或更高版本）
- **格式**：提供设备在共享模式下的混音格式（通常为 float32）。由流水线为编码器转换。
- **应用程序模式**：等待应用启动，并在应用重启后继续捕获
- **在 macOS 上**（`src/macos/`）：通过 Core Audio（`cpal` crate）捕获。捕获输出设备或应用需要 macOS 14.6 或更高版本。
  - 应用程序模式通过 Core Audio 的 tap 录制该应用各个进程的声音，并随进程的启动和结束自动更新。应用包内的辅助程序也属于该应用。
  - 同时带有输入的输出设备通过 `mac-sys` 的 tap 录制，因为 `cpal` 会改为录制麦克风。
  - 这两种 tap 都尚未在 Mac 上测试过。
- **在 Linux 上**（`src/linux/`）：通过 PipeWire（`pipewire` crate）捕获。
  - 应用程序模式会将该应用的所有 PipeWire 流连接到捕获流。应用的声音仍会在其自己的输出设备上播放。
  - 系统环回录制默认输出设备，默认设备更改时会跟着切换。
  - 虚拟设备是 BlueCaster 自有的虚拟音频设备（仅扬声器）。这个设备就是捕获流本身，因此只在捕获期间存在，也不需要驱动程序。用途相同的 [Windows 驱动程序](../virtual-audio-driver-dev)正在开发中。
  - PipeWire 把声音转换为所请求的采样率，并在自己的实时线程上以 float32 提供。
- **应用音量**（`audio-devices`）：像 Windows 的音量合成器一样，在默认输出上设置应用的音量和静音。在 Linux 上，则设置该应用的 PipeWire 流在所有输出上的音量。
  - 会话的音量会作用于环回捕获。
  - 即使在系统环回串流期间核心将该输出静音，也是如此（`bluecaster-core::mute_output`）。

### 音频播放（`audio-render`） {#audio-playback-audio-render}

- **在 Windows 上**，通过 WASAPI 以共享模式播放。采样率由 Windows 转换。
- **在 macOS 上**（`src/macos/`），通过 Core Audio（`cpal` crate）以设备当前的采样率播放。采样率由 BlueCaster 转换。
- **在 Linux 上**（`src/linux/`），通过 PipeWire（`pipewire` crate）播放。采样率由 PipeWire 转换。
  - 如果没有选择设备，则始终在当前的默认输出设备上播放。
  - 耳机麦克风的声音会送到专用的输入设备 **BlueCaster Microphone**。这个设备就是播放流本身，因此只在麦克风开启期间存在，也不需要驱动程序。
  - 没有应用从该设备录音时，BlueCaster 仍会持续读取麦克风的声音并将其丢弃。因此，应用开始录音时得到的是当下的声音。
  - 播放功能目前只在使用无声设备的 PipeWire 会话中测试过，尚未在带声卡的桌面系统上测试。

### 厂商协议（`vendor-control`） {#vendor-protocols-bluecaster-corevendor}

有些耳塞只有在厂商应用通过耳塞自己的 RFCOMM 服务打开某个模式后，才会提供某个编解码器或比特率。各厂商模块通过 BlueCaster 的链路完成同样的操作。

这些模块位于 `vendor-control` crate 中，`bluecaster-core` 将其重新导出为 `vendor`。该 crate 还包含不切换编解码器的模块。这些模块为 AirPods、Samsung、Bose、Sennheiser、Pixel Buds、realme、小米、1MORE、TOZO、Jabra、Jieli、Baseus、Haylou、Shokz、JBL 和 Bowers & Wilkins 提供噪声控制、均衡器、多点连接或电量功能。

模块识别耳塞的方式：

- **Device ID 记录**：以记录中的制造商 ID 为准。
- **没有记录**：如果耳塞列出了只有某个厂商的耳塞才提供的服务，就视为该厂商的耳塞。
- **记录中是芯片制造商的 ID**：对于 vivo、Sony、Nothing、Soundcore、Edifier、Sennheiser、realme 和小米，无论 Device ID 标明哪个制造商，都以厂商自己的服务为准（`Vendor::service_over_device_id`、`Vendor::claim`）。对于 OPPO，只要有 Device ID，就以 Device ID 为准。
- **没有已知的 ID**：对于 SoundPEATS、QCY 和 Moondrop，只有在**开发者 > 流传输 > 厂商**中选择**始终**，才会启用编解码器切换。这些模块在写入任何内容之前，还会检查设备自身的应答。
- **探测**：如果 Device ID 和服务都不能表明制造商，噪声控制功能会依次尝试部分制造商的模块（`probe.rs`）。每个模块只发送一次不会更改任何内容的读取请求，仅当应答符合该制造商的格式时才继续。
- **从不使用设备名称**，因为用户可以更改名称。

每次连接时，核心都会把 Device ID 写入日志（`vendor::device_id_text`，会标明芯片制造商的 ID），同时记录设备列出了哪些制造商自己的服务（`vendor::makers_by_service`）。开发者模式会在**无线**选项卡的设备卡片上显示 Device ID（`RemoteChip.device_id`），方便用户报告尚未收录的 ID。

表中从 Sony 开始往下的每个模块：

- 只在开发者模式下运行，并且尚未在真实的耳机上试用过
- 使用表格下方介绍的通用编解码器切换机制

这些模块和 Huawei 的模块只针对配置文件中指定的编解码器运行，“自动”时从不运行。

| 厂商 | 运行时机 | 模块的操作 |
|:-------|:----------|:---------------------|
| **Huawei / Honor** | 配置文件请求 LDAC，而耳塞没有列出 LDAC | 打开耳塞的“音质优先”模式并重新连接。如果仍然没有 LDAC，而耳塞原本关闭了该模式，模块会把它关回去 |
| **OPPO** | LHDC V5 串流时（手动选择或由“自动”选择） | 向耳塞请求一次 Hi-Res，并重新连接一次，读取耳塞随后列出的内容。结果与设备的编解码器一起保存（`device_codecs.json`），直到被 `device.forget_codecs` 清除。如果打开 Hi-Res 后没有任何变化，而耳塞原本关闭了 Hi-Res，模块会把它关回去 |
| **vivo / iQOO** | 在 [LE Audio 检查](#le-audio-check)之前，且适配器能够以 LE Audio 串流时。即使 Device ID 标明的是其他制造商，也以 vivo 自己的服务为准（TWS 5 Pro 的 Device ID 标明的是芯片制造商 Bestechnic） | 打开游戏模式，因为耳塞只在该模式下提供 LE Audio。如果检查没有发现 LE Audio，而耳塞原本关闭了游戏模式，模块会把它关回去。如果耳塞在 BlueCaster 中使用 LE Audio，模块会让游戏模式保持打开 |
| **Sony** | 配置文件请求 LDAC，而耳机没有列出 LDAC | 把连接模式设为音质优先并重新连接。耳机可能会为此重启，因此最多尝试 15 秒。如果仍然没有 LDAC，模块会恢复之前的模式 |
| **Nothing / CMF** | 配置文件请求 LDAC 或 LHDC V5，而耳塞没有列出该编解码器 | 把高清编解码器设置改为该编解码器并重新连接。耳塞可能会为此重启，因此最多尝试 15 秒。已知不支持该编解码器的型号不会被更改。如果该编解码器仍未出现，模块会恢复之前的值 |
| **Soundcore** | 配置文件请求 LDAC，而耳塞没有列出 LDAC | 打开耳塞的 LDAC 设置并重新连接，做法与 Sony 模块相同。如果仍然没有 LDAC，模块会把该设置关回去。服务 UUID 的最后几位因型号而异，因此模块只匹配 UUID 的前缀，并打开耳塞的 SDP 记录中列出的 UUID |
| **EarFun** | 配置文件请求 LDAC、aptX、aptX HD 或 aptX Adaptive，而耳塞没有列出该编解码器 | 通过耳塞的串行端口服务读取编解码器设置，并写入能让耳塞提供该编解码器的值（LDAC 或 aptX 系列）。耳塞会为此重启。与 Sony 一样，串流会重新连接；如果该编解码器仍未出现，模块会恢复之前的值。许多设备都有串行端口服务，因此如果设备没有以 EarFun 的格式应答读取请求，模块不会写入任何内容 |
| **Technics** | 配置文件请求 LDAC，而耳塞没有列出 LDAC | 读取耳塞报告的型号，仅对已知的 Technics 型号继续操作。这是因为控制服务属于芯片制造商，其他厂商的耳塞会把同样的命令用于其他用途。随后把连接模式设为支持 LDAC 的模式。多点连接设置只读取：如果允许连接三台设备，模块不会写入任何内容 |
| **Edifier** | 配置文件请求 LDAC，而耳机没有列出 LDAC | 通过 Edifier 自己的服务（或串行端口服务）打开 LDAC 设置，支持 Edifier 的两种数据包格式。此后耳机可能只接受 LDAC，因此如果 LDAC 没有出现，模块会把该设置关回去 |
| **Audio-Technica** | 配置文件请求 LDAC，而耳机没有列出 LDAC | 在采用 Realtek 芯片的型号上，把编解码器偏好设为 LDAC。如果仍然没有 LDAC，模块会恢复之前的偏好。在采用其他芯片的型号上，模块只读取 |
| **UGREEN** | 配置文件请求 LDAC，而耳机没有列出 LDAC | 通过串行端口服务打开 Hi-Res 设置，但前提是先读取到校验和正确的状态。模块把该设置恢复原状时，如果耳机已关闭双设备连接和游戏模式，会重新打开这两项 |
| **Cambridge Audio** | 配置文件请求 LDAC，而耳塞没有列出 LDAC | 先读取耳塞已启用的编解码器列表，再使用 Cambridge Audio 自己的 GAIA 厂商 ID 把 LDAC 加入该列表。绝不移除耳塞原有的编解码器。在这些耳塞上，打开 LDAC 会关闭多点连接；模块不会写入多点连接设置。如果 LDAC 没有出现，模块只会移除 LDAC |
| **FiiO** | 配置文件请求 LDAC、aptX、aptX HD 或 AAC，而接收器没有列出该编解码器 | FiiO Control 会关闭所有未勾选的编解码器，因此模块会把该编解码器加入接收器的编解码器列表。模块绝不移除原有的编解码器；如果该编解码器仍未出现，会恢复之前的列表。模块只更改设备类型已知的接收器，其他接收器只读取 |
| **SoundPEATS** | 配置文件请求 LDAC，而耳塞没有列出 LDAC。没有已知的 ID：仅限**始终** | 通过串行端口服务打开 LDAC 设置，但仅当耳塞报告的固件字符串符合 SoundPEATS 的格式时才执行。多点连接打开时，模块不会写入任何内容 |
| **QCY** | 配置文件请求 LDAC，而耳塞没有列出 LDAC。没有已知的 ID：仅限**始终**。需要使用适配器的 LE 功能（开启 LE Audio 或助听器） | 通过耳塞的 LE 广播查找耳塞（广播中带有耳塞的经典蓝牙地址），并通过 GATT 打开 LDAC 设置 |
| **Moondrop** | 配置文件请求 LDAC，而耳塞没有列出 LDAC。没有已知的 ID：仅限**始终** | 使用厂商应用的编解码器设置打开 LDAC，但仅当耳塞的功能列表中有 Moondrop 的编解码器功能时才执行 |

**开发者 > 流传输 > 厂商**可以设置各模块何时运行（自动、始终、不使用），并提供该厂商自己的选项。

较新的模块不在串流代码中加入自己的代码，而是接入一个通用步骤：一个带有 `CodecSwitch` 的 `Vendor` 条目（更改设置后可用的编解码器、`ask`、`set_back`）。串流代码会使用第一个切换功能支持所选编解码器的制造商模块，向耳机发出请求。如果更改设置后该编解码器仍未出现，或者耳机原本就已设为该编解码器，串流代码会把它记录下来（`device_codecs.json` 中的 `switch_asked`），避免每次连接都向耳机发出请求。标记为 `untested` 的模块只在开发者模式下运行。

#### 经典设备的 LE Audio 检查（`le_gatt_check`） {#le-audio-check}

有些耳塞支持 LE Audio，却不在广播中表明这一点。如果与经典设备配对时 BlueCaster 也获得了 LE 密钥，BlueCaster 会在首次串流开始之前查找 LE Audio：

- BlueCaster 通过 LE 连接设备，并读取 GATT 服务。如果设备列出 PACS 和 ASCS，BlueCaster 会为其添加 LE Audio 端，并与经典端一起保存为同一台设备。
- 结果记录在 `device_codecs.json` 中，因此每次配对只检查一次。如果检查失败，会在之后的连接中重试，总共最多 3 次。

有些制造商的应用可能会隐藏某个编解码器（`vendor::APP_HINTS`）。如果所选的编解码器发生回退，而 Device ID 或制造商自己的服务指向这样的制造商，主页会在该流播放期间提示应检查哪个应用。在其他页面上，编解码器的警告标记会注明该应用。此提示不需要厂商协议，对所有用户都有效。

### 配对（`link_keys`、`win-sys::bt_keys`） {#pairings-link_keys-win-sysbt_keys}

- **链接密钥**保存在 `link_keys.txt` 中。
- **从 Windows 导入**：添加设备时，核心可以导入 Windows 蓝牙堆栈为 BlueCaster 当前所用适配器保存的密钥。
  - 由 `bluecaster-driver.exe windows-keys` 读取（一次 UAC 提示）。
  - BlueCaster 已有的密钥会保留。
  - 导入的音频设备以 Windows 中的名称保存。
- **开发者模式**会显示设备的链接密钥及其列出的 SDP 服务。

#### 密钥文件加密 {#key-file-encryption}

- `pairing\` 中的密钥文件（链接密钥、LE 绑定信息、协调集、从 Windows 接管的 LE 密钥、被替换的 Windows 密钥）使用 DPAPI 按 Windows 用户加密（`win-sys::dpapi`）。
- 其他用户无法读取这些文件，复制到其他电脑上也无法读取。
- 旧版本的明文文件会被读取并以加密形式重写。
- 在 Linux 和 macOS 上，BlueCaster 使用保存在桌面密钥环或 macOS 钥匙串中的密钥加密这些文件（`os-host::secret_store`）。如果 Linux 系统没有密钥环，这些文件会保持明文，但只有该用户可以读取。
- 无法解密的文件保留为 `<name>.undecryptable`，其设备需要重新配对。
- BTstack 的 LE TLV 由 BlueCaster 自己保存（`bt-store` 的 `TlvFile`，内容与 `btstack_tlv_windows` 写入的相同）。
- 恢复时由管理员权限的辅助程序读取的 `keys_for_windows.json` 仍为明文，因为辅助程序可能以另一位管理员身份运行。辅助程序结束后即删除该文件。

### 音频编码器 {#audio-encoders}

| 编码器 | 库 | 比特率 | 特性 |
|---------|---------|---------|----------|
| LHDC V5 | lhdcv5-enc（AOSP 编码器的 C 语言移植版） | 400/500/900/1000 kbps（低/中/中高/高），不超过接收端列出的最大值，ABR 160–400 kbps | 16/24-bit，5 ms 帧，2 字节媒体负载标头，RTP 标头；接收端列出时支持低延迟（每 10 ms 而非 20 ms 编码一次；ABR 关闭时，另加下文的队列保护） |
| LDAC | libldac (AOSP) | 330/660/990 kbps | 高/中/低（HQ/SQ/MQ）模式，ABR |
| aptX Adaptive | aptx-adaptive（AKS-Logic/aptx-adaptive-linux 的纯 Rust 编码器，MIT） | 高 427 kbps，低延迟 265 kbps（R2 接收端：270）；ABR 降至 364/318（R2：270/204） | 48 kHz 立体声（如果选择了 96 kHz，且 R2 接收端列出 96 kHz，则在高音质下使用 96 kHz：646/340/255 kbps），24-bit；每个媒体数据包一个编解码器数据包，位于 BlueCaster 自己的 RTP 标头之后；高音质下支持 ABR；“自动”将它排在 LHDC V5 和 LDAC 之后 |
| Opus | libopus 1.6.1 | 256 kbps（立体声；单声道减半） | Android 的 A2DP Opus：48 kHz，20 ms 帧（接收端只支持 10 ms 时为 10 ms），以媒体负载为上限的受约束 VBR，每个数据包一帧，1 字节媒体负载标头，RTP 标头 |
| SSC | ssc-enc（开源的 SSC 编码器，基于 libopus 1.1 的 CELT） | 192 kbps（96 kHz：584）；ABR 降至 128/88（96 kHz：291/152）；接收端没有无限制标志时最高 128 | Samsung Scalable / Seamless Codec：44.1/48 kHz 16-bit、48 kHz 24-bit、96 kHz 24-bit，立体声；每帧 864 个采样，带 4 字节标头，标头标明比特率；每个数据包一帧（291 和 152 kbps 时为两帧），无媒体负载标头，RTP 标头（时间戳按数据包计数） |
| aptX HD | libopenaptx | 529/576 kbps | 24-bit 输入，固定比特率，RTP 标头 |
| aptX | libopenaptx | 352/384 kbps（44.1/48 kHz） | 16-bit 立体声，无 RTP 标头 |
| aptX LL | libopenaptx | 352/384 kbps | 约 32 ms 延迟，无 RTP 标头，数据包 ≤ 约 7.5 ms |
| AAC | fdk-aac | 最高 256 kbps（不超过接收端列出的比特率） | AAC-LC，LATM 传输 |
| SBC XQ | 同一 SBC 编码器 | 约 385/505/552 kbps | 双声道（Dual Channel），44.1 / 48 kHz 下 bitpool 为 47 / 43（高）；仅当接收端的 SBC 允许双声道且 bitpool 至少为 29 时使用（bitpool 随后与 PipeWire 一样限制在接收端的最大值）；与 SBC 共用流端点、媒体负载标头和 RTP 标头 |
| SBC | Bluedroid 编码器的 Rust 移植版 | 最高约 345 kbps | A2DP 必备的基础编解码器；与 C 编码器逐位一致（已在所有配置下测试） |
| FastStream | 同一 SBC 编码器 | 198/216 kbps（44.1/48 kHz） | CSR 厂商编解码器，仅音乐方向（无语音回传）：SBC 联合立体声、bitpool 29，帧填充到 72 字节，每个数据包 3 帧，无媒体负载标头也无 RTP 标头（与 PipeWire 相同）；“自动”从不选择 |
| LC3 | liblc3 | 每声道 32–124 kbps | LE Audio：16/24/32/48 kHz，16-bit，7.5 或 10 ms 帧，每声道一帧，通过等时通道发送，无 RTP 标头 |
| LC3 LL | 同一 LC3 编码器 | 每声道 64–124 kbps | 32/48 kHz 的低延迟预设：耳机支持 GMAP 时使用 GMAP 的预设，否则使用 BAP 的预设 |
| 游戏模式 | le-game-codec | 立体声 328 kbps，或每只耳塞 138 kbps | LE Audio，48 kHz：5 ms 立体声帧，或每只耳塞 6.25 ms 帧；仅限开发者模式，“自动”从不选择 |

#### LHDC V5 队列保护 {#lhdc-v5-queue-guard}

在低延迟开启、ABR 关闭时生效。

- **开始**：编码器从 500 kbps 开始，在第一次降低之前，每平稳 10 秒就将比特率升高一级。
- **降低**：当发送队列在一秒内平均有 12 个或更多数据包时，编码器将比特率降低一级（1000、900、再到 500 kbps），两次之间至少间隔 2 s。
- **升高**：降低之后，编码器会等到平稳 20 秒后，再将比特率升高一级。
- **退避**：如果升高后未能保持 30 s，等待时间加倍，最长 10 分钟。如果升高后能够保持，等待时间就恢复为 20 s。

#### LHDC V5 ABR {#lhdc-v5-abr}

- **档位**：采用 Android 的档位，160 到 400 kbps（96 和 192 kHz 下为 256 到 400）。
- **降低**：与 Android 相同。每发送 4 个数据包，如果平均发送队列大于 0，比特率就降到最低档位。
- **串流开始时**：在串流的前 3 s 内，只有当队列平均有 4 个或更多数据包时，比特率才会降低。
- **回升**：采用 BlueCaster 自己的方式。Android 每个档位等待 3000 个数据包（约一分钟）。BlueCaster 在队列持续为空 5 s 后升高一个档位。
- **重试**：曾出现队列积压的档位，会在与 SBC 相同的等待时间后重试：10 s，该档位每次再出现停滞就加倍，最长 2 分钟。

#### 扩展 ABR {#extended-abr}

开发者模式，`abr_extended`。

- **LHDC V5**：
  - 在 400 kbps 以上按编码器的比特率增加档位（480 / 500、900、1000 kbps），上限为接收端的最大值和 MTU。
  - ABR 仍从 400 kbps 开始。
  - 在 400 kbps 以上，如果队列在一秒内平均有 12 个或更多数据包，就降低一个档位，下一次降低至少等待 1 s。
  - 在 400 kbps 以上，回升时最多容许队列中有 3 个数据包。
  - 在这些比特率下，较短的突发属于正常现象，不算作停滞。
  - 在 400 kbps 及以下，仍沿用 Android 降到最低档位的做法。
- **LDAC**：保留 libldac 的 ABR，并增加自己的回升方式。
  - 队列每保持清空一秒，就沿档位（MQ、396、492 kbps、SQ、HQ）升高一级。
  - 以与 SBC 相同的方式记住停滞。

#### 编码器接口 {#encoder-interface}

- 所有编码器都实现了 `codec::Encoder` trait。编码器声明 PCM 格式以及每次调用消耗的帧数，并返回编解码器帧。如需添加编解码器，请参阅[开发者笔记](../codec-dev)。
- libopenaptx 要求输入为每组 4 个立体声采样、打包为 24 位小端序的 PCM。
  - aptX 封装会将 16 位或 32 位采样转换为该格式。
  - 单声道输入会复制到两个声道。

## 厂商编解码器信息元素 {#vendor-codec-information-elements}

非标准编解码器在 AVDTP 中注册为 Vendor Specific：

| 编解码器 | Vendor ID | Codec ID |
|-------|-----------|----------|
| LHDC V5 | Savitech (0x0000053A) | 0x4C35 |
| LDAC | Sony (0x0000012D) | 0x00AA |
| aptX Adaptive | Qualcomm (0x000000D7) | 0x00AD |
| Opus | Google (0x000000E0) | 0x0001 |
| aptX HD | Qualcomm (0x000000D7) | 0x0024 |
| aptX | APT (0x0000004F) | 0x0001 |
| aptX Low Latency | CSR (0x0000000A) 或 Qualcomm (0x000000D7) | 0x0002 |
| FastStream | CSR (0x0000000A) | 0x0001 |
| Opus 05 | The Linux Foundation (0x000005F1, PipeWire) | 0x1005 |
| SSC | Samsung (0x00000075) | 0x0103 |

AAC 和 SBC 使用 A2DP 规范中定义的标准 A2DP 编解码器 ID。

### 元素大小与布局 {#element-sizes-and-layout}

编解码器信息元素的大小（包括 6 字节的 vendor/codec ID）：

- **aptX**：7 字节（第 6 字节 = 采样率 / 声道模式）
- **aptX HD**：11 字节（第 6 字节同 aptX，另加 4 个保留字节）；必须为立体声
- **aptX LL**：8 字节；当接收端设置了扩展（“new caps”）标志时为 17 字节。
  - BlueCaster 只注册一个 aptX LL 端点，并以接收端所用的 vendor ID 配置流。
- **LHDC V5**：11 字节（Android `a2dp_vendor_lhdcv5_constants.h`）。仅支持立体声。
  - 第 6 字节：采样率（0x20 44.1k、0x10 48k、0x04 96k、0x01 192k）
  - 第 7 字节：位深度（0x04 16-bit、0x02 24-bit）以及接收端的最小/最大比特率限制
  - 第 8 字节：编解码器子版本（0x01 = V5 ver.1）和 0x10 = 5 ms 帧
  - 第 9-10 字节：可选功能（低延迟、无损、JAS、AR、META）
  - 当 LHDC V5 设置中开启了低延迟且接收端列出该功能时，BlueCaster 会请求低延迟（第 9 字节，0x40）。其他功能 BlueCaster 均不提供。
  - 与 Android 一样，接收端的比特率限制会在配置中回传并应用到编码器。
  - 媒体数据包带有 2 字节的负载标头：帧数 << 2（延迟位为 0）以及序列号。
- **FastStream**：8 字节（PipeWire `a2dp_faststream_t`）。
  - 第 6 字节：方向（0x01 sink = 音乐，0x02 source = 语音）
  - 第 7 字节：低 4 位为接收方向的采样率（0x2 44.1k、0x1 48k），高 4 位为发送方向的采样率（0x2 16k）
  - BlueCaster 只提供并配置音乐方向。
- **Opus**：7 字节（Android `a2dp_vendor_opus_constants.h`）。
  - 第 6 字节：位 2..0 为声道模式（0x01 单声道、0x02 立体声、0x04 双单声道），位 4..3 为帧长（0x08 10 ms、0x10 20 ms），位 7 为 48 kHz
  - BlueCaster 提供单声道和立体声、10 ms 和 20 ms，并配置为 20 ms 立体声（仅当输入为单声道且接收端支持单声道时才使用单声道）。
  - 媒体数据包在 1 字节的负载标头（低 4 位为帧数 1）之后携带一个 Opus 数据包。
- **aptX Adaptive**：40 字节。
  - BTstack 的能力事件会把接收端的编解码器信息截断为 30 字节，但其中仍包含 BlueCaster 用到的全部内容。
  - SET_CONFIGURATION：48 kHz，源类型 2（主机编码器：由接收端自行控制播放时序），立体声。
  - R1 接收端会收到它自己的目标延迟字节，其中 LL0 提高到至少 80 ms，HQ 延迟为 0 时改为 200 ms。
  - R2 接收端会收到源端自己的 R2 块。

### RTP 标头 {#rtp-header}

**有无 RTP**：

| RTP 标头 | 编解码器 |
|:-----------|:-------|
| 12 字节的 RTP 标头 | LDAC、aptX HD、AAC、SBC、SBC XQ、LHDC V5、Opus |
| **不带** RTP 标头（与 Android 和 PipeWire 相同），因此整个 L2CAP MTU 都可用于 aptX 帧 | aptX、aptX LL、FastStream |
| BlueCaster 自己的 12 字节 RTP 标头（BTstack 不添加） | aptX Adaptive |

**aptX Adaptive** 在 BlueCaster 自己的 RTP 标头之后，每个媒体数据包发送一个编解码器数据包：

- 负载类型 96
- 序列号每个数据包 +1
- 时间戳 = 数据包中每声道的采样数（不是时钟）
- SSRC = 接收端的延迟模式（0x000000A3 HQ、0x000000A1 LL）
- 负载按 16 位字进行字节交换。
- HQ 数据包为 656 字节（12 ms），LL 数据包为 348 字节（10 ms）。

## 设置与文件 {#settings-and-files}

所有内容都保存在设置文件夹中：Windows 上是 `%APPDATA%\BlueCaster`，Linux 上是 `~/.config/bluecaster`（或 `$XDG_CONFIG_HOME/bluecaster`），macOS 上是 `~/Library/Application Support/BlueCaster`。可以用环境变量 `BLUECASTER_CONFIG_DIR` 指定其他文件夹。

| 路径 | 内容 |
|:-----|:---------|
| `settings.json` | 应用设置，带有 `schema_version`；未知的键会被保留 |
| `ui-state.json` | 在多次启动之间保留的窗口状态：用**稍后**推迟的更新、**仅显示支持的编解码器**的选择，以及已关闭的通知 |
| `profiles.json` | 配置文件 |
| `eq_presets.json` | 已保存的均衡器预设，所有设备共用 |
| `devices\devices.txt` | 已知设备 |
| `devices\le_audio_devices.txt` | LE Audio：设备列表中的 LE Audio 条目 |
| `devices\play_record.json` | 每个设备使用各编解码器和适配器型号无故障播放的时长，用于决定是否请你提交设备报告；仅保存在电脑上 |
| `devices\le_audio_sets.txt` | LE Audio：已保存设备的协调集（仅成员地址；一对耳机算作一个设备） |
| `devices\device_codecs.json` | 每台经典设备上次连接时提供的内容（以及是否已向 OPPO 耳塞请求过 Hi-Res、是否已检查过设备的 LE Audio，以及更改制造商的设置后仍未出现的编解码器） |
| `pairing\link_keys.txt` | 链接密钥：与 v1 或 2.0.x 配对过的耳机无需重新配对即可再次连接 |
| `pairing\le_audio_bonds.tlv`、`pairing\le_audio_csip.txt` | LE Audio：LE 绑定信息（含 GATT 服务器持久保存的 CCC 值）以及协调集 |
| `pairing\windows_le_keys.txt`、`pairing\replaced_windows_keys.json` | 从 Windows 接管的 LE 密钥（保留到某个协议栈将其加入为止）；**恢复原始驱动程序**替换掉的 Windows 密钥 |
| `adapters\adapter_caps.json` | 堆栈对每个适配器所了解的信息（是否支持 LE Audio、地址、HCI 版本、Windows 中的名称，在 Linux 和 macOS 上还有 USB 序列号） |
| `adapters\driver\<instance id>.json` | 每个被 BlueCaster 更改过驱动程序的适配器之前的驱动程序 |
| `firmware\` | 固件文件（`*.bin`、`*.hcd`、`ibt-*`；Intel 的固件也位于 `firmware\intel\`，与 linux-firmware 的布局相同）；早期版本散放在设置文件夹中的文件会被移到这里 |
| `logs\<YYYY-MM-DD>\core.log`、`ui.log`、`driver.log` | 核心、窗口和驱动程序辅助程序的日志，每天一个文件夹（UTC）；内容未做遮盖 |
| `hci_<date>_<time>.pklg` | 你自己开始的 HCI 捕获（诊断）。诊断包只包含经过遮盖的捕获：不含音频、地址、名称、密钥以及键盘和鼠标输入 |
| `logs\hci\*.pklg` | HCI 捕获：飞行记录器在串流失败或连接断开时写入的捕获（保留最新的 10 个） |
| `logs\probe\` | 芯片探测和芯片脚本的报告（最新的 10 个） |
| `logs\crash\` | 崩溃报告：每次崩溃一个文本文件，在 Windows 上还有一个小型转储（`*.dmp`）（每个程序最新的 5 个） |
| `logs\bundles\*.zip` | 诊断包（最新的 3 个） |
| `backup\v1\` | v1 设置的副本，在 v2 首次启动时创建一次 |
| `backup\v2\` | 2.0.x 设置和配对的副本，在 3.0.0 首次启动时创建一次 |
| `backup\profiles-before-codecs.json` | **编解码器**页面将一台设备的多个配置文件合并为一个之前的 `profiles.json`（只写入一次） |

### 其他文件夹 {#other-folders}

- **程序文件夹**：`%LOCALAPPDATA%\BlueCaster\`。其中包含三个程序、卸载程序和 `licenses\`（`licenses\README.txt`、`licenses\bluecaster\LICENSE...`、`licenses\third-party\...`）。
- **固件下载缓存**：`%TEMP%\bluecaster-cache`。

### 从早期版本升级 {#upgrading-from-earlier-versions}

- v1 和 2.0.x 的文件保持原有格式。
- 2.0.x 使用 `%APPDATA%\A2DPWB`。3.0.0 首次启动时会重命名该文件夹，并把文件整理到上述文件夹中。

## 构建系统 {#build-system}

- 程序由 **Cargo** 构建，不需要 CMake。
  - 每个 `-sys` crate 在 `build.rs` 中用 MSVC 从 `extern/` 中的 git 子模块编译其 C 库。
  - 只有开发者工具 `tools/a2dp_decode` 使用 CMake 构建。
- 供第三方工具使用的 **TypeScript 类型**：`cargo test -p ipc export_bindings` 会根据 Rust 类型生成 IPC 协议的 TypeScript 类型，输出到 `crates/platform/ipc/bindings`。
- **语言文件**（`app/lang/*.json`）：窗口和核心的托盘菜单都使用这些文件。
- **发布**：`installer/build-release.ps1` 生成安装程序（Inno Setup，`installer/BlueCaster.iss`）、便携版 zip、符号 zip 和更新程序清单。在 macOS 上，`packaging/macos/build-bundle.sh` 生成应用程序包和 `.dmg`。在 Linux 上，`packaging/linux/build-deb.sh` 生成两个 Debian 软件包：`bluecaster-core` 包含核心及其辅助程序，`bluecaster` 包含窗口。没有桌面环境的计算机只需要 `bluecaster-core`。请参阅[构建](building)。

## 重要注意事项 {#important-considerations}

- **适配器兼容性**：Realtek（测试最充分）、CSR、Intel、Broadcom、MediaTek 等（[已验证的硬件](hardware)）。
  - Realtek 适配器需要在启动时上传固件，处于 bootloader 模式的 Intel 适配器也是如此。
  - 某些适配器的固件会限制可达到的比特率。
  - USB 蓝牙 5.0+ 适配器通常能很好地支持 LDAC。
- **建议使用第二个适配器**：内置蓝牙留给 Windows 使用，BlueCaster 使用专用的 USB 适配器。
- **自动选择编解码器的优先级**（按音质，issue #86）：LHDC V5 > LDAC > aptX Adaptive > Opus > aptX HD > aptX > aptX LL > AAC > SBC XQ > SBC。
  - FastStream、Opus 05 和 SSC 仅在明确选择时使用。
