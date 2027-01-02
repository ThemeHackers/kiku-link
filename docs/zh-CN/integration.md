---
title: 集成（IPC）
layout: default
parent: 首页
nav_order: 2.7
---

# 集成（IPC）
{: .no_toc }

第三方工具可以与 BlueCaster 核心通信，用来：

- 显示串流状态
- 启动和停止配置文件
- 设置音量
- 通过 BlueCaster 的蓝牙链路访问耳机自己的服务

实现了这些功能的工具列在[配合使用的工具](works-with)页面上。

{: .warning }
> 协议在不同版本之间仍可能变化。一切以 [`crates/platform/ipc/src/protocol.rs`](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/crates/platform/ipc/src/protocol.rs) 以及由它生成、位于 [`crates/platform/ipc/bindings`](https://github.com/SeiyaFunaokaJP/BlueCaster/tree/main/crates/platform/ipc/bindings) 的 TypeScript 类型为准。

## 目录
{: .no_toc .text-delta }

1. TOC
{:toc}

## 连接 {#connecting}

只要 BlueCaster 在运行，核心（`bluecaster-core.exe`）就在运行，无论窗口是否打开。在 Windows 上，核心在运行它的用户专属的命名管道上监听。在 Linux 和 macOS 上，核心改为在 [Unix 域套接字](#socket)上监听。

管道的名称为：

```
\\.\pipe\bluecaster-<user SID>
```

- `<user SID>` 是已登录用户的 SID 字符串（`S-1-5-21-...`），例如可以通过 `whoami /user` 获得。
- 每个用户都有自己的核心和管道。管道的 DACL 只允许该用户访问，远程客户端会被拒绝。
- 管道为字节模式。
- 可以同时连接多个客户端（BlueCaster 窗口就是其中之一）。
- 要检查核心是否在运行，请查找管道，而不是核心的互斥体。管道不存在就说明核心没有运行。
- 以 `BLUECASTER_INSTANCE=<name>` 启动的开发版本改为在 `\\.\pipe\bluecaster-<SID>-<name>` 上监听，以便与已安装的版本并行运行。

{: .note }
在 2.0.x 及更早版本中，管道名为 `\\.\pipe\a2dpwb-<user SID>`。BlueCaster 3.0.0 **同时**提供这两个名称，并在 3.0.0 之后至少 6 个月内继续提供旧名称。客户端应先尝试 `bluecaster-<user SID>`，失败时再回退到旧名称。协议版本仍为 1。

### Linux 和 macOS 上的套接字 {#socket}

对 Linux 和 macOS 的支持是实验性的。使用 `bluecaster-core` 启动核心，使用 `bluecaster-core --quit` 停止核心。核心在 Unix 域流套接字上监听：

| 系统 | 路径 |
|:-------|:-----|
| Linux | `$XDG_RUNTIME_DIR/bluecaster/core.sock` |
| 未设置 `XDG_RUNTIME_DIR` 的 Linux | `<settings folder>/run/core.sock` |
| macOS | `<settings folder>/run/core.sock` |

- 设置文件夹（`<settings folder>`）在 Linux 上是 `~/.config/bluecaster`（或 `$XDG_CONFIG_HOME/bluecaster`），在 macOS 上是 `~/Library/Application Support/BlueCaster`。`BLUECASTER_CONFIG_DIR` 优先于这两个位置。
- 帧、握手和请求与 Windows 上相同。请求仅限 Windows 的功能时会返回错误。
- 只有以同一用户身份运行的程序才能连接。文件夹的权限为 `0700`，套接字的权限为 `0600`。核心还会检查每个客户端的用户 ID。
- 要检查核心是否在运行，请连接套接字。核心崩溃后可能会留下套接字文件，因此仅凭文件存在并不能说明核心正在运行。
- 以 `BLUECASTER_INSTANCE=<name>` 启动的核心在同一文件夹中的 `core-<name>.sock` 上监听。

### 服务管道 {#the-service-pipe}

BlueCaster 服务是开发者模式中的一个原型功能，让用户可以在登录屏幕上使用蓝牙键盘和鼠标。在安装了该服务的电脑上，核心以 Windows 服务的形式运行。此时不存在每个用户专属的管道，核心改为提供一个所有用户共用的管道：

```
\\.\pipe\bluecaster-service
```

#### 查找并打开管道 {#finding-and-opening-the-pipe}

- 请先尝试 `bluecaster-<user SID>`，再尝试 `bluecaster-service`。
- 服务不提供旧名称的管道。
- 两个管道上的帧、握手和请求完全相同。
- 打开管道时只请求 `GENERIC_READ | FILE_WRITE_DATA`。如需更改管道模式，请加上 `FILE_WRITE_ATTRIBUTES`。

{: .warning }
服务管道会拒绝请求 `GENERIC_WRITE` 的客户端，因为该访问权限包含创建管道新实例的权限（`FILE_CREATE_PIPE_INSTANCE`）。Python 的 `open(..., "r+b")` 会请求 `GENERIC_WRITE`，因此请改用 `CreateFileW`（例如通过 `ctypes`）。

#### 确认服务器 {#checking-the-server}

要确认服务器确实是 BlueCaster，请比较管道服务器的进程 ID（`GetNamedPipeServerProcessId`）和 `BlueCaster` 服务的进程 ID（`QueryServiceStatusEx`）。服务停止期间，其他程序可能会创建同名管道。

#### 行为不同的请求 {#requests-that-behave-differently}

| 错误 | 何时返回 | 处理方法 |
|:--|:--|:--|
| `ipc.needs_admin` | 更改整台电脑的请求，例如开发者模式、适配器驱动程序以及添加键盘和鼠标。工具无法授予管理员批准 | 请让用户在 BlueCaster 窗口中进行更改，由窗口向 Windows 请求批准 |
| `ipc.not_in_service` | 核心以服务形式运行时的部分请求。`app.quit` 就是其中之一，因为服务必须持续运行，键盘和鼠标才能使用 | 请改用 `app.close`。`app.close` 会停止串流，并关闭 BlueCaster 窗口和托盘图标 |

### 帧 {#frames}

两个方向上的每条消息都是一帧：

1. JSON 的长度，**u32 小端序**
2. JSON（UTF-8）

超过 4 MiB 的帧会被拒绝。

### 握手 {#handshake}

1. 客户端在连接后 5 秒内发送 `hello`：
   ```json
   {"type": "hello", "protocol": 1, "client": "mytool/1.2.0"}
   ```
   `client` 可以是你自选的任意名称和版本，名称会出现在核心的日志中。
2. 核心以 `welcome` 应答，或以 `reject` 应答并关闭管道（协议版本不符，或没有 hello）：
   ```json
   {"type": "welcome", "protocol": 1, "server": "bluecaster-core/3.1.9", "features": ["rfcomm", "media_button", "tool_controls", ...]}
   {"type": "reject", "reason": "protocol 2 not supported (core speaks 1)"}
   ```
3. 核心准备就绪后，先发送包含全部状态的 `snapshot`，之后发送各个 `event`。如果核心刚刚启动，这可能需要几秒钟。请在收到 `snapshot` 后再发送请求。

协议版本必须完全一致。向后兼容的新增内容则在 `features` 中公布（请参阅[兼容性](#compatibility)）。

```mermaid
sequenceDiagram
    participant C as 客户端
    participant B as bluecaster-core
    C->>B: hello (protocol 1)
    alt 协议一致
        B-->>C: welcome (features)
        B-->>C: snapshot (全部状态，rev)
        loop 连接期间（顺序不定）
            B-->>C: event (rev + 1)
            C->>B: request (id)
            B-->>C: response (相同 id)
        end
        B-->>C: bye (核心关闭时)
    else 协议不一致，或 5 秒内没有 hello
        B-->>C: reject, 关闭管道
    end
```

## 状态与事件 {#state-and-events}

```json
{"type": "snapshot", "rev": 41, "state": {"adapter": {...}, "devices": [...], "stream": {...}, "profiles": [...], "active_profile": "WH-1000XM5", "settings": {...}, ...}}
{"type": "event", "rev": 42, "event": {"kind": "stream", "value": {"state": "streaming", "profile": "WH-1000XM5", "info": {"codec": "ldac", "bitrate_kbps": 990, ...}, "volume": 80, ...}}}
```

客户端无需维护自己的状态。只要保存最后一个快照，并把每个事件应用到快照上即可。每个状态事件都会**整体替换快照中的一个部分**：

| 事件 `kind` | 替换 |
|:--|:--|
| `adapter` | `adapter` |
| `devices` | `devices` |
| `scanning`、`le_scanning` | `scanning`、`le_scanning` |
| `stream` | `stream`（状态、消息、配置文件、编解码器信息、音量、电量） |
| `profiles` | `profiles` 和 `active_profile` |
| `settings` | `settings` |
| `update` | `update` |
| `capture` | `capture` |
| `hid_check` | `hid_checks` 和 `hid_rolled_back` |
| `v1_running`、`verbose`、`crashes`、`works_report`、`hotkeys_failed`、`tray`、`tray_menu`、`audio_endpoints`、`outputs`、`outputs_channel`、`sink`、`le_sink`、`pc_link`、`gaia`、`rate_test`、`hid_devices`、`hid_candidates`、`hid_passkey`、`hid_health` | 同名的字段 |

- `stream.state` 是 `idle`、`connecting`、`streaming`、`reconnecting`、`error` 之一。
- `stream.message` 以[消息键](#errors-and-messages)说明原因。
- 每个客户端无需订阅即可收到状态事件。
- 只有在状态发生变化时才会发送事件，因此连接可能长时间收不到任何消息。

### 正在使用的适配器 {#the-active-adapter}

`adapter.active` 是 BlueCaster 正在使用的 USB 适配器。没有打开任何适配器时（第一次扫描或连接之前，以及蓝牙重新启动期间），该字段为 `null`。

```json
"active": {"display_name": "RTL8761BU (0x2357:0x0604)", "windows_name": "TP-Link UB500 Adapter", "vid": 9047, "pid": 1540, "vendor": "Realtek", "chip": "RTL8761BU", "bt_version": "5.1"}
```

- `vid` 和 `pid` 是数字。
- `windows_name`、`chip` 和 `bt_version` 可能为 `null`。
- 只有 Realtek 适配器才能获知 `chip`。

### 编解码器目录 {#codec-catalogue}

`codec_catalogue` 列出核心的编解码器，BlueCaster 中的每张编解码器卡片对应一项。核心运行期间该列表不会变化，因此没有对应的事件。旧版核心不会发送此字段。

```json
{"id": "lhdcv5", "codec": "lhdcv5", "name": "LHDC V5", "built_in": true, "developer": false, "auto": true, "qualities": [{"id": "hq", "kbps": "1000", ...}, ...], "abr": true, "rates": [0, 44100, 48000, 96000, 192000], "depths": [0, 16, 24], "options": [{"key": "lhdcv5_low_latency", "kind": "bool"}], ...}
```

- `id` 是卡片在配置文件的 `codec_settings` 和 `codec_order` 中使用的键。
- `codec` 是配置文件的 `codec` 应使用的值。只有 aptX Adaptive 的低延迟模式 `aptxadll` 与 `id` 不同（`codec` 为 `aptxad`，配置文件的 `quality` 为 `ll`）。
- 如果此构建无法传输某个编解码器，其 `built_in` 为 `false`。`developer` 表示该编解码器需要开发者模式。
- 在 `rates` 和 `depths` 中，`0` 表示自动。
- `options` 列出编解码器自身的设置。这些键用于配置文件及其 `codec_settings` 的各项。

### 修订号 {#revisions}

- 每个状态事件都带有下一个修订号（`rev` + 1）。
- 出现跳号说明丢失了事件：请发送 `state.snapshot` 获取新快照。
- 如果客户端读取太慢，核心也会主动向其发送新的 `snapshot`。
- 非状态事件（`link`、`log`、`receiver`、`rfcomm_data`、`rfcomm_closed`、`gatt_notification`、`gatt_closed`、`media_button`、`notification`、`ui_close`）带有当前修订号，不会使其递增。

核心关闭时会发送事件 `bye` 并关闭管道。

`ui_close` 要求 BlueCaster 窗口关闭，而核心继续以服务形式运行。工具可以忽略此事件。

`notification` 带有一条消息，由 BlueCaster 窗口显示为 macOS 通知。工具可以忽略此事件。

## 请求 {#requests}

```json
{"type": "request", "id": 7, "method": "stream.start", "params": {"profile": "WH-1000XM5"}}
{"type": "response", "id": 7, "result": null, "error": null}
```

- `id` 是客户端任选的数字，响应中会原样带回。
- 请求是并发执行的，因此响应的顺序可能与请求不同。
- 没有参数的方法省略 `params`。
- 更改状态的请求会在更改完成后应答。该更改也会以事件形式送达。
- 客户端应根据事件而不是响应来显示状态。

### 错误与消息 {#errors-and-messages}

```json
{"type": "response", "id": 8, "result": null, "error": {"code": "rfcomm.not_connected", "message": {"key": "ipc.error.rfcomm_not_connected", "args": []}}}
```

- `code` 供程序使用（`adapter.driver_missing`、`app.streaming` 等）。
- `message` 是 BlueCaster 语言文件（[`app/lang`](https://github.com/SeiyaFunaokaJP/BlueCaster/tree/main/app/lang)）中的翻译键，附带 printf 风格的参数，与状态中的状态文本相同。
- 工具可以在语言文件中查找该键，也可以根据 `code` 显示自己的文本。

### 方法 {#methods}

供工具使用的方法：

| 方法 | 参数 | 结果 |
|:--|:--|:--|
| `state.snapshot` | -- | `Snapshot` |
| `stream.start` | `profile` | `null`；会先停止正在运行的串流 |
| `stream.stop` | -- | `null` |
| `stream.set_volume` | `volume`（AVRCP 绝对音量 0-127） | `null` |
| `stream.volume_step` | `delta`（-127 到 127） | 新的音量；见[快捷控制](#quick-controls) |
| `profile.set_active` | `name` | `null` |
| `profile.set_headset_mic` | `name`（可选）、`mode`（`off`、`auto`、`on`） | `null`；见[快捷控制](#quick-controls) |
| `profile.set_mic_muted` | `name`（可选）、`muted`（bool） | `null`；见[快捷控制](#quick-controls) |
| `profile.set_media_eq` | `name`（可选）、`enabled`（bool） | `null`；见[快捷控制](#quick-controls) |
| `device.scan` | `seconds`（3-600） | `Device[]`，也作为 `devices` 事件发送 |
| `device.scan_stop` | -- | `null`；随后正在运行的 `device.scan` 返回 |
| `audio.devices` | -- | `AudioDevice[]`（捕获源） |
| `diag.subscribe` | `logs`（级别或 `null`）、`link`（bool）、`receiver`（bool，可选） | `null`；为此连接启动或停止 `log` / `link` / `receiver` 事件 |
| `diag.info` | `{"mask": bool}`（可选） | `DiagInfo`（“复制诊断信息”的文本） |
| `rfcomm.open`、`rfcomm.send`、`rfcomm.close` | 请参阅 [RFCOMM 直通](#rfcomm-passthrough) | |
| `gatt.devices`、`gatt.open`、`gatt.read`、`gatt.write`、`gatt.subscribe`、`gatt.close` | 请参阅 [GATT 直通](#gatt-passthrough) | |

{: .note }
每次调用 `diag.subscribe` 时，请同时传入 `logs` 和 `link`。每次调用都会同时设置两者，因此省略 `logs` 会关闭日志事件。

只更改一项设置时，请使用[快捷控制](#quick-controls)，而不是 `profile.save` 或 `settings.set`。

#### 谨慎使用 {#use-with-care}

以下方法供 BlueCaster 窗口使用，工具使用时需谨慎：

- `profile.save` / `profile.delete`
- `settings.set`：替换**全部**设置。请发送包含你的更改的最新 `settings`，切勿只发送部分对象。
- `device.forget` / `device.rename`
- `adapter.*`：
  - `adapter.assign_winusb`、`adapter.assign`、`adapter.restore_driver` 和 `adapter.repair` 会显示 UAC 提示。
  - 开发者模式的芯片工具 `adapter.probe` 和 `adapter.run_script` 会停止蓝牙堆栈。
- `app.quit`

#### 仅供窗口使用的方法 {#window-only-methods}

上面没有列出的方法都服务于窗口自己的页面，可能随时更改，恕不另行通知。例如：

- 其他 `stream.*` 和 `settings.*` 方法
- 其他 `device.*` 方法（`device.import_windows_pairings` 会显示 UAC 提示）
- 其他 `audio.*`、`diag.*` 和 `app.*` 方法
- `auracast.*`、`outputs.*`、`measure.*`、`hid.*` 和 `receiver.*`

完整的方法列表（含参数和结果）见 `protocol.rs` 中的 `Method` 枚举。

## RFCOMM 直通 {#rfcomm-passthrough}

当 `welcome.features` 包含 `"rfcomm"` 时可用（2.0.2-beta.10 及更高版本）。工具可以借此通过 BlueCaster 现有的链路访问耳机自己的 RFCOMM 服务（厂商控制应用：电量、噪声控制、均衡器）。通过 BlueCaster 连接的耳机，Windows 本身是看不到的。

```mermaid
sequenceDiagram
    participant C as 客户端
    participant B as bluecaster-core
    participant H as 耳机
    C->>B: rfcomm.open (address, uuid)
    B->>H: 打开 RFCOMM 信道
    B-->>C: channel_id, mtu
    loop 信道打开期间
        C->>B: rfcomm.send (channel_id, data)
        B->>H: 数据（每帧最多 mtu）
        H-->>B: 数据
        B-->>C: rfcomm_data (channel_id, data)
    end
    C->>B: rfcomm.close (channel_id)
```

### 打开信道 {#opening-a-channel}

`rfcomm.open {address, uuid}` → `{channel_id, mtu}`

- `address` 必须是正在串流的设备。核心绝不会为此建立连接或配对（而是返回 `rfcomm.not_connected`）。
- `uuid` 是完整的 128 位 UUID，或基于蓝牙基础 UUID 的 16 位 `"xxxx"`。
- 即使排在其他打开请求之后，应答也会在 20 秒内到达，因此请至少等待 25 秒。
- 错误：`rfcomm.not_connected`、`rfcomm.service_not_found`、`rfcomm.service_reserved`、`rfcomm.open_failed`、`rfcomm.busy`。
- 耳机和免提服务（`1108`、`1112`、`111E`、`111F`）无论使用哪种 UUID 形式，都会被拒绝并返回 `rfcomm.service_reserved`。BlueCaster 将这些服务用于耳机麦克风。
- RFCOMM 直通需要经典蓝牙（A2DP）连接。对于通过 LE Audio 连接的设备，`rfcomm.open` 始终返回 `rfcomm.not_connected`。对于此类设备，请使用 [GATT 直通](#gatt-passthrough)。
- 许多耳机的控制服务只接受一个客户端。客户端一旦打开到耳机的信道，BlueCaster 就会关闭自己的控制信道。客户端的管道连接结束后，BlueCaster 会重新打开该信道。
- 在客户端控制耳机期间，BlueCaster 显示耳机向该客户端报告的噪声控制、均衡器和多点连接设置。用户无法在 BlueCaster 中更改这些设置。

### 发送和接收 {#sending-and-receiving}

`rfcomm.send {channel_id, data}` → `null`

- `data` 为 base64（标准，带填充），每个请求最多 64 KiB。
- 核心按请求顺序，以最多 `mtu` 大小的帧发送数据。
- 错误：`rfcomm.no_channel`、`rfcomm.busy`（队列已满，未发送）、`rfcomm.timeout`（不确定是否已发送：请勿重复发送，请重新打开信道）。
- 收到的数据以 `rfcomm_data` 事件 `{channel_id, data}` 到达，且只发给打开该信道的连接。

{: .warning }
发送大量数据（例如固件更新）时，请放慢速度。信道与音频共用同一条无线链路，快速发送大量数据可能导致声音中断。

### 关闭信道 {#closing-a-channel}

`rfcomm.close {channel_id}` → `null`，在此之前发送的数据全部发出后返回。之后不会再收到 `rfcomm_closed`。

管道连接结束时，信道也会关闭；信道还可能随 `rfcomm_closed` 事件 `{channel_id, reason}` 关闭：

| `reason` | 含义 |
|:--|:--|
| `remote` | 设备关闭了信道，或链路断开 |
| `disconnected` | A2DP 连接结束 |
| `stopped` | 蓝牙堆栈停止 |
| `overflow` | 客户端未读取的接收数据超过 1 MiB |

## GATT 直通 {#gatt-passthrough}

当 `welcome.features` 包含 `"gatt"` 时可用。GATT 直通之于 LE 设备，就如同 RFCOMM 直通之于经典蓝牙设备。工具可以通过 BlueCaster 已有的 LE 链路访问耳机自己的 GATT 服务（例如 Qualcomm GAIA，`00001100-d102-11e1-9b23-00025b00a5a5`）。

直通只适用于厂商服务，即使用 128 位 UUID 的服务，以及使用成员 UUID `FD00`-`FFFF` 的服务（例如 Fast Pair，`FE2C`）。标准的 Bluetooth SIG 服务（小于 `FD00` 的 16 位 UUID，例如 LE Audio、电量和设备信息）以及助听器服务（`FDF0`）由 BlueCaster 保留。对于这些服务，`gatt.open` 会拒绝请求并返回 `gatt.service_reserved`。如果 BlueCaster 自己的某个工具（例如**开发者 > 工具 > GAIA**）正在使用某个厂商服务，对该服务的请求也会被拒绝。

UUID 的形式与 `rfcomm.open` 相同。核心在应答中使用小写的完整 128 位 UUID。

### 查找设备及其服务 {#finding-the-device-and-its-services}

`gatt.devices` → `GattDevice[]`：已连接到 BlueCaster 的 LE 设备，每个设备为 `{address, name, services}`。`services` 列出 `gatt.open` 可以打开的服务，每个服务都附带其特征 `{uuid, properties}`。`properties` 包含 `read`、`write`、`write_without_response`、`notify`、`indicate` 中的任意几项。

通过 LE Audio 连接的一对耳塞是两个设备，每只耳塞各为一个设备。厂商服务可能只在其中一只上，也可能两只都有。

### 打开会话 {#opening-a-session}

`gatt.open {address, service}` → `{session_id, characteristics}`

- `address` 必须是已连接到 BlueCaster 的 LE 设备（`gatt.devices`）。核心绝不会为此建立连接或配对（而是返回 `gatt.not_connected`）。
- 错误：`gatt.not_connected`、`gatt.service_not_found`、`gatt.service_reserved`。

### 读取、写入和通知 {#reading-writing-and-notifications}

`characteristic` 是会话的 `characteristics` 中某个特征的 UUID。设备应答之后，核心才会应答相应的请求。同一连接的请求按顺序执行。

| 方法 | 参数 | 结果 |
|:--|:--|:--|
| `gatt.read` | `session_id`、`characteristic` | `{data}`，base64；较长的值会完整读取 |
| `gatt.write` | `session_id`、`characteristic`、`data`（base64，最多 512 字节）、`without_response`（bool，可选） | `null`。发送 Write Request，由设备应答。指定 `without_response` 时发送 Write Command（最多为 ATT MTU - 3 字节） |
| `gatt.subscribe` | `session_id`、`characteristic` | `null`。打开通知；如果特征只支持指示（indication），则打开指示 |
| `gatt.close` | `session_id` | `null`。之后不会再收到 `gatt_closed` |

- 通知以 `gatt_notification` 事件 `{session_id, characteristic, data}` 到达，且只发给打开该会话的连接。
- 错误：`gatt.no_session`、`gatt.no_characteristic`、`gatt.failed`（设备返回的 ATT 错误，例如 `0x03` 不允许写入）、`gatt.timeout`（未及时应答：请求可能已完成，也可能未完成）、`gatt.bad_request`。
- 调用 `gatt.close` 之后，设备上的通知仍保持打开，但核心不再转发这些通知。
- 如果两个客户端打开同一个服务，两者都会收到该服务的全部通知。

{: .warning }
与 RFCOMM 一样，LE 链路也用于传输音频。发送大量数据时，请放慢速度。

### 会话结束 {#end-of-a-session}

管道连接结束时，会话也会结束；会话还可能随 `gatt_closed` 事件 `{session_id, reason}` 结束：

| `reason` | 含义 |
|:--|:--|
| `disconnected` | 与设备的 LE 链路断开 |
| `stopped` | 蓝牙堆栈停止 |
| `overflow` | 客户端未读取的通知超过 1 MiB |

## 耳机按钮 {#headphone-buttons}

当 `welcome.features` 包含 `"media_button"` 时可用。耳机上的按钮按下或松开时，所有客户端都会收到 `media_button` 事件。无需订阅。

```json
{"type": "event", "rev": 42, "event": {"kind": "media_button", "value": {"button": "play", "pressed": true, "le_audio": false}}}
```

| 字段 | 值 |
|:--|:--|
| `button` | `play`、`pause`、`stop`、`next`、`previous`、`fast_forward`、`rewind`、`volume_up`、`volume_down`、`mute` 之一。其他按钮不会上报 |
| `pressed` | 按下按钮时为 `true`，松开时为 `false`。LE Audio 耳机只上报按下 |
| `le_audio` | 事件来自 LE Audio 耳机时为 `true` |

- 耳机会根据自己判断的播放状态发送 `play` 或 `pause`，而这个判断可能已经过时。要切换播放和暂停，请对两者做相同处理。
- BlueCaster 仍会把播放/暂停、下一首、上一首和停止作为媒体键传给 Windows。在 Linux 上，这些按钮直接控制媒体播放器。在 macOS 上，BlueCaster 暂不传递这些按钮操作。如果你的工具自己处理按钮，请让用户关闭 **音频设备 > 用音频设备的按钮控制播放**。关闭该设置后，事件仍会送达。

## 快捷控制 {#quick-controls}

当 `welcome.features` 包含 `"tool_controls"` 时可用。每个方法只更改一项设置，因此工具无需发送整个配置文件。

如果这些方法出现不兼容的更改，`"tool_controls"` 将替换为新的功能名称，以便工具判断核心支持哪个版本。

### 所有快捷控制通用 {#for-every-quick-control}

- `name` 是已保存配置文件的名称。省略 `name` 时，使用正在串流的配置文件；没有串流时，使用当前活动的配置文件。
- 名称未知时返回 `profile.not_found`。
- 更改会保存到配置文件，并像在 BlueCaster 窗口中更改一样应用到串流。所有客户端都会收到 `profiles` 事件。
- 发送当前值不会有任何变化。

### 麦克风 {#microphone}

- `profile.set_headset_mic` 的作用与窗口中的麦克风模式按钮相同：
  - `off` 将麦克风静音，但保留当前模式。
  - `auto` 和 `on` 切换到该模式并取消麦克风静音。
  - 未打开开发者模式时，`on` 返回 `developer.off`。
- `profile.set_mic_muted` 将耳机麦克风静音或取消静音，不改变模式。
- 在为该设备设置好耳机麦克风之前，两个麦克风方法都返回 `profile.no_mic_output`。
- 设备正在连接时，两个麦克风方法都返回 `stream.busy`。

### 均衡器和音量 {#eq-and-volume}

- `profile.set_media_eq` 打开或关闭播放均衡器，串流不会重新连接。均衡器的各个点会保留。
- `stream.volume_step` 将耳机音量调整 `delta`，并返回新的音量（0-127）。
  - 步进以耳机最后报告的音量为起点。
  - 没有串流，或耳机尚未报告音量时，该方法返回 `stream.volume_unknown`。
  - `delta` 超出 -127 到 127 时返回 `stream.bad_volume_step`。

## 兼容性 {#compatibility}

- **功能。** 使用新增内容之前，请检查 `welcome.features`。2.0.2-beta.10 之前的核心不包含该字段。
- **未知请求。** 核心无法读取的请求（未知方法、错误的参数）会以错误 `ipc.bad_request` 应答，连接保持打开。
  - 2.0.2-beta.10 之前的核心则会关闭连接。
  - 其他任何无法读取的帧都会关闭连接。
- **启动期间的请求。** 在收到 `snapshot` 之前，每个客户端最多可以有 16 个请求等待处理，总大小不超过 256 KiB。对于超出限制的请求，核心会以错误 `ipc.busy` 应答。单个超过 256 KiB 的请求不会收到此错误，核心会在启动完成后应答。
- **新字段。** 核心会随时间向状态和事件中添加字段。
  - 请忽略不认识的字段，不要因为这些字段而拒绝消息。
  - 事件类型也会以同样的方式增加：遇到不认识的 `kind` 时，请跳过该事件。
- **3.0.0 中的改名**（[#193](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/193)）：
  - 在 3.0.0 之后至少 6 个月内，核心仍会以相同的协议同时在 `\\.\pipe\a2dpwb-<SID>` 上监听。移除前会先在发布说明中公布。
  - 核心的互斥体改为 `Local\BlueCaster_Core`。同一期间核心也继续持有 `Local\A2DPWB_v2_Core`，两者的移除会一起公布。

## 示例 {#example}

一个最小的 Python 客户端（仅使用标准库），打印串流状态并跟踪其变化：

```python
import json, struct, subprocess

sid = subprocess.run(["whoami", "/user", "/fo", "csv", "/nh"],
                     capture_output=True, text=True).stdout.strip().split(",")[1].strip('"')
pipe = open(rf"\\.\pipe\bluecaster-{sid}", "r+b", buffering=0)

def send(msg):
    b = json.dumps(msg).encode()
    pipe.write(struct.pack("<I", len(b)) + b)

def read_exact(n):
    buf = b""
    while len(buf) < n:
        chunk = pipe.read(n - len(buf))
        if not chunk:
            raise EOFError
        buf += chunk
    return buf

def recv():
    (n,) = struct.unpack("<I", read_exact(4))
    return json.loads(read_exact(n))

send({"type": "hello", "protocol": 1, "client": "example/0.1"})
welcome = recv()
assert welcome["type"] == "welcome", welcome
snap = recv()
print("stream:", snap["state"]["stream"]["state"])
while True:
    m = recv()
    if m["type"] == "event" and m["event"]["kind"] == "stream":
        s = m["event"]["value"]
        print("stream:", s["state"], (s.get("info") or {}).get("codec"))
    elif m["type"] == "event" and m["event"]["kind"] == "bye":
        break
```

在 Linux 和 macOS 上，请连接套接字，而不是打开管道。示例的其余部分保持不变：

```python
import os, socket, sys

runtime = os.environ.get("XDG_RUNTIME_DIR", "")
if sys.platform == "darwin":
    path = os.path.expanduser("~/Library/Application Support/BlueCaster/run/core.sock")
elif os.path.isabs(runtime):
    path = os.path.join(runtime, "bluecaster", "core.sock")
else:
    path = os.path.expanduser("~/.config/bluecaster/run/core.sock")
sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
sock.connect(path)
pipe = sock.makefile("rwb", buffering=0)
```

要在不影响已安装的 BlueCaster 的情况下试用工具，请设置 `BLUECASTER_INSTANCE` 和 `BLUECASTER_CONFIG_DIR` 运行开发版本（请参阅[构建](building)），并连接到其管道或套接字。
