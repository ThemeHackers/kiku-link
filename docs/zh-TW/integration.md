---
title: 整合 (IPC)
layout: default
parent: 首頁
nav_order: 2.7
---

# 整合 (IPC)
{: .no_toc }

第三方工具可以與 BlueCaster 核心通訊，以便：

- 顯示串流狀態
- 啟動及停止設定檔
- 設定音量
- 透過 BlueCaster 的藍牙連結存取耳機本身的服務

有這類功能的工具列在 [搭配使用的工具](works-with)。

{: .warning }
> 通訊協定在不同版本之間仍可能變更。以 [`crates/platform/ipc/src/protocol.rs`](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/crates/platform/ipc/src/protocol.rs)，以及由它產生、位於 [`crates/platform/ipc/bindings`](https://github.com/SeiyaFunaokaJP/BlueCaster/tree/main/crates/platform/ipc/bindings) 的 TypeScript 型別為準。

## 目錄
{: .no_toc .text-delta }

1. TOC
{:toc}

## 連線 {#connecting}

只要 BlueCaster 在執行，核心（`bluecaster-core.exe`）就會執行，無論視窗是否開啟。在 Windows 上，核心會在執行核心之使用者專屬的具名管道上接聽。在 Linux 與 macOS 上，核心則改在 [Unix 網域 socket](#socket) 上接聽。

管道的名稱為：

```
\\.\pipe\bluecaster-<user SID>
```

- `<user SID>` 是已登入使用者的 SID 字串（`S-1-5-21-...`），例如可用 `whoami /user` 查詢。
- 每位使用者都有自己的核心與管道。管道的 DACL 只允許該使用者存取，並拒絕遠端用戶端。
- 管道使用位元組模式。
- 可同時連線多個用戶端（BlueCaster 視窗就是其中之一）。
- 要檢查核心是否在執行，請查看管道，而不是核心的 mutex。管道不存在，就表示核心沒有執行。
- 以 `BLUECASTER_INSTANCE=<name>` 啟動的開發版本，會改在 `\\.\pipe\bluecaster-<SID>-<name>` 上接聽，因此可以與已安裝的版本同時執行。

{: .note }
在 2.0.x 以前，管道名稱為 `\\.\pipe\a2dpwb-<user SID>`。BlueCaster 3.0.0 **兩個** 名稱都提供，並在 3.0.0 推出後至少 6 個月內繼續提供舊名稱。用戶端應先嘗試 `bluecaster-<user SID>`，失敗時再改用舊名稱。通訊協定版本仍為 1。

### Linux 與 macOS 上的 socket {#socket}

對 Linux 與 macOS 的支援仍為實驗性。請用 `bluecaster-core` 啟動核心，用 `bluecaster-core --quit` 停止核心。核心會在 Unix 網域串流 socket 上接聽：

| 系統 | 路徑 |
|:-------|:-----|
| Linux | `$XDG_RUNTIME_DIR/bluecaster/core.sock` |
| 沒有 `XDG_RUNTIME_DIR` 的 Linux | `<settings folder>/run/core.sock` |
| macOS | `<settings folder>/run/core.sock` |

- `<settings folder>` 是設定資料夾：在 Linux 上為 `~/.config/bluecaster`（或 `$XDG_CONFIG_HOME/bluecaster`），在 macOS 上為 `~/Library/Application Support/BlueCaster`。設定 `BLUECASTER_CONFIG_DIR` 時，兩個系統都會改用其指定的資料夾。
- 訊框、交握與請求都與 Windows 上相同。僅限 Windows 之功能的請求會傳回錯誤。
- 只有以同一位使用者身分執行的程式可以連線。資料夾的權限為 `0700`，socket 的權限為 `0600`。核心也會檢查每個用戶端的使用者 ID。
- 要檢查核心是否在執行，請連線到 socket。核心當機後可能會留下 socket 檔案，因此檔案存在並不代表核心正在執行。
- 以 `BLUECASTER_INSTANCE=<name>` 啟動的核心，會在同一資料夾中的 `core-<name>.sock` 上接聽。

### 服務管道 {#the-service-pipe}

BlueCaster 服務是開發人員模式中的原型功能，可讓使用者在登入畫面上使用藍牙鍵盤和滑鼠。在安裝了此服務的電腦上，核心會以 Windows 服務的形式執行。這時不會有每位使用者專屬的管道。核心會改為提供一條所有使用者共用的管道：

```
\\.\pipe\bluecaster-service
```

#### 尋找並開啟管道 {#finding-and-opening-the-pipe}

- 請先嘗試 `bluecaster-<user SID>`，再嘗試 `bluecaster-service`。
- 服務不會以舊名稱提供管道。
- 兩條管道上的訊框、交握與請求都相同。
- 開啟管道時，只要求 `GENERIC_READ | FILE_WRITE_DATA`。若要變更管道的模式，請加上 `FILE_WRITE_ATTRIBUTES`。

{: .warning }
服務管道會拒絕要求 `GENERIC_WRITE` 的用戶端，因為這項存取權包含建立管道其他執行個體的權限（`FILE_CREATE_PIPE_INSTANCE`）。Python 的 `open(..., "r+b")` 會要求 `GENERIC_WRITE`，因此請改用 `CreateFileW`（例如透過 `ctypes`）。

#### 確認伺服器 {#checking-the-server}

若要確認伺服器確實是 BlueCaster，請比對管道伺服器的處理程序識別碼（`GetNamedPipeServerProcessId`）與 `BlueCaster` 服務的處理程序識別碼（`QueryServiceStatusEx`）。服務停止期間，其他程式可能會建立同名的管道。

#### 行為不同的請求 {#requests-that-behave-differently}

| 錯誤 | 時機 | 處理方式 |
|:--|:--|:--|
| `ipc.needs_admin` | 變更整台電腦的請求，例如開發人員模式、介面卡驅動程式，以及新增鍵盤和滑鼠。工具無法授予系統管理員核准 | 請要求使用者在 BlueCaster 視窗中進行變更。視窗會向 Windows 要求核准 |
| `ipc.not_in_service` | 核心以服務形式執行時的部分請求。`app.quit` 就是其中之一，因為服務必須持續執行，鍵盤和滑鼠才能使用 | 請改用 `app.close`。`app.close` 會停止串流，並關閉 BlueCaster 視窗與系統匣圖示 |

### 訊框 {#frames}

雙向的每則訊息都是一個訊框：

1. JSON 的長度（**u32 little-endian**）
2. JSON（UTF-8）

超過 4 MiB 的訊框會被拒絕。

### 交握 {#handshake}

1. 用戶端在連線後 5 秒內傳送 `hello`：
   ```json
   {"type": "hello", "protocol": 1, "client": "mytool/1.2.0"}
   ```
   `client` 是您自訂的名稱與版本。這個名稱會顯示在核心的記錄中。
2. 核心會回應 `welcome`；或是回應 `reject` 並關閉管道（通訊協定版本不符，或沒有收到 hello）：
   ```json
   {"type": "welcome", "protocol": 1, "server": "bluecaster-core/3.1.9", "features": ["rfcomm", "media_button", "tool_controls", ...]}
   {"type": "reject", "reason": "protocol 2 not supported (core speaks 1)"}
   ```
3. 核心準備就緒後，會傳送包含完整狀態的 `snapshot`，之後再傳送 `event`。如果核心剛啟動，這可能需要幾秒鐘。請在收到 `snapshot` 後再傳送請求。

通訊協定版本必須完全一致。向下相容的新增功能，則改由 `features` 公告（請參閱 [相容性](#compatibility)）。

```mermaid
sequenceDiagram
    participant C as 用戶端
    participant B as bluecaster-core
    C->>B: hello (protocol 1)
    alt 協定相符
        B-->>C: welcome (features)
        B-->>C: snapshot (完整狀態，rev)
        loop 連線期間（順序不定）
            B-->>C: event (rev + 1)
            C->>B: request (id)
            B-->>C: response (相同 id)
        end
        B-->>C: bye (核心關閉時)
    else 協定不符，或 5 秒內沒有 hello
        B-->>C: reject, 關閉管道
    end
```

## 狀態與事件 {#state-and-events}

```json
{"type": "snapshot", "rev": 41, "state": {"adapter": {...}, "devices": [...], "stream": {...}, "profiles": [...], "active_profile": "WH-1000XM5", "settings": {...}, ...}}
{"type": "event", "rev": 42, "event": {"kind": "stream", "value": {"state": "streaming", "profile": "WH-1000XM5", "info": {"codec": "ldac", "bitrate_kbps": 990, ...}, "volume": 80, ...}}}
```

用戶端不需要自行保存狀態。用戶端只要保留最後一份快照，再把每個事件套用上去即可。每個狀態事件都會 **取代快照中的一整個部分**：

| 事件 `kind` | 取代 |
|:--|:--|
| `adapter` | `adapter` |
| `devices` | `devices` |
| `scanning`、`le_scanning` | `scanning`、`le_scanning` |
| `stream` | `stream`（狀態、訊息、設定檔、編解碼器資訊、音量、電量） |
| `profiles` | `profiles` 與 `active_profile` |
| `settings` | `settings` |
| `update` | `update` |
| `capture` | `capture` |
| `hid_check` | `hid_checks` 與 `hid_rolled_back` |
| `v1_running`、`verbose`、`crashes`、`works_report`、`hotkeys_failed`、`tray`、`tray_menu`、`audio_endpoints`、`outputs`、`outputs_channel`、`sink`、`le_sink`、`pc_link`、`gaia`、`rate_test`、`hid_devices`、`hid_candidates`、`hid_passkey`、`hid_health` | 同名的欄位 |

- `stream.state` 為 `idle`、`connecting`、`streaming`、`reconnecting`、`error` 之一。
- `stream.message` 以 [訊息鍵](#errors-and-messages) 說明原因。
- 每個用戶端不需訂閱就會收到狀態事件。
- 只有在狀態改變時才會送出事件，因此連線可能很長一段時間都收不到任何訊息。

### 使用中的介面卡 {#the-active-adapter}

`adapter.active` 是 BlueCaster 正在使用的 USB 介面卡。沒有開啟任何介面卡時（第一次掃描或連線之前，以及藍牙重新啟動期間），其值為 `null`。

```json
"active": {"display_name": "RTL8761BU (0x2357:0x0604)", "windows_name": "TP-Link UB500 Adapter", "vid": 9047, "pid": 1540, "vendor": "Realtek", "chip": "RTL8761BU", "bt_version": "5.1"}
```

- `vid` 和 `pid` 是數字。
- `windows_name`、`chip` 和 `bt_version` 可能為 `null`。
- 只有 Realtek 介面卡才能得知 `chip`。

### 編解碼器目錄 {#codec-catalogue}

`codec_catalogue` 列出核心的編解碼器，BlueCaster 中的每張編解碼器卡片對應一個項目。核心執行期間清單不會變動，因此沒有對應的事件。舊版核心不會傳送此欄位。

```json
{"id": "lhdcv5", "codec": "lhdcv5", "name": "LHDC V5", "built_in": true, "developer": false, "auto": true, "qualities": [{"id": "hq", "kbps": "1000", ...}, ...], "abr": true, "rates": [0, 44100, 48000, 96000, 192000], "depths": [0, 16, 24], "options": [{"key": "lhdcv5_low_latency", "kind": "bool"}], ...}
```

- `id` 是卡片在設定檔的 `codec_settings` 和 `codec_order` 中使用的鍵。
- `codec` 是設定檔的 `codec` 應使用的值。只有 aptX Adaptive 的低延遲模式 `aptxadll`，其 `codec` 與 `id` 不同（`codec` 為 `aptxad`，設定檔的 `quality` 為 `ll`）。
- 如果此組建無法傳輸某個編解碼器，其 `built_in` 為 `false`。`developer` 表示該編解碼器需要開發人員模式。
- 在 `rates` 和 `depths` 中，`0` 表示自動。
- `options` 列出編解碼器本身的設定。這些鍵用於設定檔及其 `codec_settings` 的各個項目。

### 修訂編號 {#revisions}

- 每個狀態事件都帶有下一個修訂編號（`rev` + 1）。
- 編號出現缺漏，表示遺失了事件：請傳送 `state.snapshot` 取得新的快照。
- 用戶端讀取太慢時，核心也會主動傳送新的 `snapshot` 給該用戶端。
- 非狀態事件（`link`、`log`、`receiver`、`rfcomm_data`、`rfcomm_closed`、`gatt_notification`、`gatt_closed`、`media_button`、`notification`、`ui_close`）帶有目前的修訂編號，但不會讓編號遞增。

核心關閉時，會傳送 `bye` 事件並關閉管道。

`ui_close` 會要求關閉 BlueCaster 視窗，核心則繼續以服務形式執行。工具可以忽略這個事件。

`notification` 帶有一則訊息，由 BlueCaster 視窗顯示為 macOS 通知。工具可以忽略這個事件。

## 請求 {#requests}

```json
{"type": "request", "id": 7, "method": "stream.start", "params": {"profile": "WH-1000XM5"}}
{"type": "response", "id": 7, "result": null, "error": null}
```

- `id` 是用戶端自訂的任意數字。回應會帶回相同的 `id`。
- 請求會並行執行，因此回應的順序可能與請求不同。
- 沒有參數的方法可省略 `params`。
- 會變更狀態的請求，要等變更完成後才會回應。變更也會以事件送達。
- 用戶端應依據事件顯示狀態，而不是依據回應。

### 錯誤與訊息 {#errors-and-messages}

```json
{"type": "response", "id": 8, "result": null, "error": {"code": "rfcomm.not_connected", "message": {"key": "ipc.error.rfcomm_not_connected", "args": []}}}
```

- `code` 供程式判斷使用（`adapter.driver_missing`、`app.streaming`、...）。
- `message` 是 BlueCaster 語言檔（[`app/lang`](https://github.com/SeiyaFunaokaJP/BlueCaster/tree/main/app/lang)）中的翻譯鍵，附有 printf 樣式的參數，狀態中的狀態文字也採用相同格式。
- 工具可以到語言檔查詢該鍵，也可以依代碼顯示自己的文字。

### 方法 {#methods}

供工具使用的方法：

| 方法 | 參數 | 結果 |
|:--|:--|:--|
| `state.snapshot` | -- | `Snapshot` |
| `stream.start` | `profile` | `null`；會先停止正在執行的串流 |
| `stream.stop` | -- | `null` |
| `stream.set_volume` | `volume`（AVRCP 絕對音量 0-127） | `null` |
| `stream.volume_step` | `delta`（-127 到 127） | 新的音量；請參閱[快速控制](#quick-controls) |
| `profile.set_active` | `name` | `null` |
| `profile.set_headset_mic` | `name`（選用）、`mode`（`off`、`auto`、`on`） | `null`；請參閱[快速控制](#quick-controls) |
| `profile.set_mic_muted` | `name`（選用）、`muted`（bool） | `null`；請參閱[快速控制](#quick-controls) |
| `profile.set_media_eq` | `name`（選用）、`enabled`（bool） | `null`；請參閱[快速控制](#quick-controls) |
| `device.scan` | `seconds`（3-600） | `Device[]`，也會以 `devices` 事件送達 |
| `device.scan_stop` | -- | `null`；執行中的 `device.scan` 隨即傳回 |
| `audio.devices` | -- | `AudioDevice[]`（擷取來源） |
| `diag.subscribe` | `logs`（層級或 `null`）、`link`（bool）、`receiver`（bool，選用） | `null`；為此連線開始或停止 `log` / `link` / `receiver` 事件 |
| `diag.info` | `{"mask": bool}`（選用） | `DiagInfo`（「複製診斷資訊」的文字） |
| `rfcomm.open`、`rfcomm.send`、`rfcomm.close` | 請參閱 [RFCOMM 轉送](#rfcomm-passthrough) | |
| `gatt.devices`、`gatt.open`、`gatt.read`、`gatt.write`、`gatt.subscribe`、`gatt.close` | 請參閱 [GATT 轉送](#gatt-passthrough) | |

{: .note }
呼叫 `diag.subscribe` 時，請一律同時傳入 `logs` 和 `link`。每次呼叫都會同時設定兩者，因此省略 `logs` 會關閉記錄事件。

若只需變更一項設定，請使用[快速控制](#quick-controls)，而不是 `profile.save` 或 `settings.set`。

#### 謹慎使用 {#use-with-care}

以下方法由 BlueCaster 視窗使用，工具應謹慎使用：

- `profile.save` / `profile.delete`
- `settings.set`：會取代 **所有** 設定。請傳送最新的 `settings` 並附上您的變更，絕不要只傳送部分物件。
- `device.forget` / `device.rename`
- `adapter.*`：
  - `adapter.assign_winusb`、`adapter.assign`、`adapter.restore_driver` 與 `adapter.repair` 會顯示 UAC 提示。
  - `adapter.probe` 與 `adapter.run_script` 是開發人員模式的晶片工具，會停止藍牙堆疊。
- `app.quit`

#### 僅供視窗使用的方法 {#window-only-methods}

上面沒有列出的方法，都只供視窗本身的畫面使用，可能隨時變更，恕不另行通知。例如：

- 其他 `stream.*` 與 `settings.*` 方法
- 其他 `device.*` 方法（`device.import_windows_pairings` 會顯示 UAC 提示）
- 其他 `audio.*`、`diag.*` 與 `app.*` 方法
- `auracast.*`、`outputs.*`、`measure.*`、`hid.*` 與 `receiver.*`

包含參數與結果的完整清單，請參閱 `protocol.rs` 中的 `Method` enum。

## RFCOMM 轉送 {#rfcomm-passthrough}

`welcome.features` 包含 `"rfcomm"` 時可用（2.0.2-beta.10 以上）。工具可以透過 BlueCaster 既有的連結，存取耳機本身的 RFCOMM 服務（廠商控制 App 使用的電量、降噪、EQ 等）。Windows 本身看不到透過 BlueCaster 連線的耳機。

```mermaid
sequenceDiagram
    participant C as 用戶端
    participant B as bluecaster-core
    participant H as 耳機
    C->>B: rfcomm.open (address, uuid)
    B->>H: 開啟 RFCOMM 通道
    B-->>C: channel_id, mtu
    loop 通道開啟期間
        C->>B: rfcomm.send (channel_id, data)
        B->>H: 資料（每個訊框最多 mtu）
        H-->>B: 資料
        B-->>C: rfcomm_data (channel_id, data)
    end
    C->>B: rfcomm.close (channel_id)
```

### 開啟通道 {#opening-a-channel}

`rfcomm.open {address, uuid}` → `{channel_id, mtu}`

- `address` 必須是正在串流的裝置。核心絕不會為此另外連線或配對（`rfcomm.not_connected`）。
- `uuid` 是完整的 128 位元 UUID，或以藍牙基礎 UUID 為基準的 16 位元 `"xxxx"`。
- 即使排在其他開啟請求之後，回應也會在 20 秒內送達，因此請至少等待 25 秒。
- 錯誤：`rfcomm.not_connected`、`rfcomm.service_not_found`、`rfcomm.service_reserved`、`rfcomm.open_failed`、`rfcomm.busy`。
- 耳機與免持服務（`1108`、`1112`、`111E`、`111F`）不論使用哪種 UUID 形式，都會被拒絕並傳回 `rfcomm.service_reserved`。BlueCaster 會將這些服務用於耳機麥克風。
- RFCOMM 轉送需要傳統藍牙（A2DP）連線。對於透過 LE Audio 連線的裝置，`rfcomm.open` 一律傳回 `rfcomm.not_connected`。這類裝置請使用 [GATT 轉送](#gatt-passthrough)。
- 許多耳機的控制服務只接受一個用戶端。用戶端一開啟通往耳機的通道，BlueCaster 就會關閉自己的控制通道。用戶端的管道連線結束後，BlueCaster 會重新開啟該通道。
- 在用戶端控制耳機期間，BlueCaster 會顯示耳機回報給該用戶端的噪音控制、等化器和多點連線設定。使用者無法在 BlueCaster 中變更這些設定。

### 傳送與接收 {#sending-and-receiving}

`rfcomm.send {channel_id, data}` → `null`

- `data` 為 base64（標準格式、含補齊），每個請求最多 64 KiB。
- 核心會依請求順序，以不超過 `mtu` 的訊框傳送資料。
- 錯誤：`rfcomm.no_channel`、`rfcomm.busy`（佇列已滿，未傳送）、`rfcomm.timeout`（無法得知是否已傳送：請勿重送，請重新開啟通道）。
- 收到的資料會以 `rfcomm_data` 事件 `{channel_id, data}` 送達，而且只會送到開啟該通道的連線。

{: .warning }
傳送大量資料（例如韌體更新）時，請放慢速度。通道與音訊共用同一條無線連結，快速傳送大量資料可能導致聲音中斷。

### 關閉通道 {#closing-a-channel}

`rfcomm.close {channel_id}` → `null`，會等到關閉前傳送的資料都送出後才回應。之後不會再收到 `rfcomm_closed`。

管道連線結束時，通道也會關閉。通道也可能以 `rfcomm_closed` 事件 `{channel_id, reason}` 關閉：

| `reason` | 意義 |
|:--|:--|
| `remote` | 裝置關閉了通道，或連結中斷 |
| `disconnected` | A2DP 連線結束 |
| `stopped` | 藍牙堆疊停止 |
| `overflow` | 用戶端有超過 1 MiB 的已接收資料未讀取 |

## GATT 轉送 {#gatt-passthrough}

`welcome.features` 包含 `"gatt"` 時可用。RFCOMM 轉送適用於傳統藍牙裝置，GATT 轉送則為 LE 裝置提供相同的功能。工具可以透過 BlueCaster 既有的 LE 連結，存取耳機本身的 GATT 服務（例如 Qualcomm GAIA，`00001100-d102-11e1-9b23-00025b00a5a5`）。

只有廠商服務可以轉送：128 位元 UUID，以及成員 UUID `FD00`-`FFFF`（例如 Fast Pair，`FE2C`）。Bluetooth SIG 的標準服務（小於 `FD00` 的 16 位元 UUID，例如 LE Audio、電量與裝置資訊）以及助聽器服務（`FDF0`）保留給 BlueCaster 使用。`gatt.open` 會拒絕這些服務，並傳回 `gatt.service_reserved`。如果 BlueCaster 本身的工具（例如 **開發者 > 工具 > GAIA**）當時正在使用某個廠商服務，該服務也會被拒絕。

UUID 的寫法與 `rfcomm.open` 相同。核心在回應中一律使用完整的 128 位元小寫 UUID。

### 尋找裝置及其服務 {#finding-the-device-and-its-services}

`gatt.devices` → `GattDevice[]`：已連線到 BlueCaster 的 LE 裝置，每個裝置為 `{address, name, services}`。`services` 列出 `gatt.open` 接受的服務，以及各服務的特徵 `{uuid, properties}`。`properties` 可包含 `read`、`write`、`write_without_response`、`notify`、`indicate`。

透過 LE Audio 連線的耳塞式耳機會顯示為兩個裝置，左右耳各一個。廠商服務可能只在其中一個裝置上，也可能兩個都有。

### 開啟工作階段 {#opening-a-session}

`gatt.open {address, service}` → `{session_id, characteristics}`

- `address` 必須是已連線到 BlueCaster 的 LE 裝置（`gatt.devices`）。核心絕不會為此另外連線或配對（`gatt.not_connected`）。
- 錯誤：`gatt.not_connected`、`gatt.service_not_found`、`gatt.service_reserved`。

### 讀取、寫入與通知 {#reading-writing-and-notifications}

`characteristic` 是工作階段的 `characteristics` 中某個特徵的 UUID。核心會等到裝置回應後，才回應各個請求。同一條連線的請求會依序執行。

| 方法 | 參數 | 結果 |
|:--|:--|:--|
| `gatt.read` | `session_id`、`characteristic` | `{data}`，base64；較長的值也會完整讀取 |
| `gatt.write` | `session_id`、`characteristic`、`data`（base64，最多 512 位元組）、`without_response`（bool，選用） | `null`。傳送 Write Request，裝置會回應。使用 `without_response` 時傳送 Write Command（最多為 ATT MTU - 3 位元組） |
| `gatt.subscribe` | `session_id`、`characteristic` | `null`。開啟通知；如果特徵只支援 indication，則開啟 indication |
| `gatt.close` | `session_id` | `null`。之後不會再收到 `gatt_closed` |

- 通知會以 `gatt_notification` 事件 `{session_id, characteristic, data}` 送達，而且只會送到開啟該工作階段的連線。
- 錯誤：`gatt.no_session`、`gatt.no_characteristic`、`gatt.failed`（裝置的 ATT 錯誤，例如 `0x03` 表示不允許寫入）、`gatt.timeout`（未及時收到回應：無法得知請求是否已完成）、`gatt.bad_request`。
- 呼叫 `gatt.close` 後，裝置上的通知仍保持開啟，但核心不會再轉送這些通知。
- 如果兩個用戶端開啟同一個服務，兩者都會收到該服務的所有通知。

{: .warning }
與 RFCOMM 相同，LE 連結也用來傳輸音訊。傳送大量資料時，請放慢速度。

### 工作階段結束 {#end-of-a-session}

管道連線結束時，工作階段也會結束。工作階段也可能以 `gatt_closed` 事件 `{session_id, reason}` 結束：

| `reason` | 意義 |
|:--|:--|
| `disconnected` | 與裝置的 LE 連結中斷 |
| `stopped` | 藍牙堆疊停止 |
| `overflow` | 用戶端有超過 1 MiB 的通知未讀取 |

## 耳機按鈕 {#headphone-buttons}

`welcome.features` 包含 `"media_button"` 時可用。耳機上的按鈕按下或放開時，每個用戶端都會收到 `media_button` 事件。不需要訂閱。

```json
{"type": "event", "rev": 42, "event": {"kind": "media_button", "value": {"button": "play", "pressed": true, "le_audio": false}}}
```

| 欄位 | 值 |
|:--|:--|
| `button` | `play`、`pause`、`stop`、`next`、`previous`、`fast_forward`、`rewind`、`volume_up`、`volume_down`、`mute` 之一。其他按鈕不會回報 |
| `pressed` | 按下按鈕時為 `true`，放開時為 `false`。LE Audio 耳機只會回報按下 |
| `le_audio` | 事件來自 LE Audio 耳機時為 `true` |

- 耳機會依照自己判斷的播放狀態傳送 `play` 或 `pause`，而這個判斷可能已經過時。如果只需要切換播放和暫停，請以相同方式處理兩者。
- BlueCaster 仍會把播放/暫停、下一首、上一首和停止當成媒體鍵傳給 Windows。在 Linux 上，這些按鈕會直接控制媒體播放器。在 macOS 上，BlueCaster 還不會傳送這些按鈕操作。如果您的工具會自行處理按鈕，請引導使用者關閉 **音訊裝置 > 用音訊裝置的按鈕控制播放**。關閉這項設定後，事件仍會送達。

## 快速控制 {#quick-controls}

當 `welcome.features` 包含 `"tool_controls"` 時可以使用。每個方法只變更一項設定，因此工具不需要傳送整個設定檔。

如果這些方法有不相容的變更，`"tool_controls"` 會換成新的功能名稱，讓工具能判斷核心支援哪個版本。

### 所有快速控制的共通規則 {#for-every-quick-control}

- `name` 是已儲存設定檔的名稱。省略 `name` 時，會使用正在串流的設定檔；沒有串流時，則使用目前作用中的設定檔。
- 名稱不明時會傳回 `profile.not_found`。
- 變更會儲存到設定檔，並像在 BlueCaster 視窗中變更一樣套用到串流。所有用戶端都會收到 `profiles` 事件。
- 傳送目前的值不會有任何變化。

### 麥克風 {#microphone}

- `profile.set_headset_mic` 的作用與視窗中的麥克風模式按鈕相同：
  - `off` 會將麥克風靜音，但保留目前的模式。
  - `auto` 和 `on` 會切換到該模式並取消靜音。
  - 未開啟開發人員模式時，`on` 會傳回 `developer.off`。
- `profile.set_mic_muted` 會將耳機麥克風靜音或取消靜音，不會變更模式。
- 在為該裝置設定好耳機麥克風之前，兩個麥克風方法都會傳回 `profile.no_mic_output`。
- 裝置連線中時，兩個麥克風方法都會傳回 `stream.busy`。

### 等化器與音量 {#eq-and-volume}

- `profile.set_media_eq` 會開啟或關閉播放等化器，串流不會重新連線。等化器的各個點會保留。
- `stream.volume_step` 會將耳機音量變更 `delta`，並傳回新的音量（0-127）。
  - 步進以耳機最後回報的音量為起點。
  - 沒有串流，或耳機尚未回報音量時，此方法會傳回 `stream.volume_unknown`。
  - `delta` 超出 -127 到 127 時會傳回 `stream.bad_volume_step`。

## 相容性 {#compatibility}

- **功能。** 使用新增功能前，請先檢查 `welcome.features`。2.0.2-beta.10 之前的核心沒有這個欄位。
- **未知的請求。** 核心無法解讀的請求（未知的方法、錯誤的參數）會以錯誤 `ipc.bad_request` 回應，連線會保持開啟。
  - 2.0.2-beta.10 之前的核心則會直接關閉連線。
  - 其他無法解讀的訊框都會關閉連線。
- **啟動期間的請求。** 在收到 `snapshot` 之前，每個用戶端最多可以有 16 個請求等候處理，總大小不超過 256 KiB。對於超出限制的請求，核心會以錯誤 `ipc.busy` 回應。單一超過 256 KiB 的請求不會收到此錯誤，核心會在啟動完成後回應。
- **新欄位。** 核心會陸續在狀態與事件中加入新欄位。
  - 請忽略不認得的欄位，不要因此拒絕訊息。
  - 事件種類也會以同樣的方式增加：遇到不認得的 `kind` 時，請略過該事件。
- **3.0.0 的更名**（[#193](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/193)）：
  - 在 3.0.0 推出後至少 6 個月內，核心也會繼續以相同的通訊協定在 `\\.\pipe\a2dpwb-<SID>` 上接聽。移除前會先在發行說明中公告。
  - 核心的 mutex 改為 `Local\BlueCaster_Core`。同一期間內，核心也會繼續持有 `Local\A2DPWB_v2_Core`，兩者的移除會一併公告。

## 範例 {#example}

以下是一個最小的 Python 用戶端（只使用標準程式庫），會輸出串流狀態並追蹤狀態變化：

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

在 Linux 與 macOS 上，請連線到 socket，而不是開啟管道。範例的其餘部分不變：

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

若要試用工具而不影響已安裝的 BlueCaster，請設定 `BLUECASTER_INSTANCE` 與 `BLUECASTER_CONFIG_DIR` 後執行開發版本（請參閱 [建置](building)），並連線到開發版本的管道或 socket。
