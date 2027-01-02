---
title: 架構
layout: default
parent: 首頁
nav_order: 4
---

# 架構
{: .no_toc }

## 目錄
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## 概觀 {#overview}

BlueCaster 讓 Windows 能夠使用高音質的藍牙編解碼器。BlueCaster 預設使用 Windows 內建的 WinUSB 驅動程式，因此不需要另外安裝核心模式驅動程式。

- **編解碼器**：LHDC V5、LDAC、aptX Adaptive、aptX HD、aptX Low Latency、aptX、Opus、AAC、SBC XQ 與 SBC，以及透過 LE Audio 的 LC3。
- **Windows 本身的藍牙堆疊**：在 A2DP 上只支援 SBC、傳統 aptX 與 AAC（僅限 Windows 11）。其他編解碼器由 BlueCaster 加入。
- **傳輸**：預設使用 **BTstack + WinUSB**。此時 BlueCaster 的所有程式碼都在使用者模式下執行，因此不需要驅動程式簽章。
  - BlueCaster 自有的介面卡核心模式驅動程式正在開發中，將作為開發人員模式下的實驗性選項提供。這個驅動程式會取代 WinUSB。詳情請參閱[開發人員筆記](../driver-method-dev)。
- **語言**：BlueCaster 自 2.0 版起以 Rust 撰寫。
  - 無法取代的 C 程式庫（BTstack 與各編解碼器的編碼器）從原始碼編譯，並透過小型 FFI crate 呼叫。
  - 其餘部分（包括 SBC 編碼器）全都是 Rust。

## 處理程序 {#processes}

BlueCaster 最多以三個程式執行：

| 程式 | 執行時機 | 工作內容 |
|:--------|:-----|:-----|
| `bluecaster-core.exe` | BlueCaster 執行期間（由視窗、「開始」功能表或 **隨 Windows 啟動** 啟動） | 藍牙、音訊擷取與編碼、設定檔與設定、系統匣圖示及其選單、IPC 伺服器。`--cli` 則改從主控台執行同一個核心 |
| `bluecaster.exe` | 只在視窗開啟期間執行（最後一個視窗關閉 3 分鐘後結束） | 主視窗與系統匣視窗（Rust、GPUI）。本身不保存任何狀態 |
| `bluecaster-driver.exe` | 變更驅動程式或匯入金鑰時，以系統管理員權限（UAC）短暫執行 | 為介面卡指派 WinUSB（或 BlueCaster 自有的實驗性驅動程式）、還原介面卡先前的驅動程式，或讀取 Windows 藍牙為介面卡保存的連結金鑰（`windows-keys`），然後結束。也可管理 BlueCaster 自有虛擬音訊驅動程式的線材（[`audio-cable`](../virtual-audio-driver-dev#commands-of-bluecasters-helper)，實驗性） |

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
    ui["bluecaster.exe:<br>視窗與系統匣視窗<br>(GPUI)"]
    src["Windows 音訊:<br>系統回送 / 虛擬裝置 /<br>單一應用程式"]
    subgraph core["bluecaster-core.exe"]
        ctl["系統匣選單 / IPC 伺服器 /<br>CLI (--cli)"] --> svc["核心服務:<br>連線狀態機、編解碼器選擇、<br>設定檔、重新連線"]
        svc --> cap["WASAPI 擷取"]
        cap -- PCM --> enc["編碼器管線"]
        enc --> bt["BTstack"]
    end
    ui <-->|"每位使用者專屬的具名管道"| ctl
    src --> cap
    bt -->|"WinUSB (nusb)"| usb["USB 藍牙介面卡<br>(WinUSB 驅動程式)"]
    usb -. 藍牙 .-> hp["耳機 / 喇叭"]
    svc -->|UAC| drv["bluecaster-driver.exe (提高權限):<br>指派 / 還原介面卡的驅動程式、<br>讀取 Windows 的連結金鑰"]
    drv -->|SetupAPI| usb
```

- **核心不是 Windows 服務。**
  - 核心是已登入使用者的一般處理程序，因為 WASAPI 回送擷取的是該使用者工作階段的音訊。
  - 每個工作階段的 mutex 確保只有一個執行個體。再次啟動核心會開啟視窗。
  - 唯一的例外是 [BlueCaster 服務](integration#the-service-pipe)，這是開發人員模式中的原型功能，讓使用者可以在登入畫面上使用藍牙鍵盤和滑鼠。此時核心由服務執行，音訊的擷取與播放則由使用者工作階段中的工作階段代理程式負責。
- **系統匣屬於核心。**
  - 系統匣圖示的右鍵選單（開啟、裝置、串流與介面卡操作、結束）會立即開啟，不需要啟動視窗。
  - 按一下左鍵會依設定開啟系統匣視窗或主視窗。
- **視窗只負責顯示狀態。**
  - 視窗會先收到核心狀態的快照，之後再收到每一項變更。
  - 關閉視窗或視窗當機，都不會停止音訊。
  - 關閉視窗只是將視窗隱藏，因此從系統匣重新開啟時會立即出現。
- **Linux 和 macOS 與 Windows 有所不同。**
  - 在 Linux 上，只有桌面提供系統匣時，核心才會顯示系統匣圖示。按一下圖示會開啟視窗。圖示和視窗都尚未在實際的 Linux 桌面上測試過。
  - 在 Wayland 上，視窗能否顯示到最前面由桌面決定。按一下系統匣圖示時，核心會將桌面授予的許可（啟用權杖）傳給視窗。如果桌面不提供權杖，視窗可能會留在其他視窗後面。
  - 在 macOS 上，選單列圖示取代了系統匣圖示。從選單列圖示結束 BlueCaster 時，核心也會停止。
  - 在 macOS 上，由視窗處理程序顯示核心的通知並註冊快速鍵，因為 macOS 只允許應用程式使用這兩項功能。登入時啟動、通知與快速鍵尚未在 Mac 上測試。
  - 不加 `--cli` 啟動的 `bluecaster-core` 會持續執行，其他程式可以透過核心的 socket 控制核心。
  - 只有一個核心能擁有這個 socket。啟動第二個核心時，會顯示 BlueCaster 已在執行。
  - `bluecaster-core --quit`、Ctrl+C 與 `SIGTERM` 會停止串流、釋放介面卡並移除 socket。
- **命令列使用同一個核心。** `bluecaster-core.exe --cli` 會在沒有系統匣與 IPC 的情況下執行核心。模擬器測試就是使用這個模式。

## 傳輸：BTstack + WinUSB {#transport-btstack--winusb}

BlueCaster 完全不經過 Windows 藍牙堆疊，而是直接與 USB 藍牙介面卡通訊。

- **WinUSB**：Microsoft 簽署的通用 USB 驅動程式。
- **BTstack**：公開原始碼的藍牙堆疊（非商業授權）。BTstack 在使用者模式下實作 HCI、L2CAP、AVDTP 與 A2DP。

**優點**：
- 不需要驅動程式簽章費用
- 不需要測試簽章模式
- 不需要停用安全開機
- 所有程式碼都在使用者模式下執行（較容易偵錯）

**取捨**：
- 需要一張專用的 USB 藍牙介面卡（與 Windows 內建藍牙分開）
- 介面卡使用 WinUSB 期間，Windows 本身的藍牙無法使用這張介面卡，除非[與 Windows 共用](../shared-radio-dev)（實驗性，開發人員模式）
- 裝置需透過 USB 介面卡掃描（GAP inquiry）找到，或由使用者手動輸入位址

**運作方式**：
1. 使用者在應用程式中（**介面卡 > 替換為 WinUSB 驅動程式**，請參閱 [驅動程式指派](#driver-assignment)）或透過 Zadig，為 USB 藍牙介面卡指派 WinUSB
2. `hci-transport` crate 以 `nusb` 透過 WinUSB 開啟介面卡，並將介面卡作為 HCI 傳輸層接到 BTstack

```mermaid
sequenceDiagram
    participant App as BlueCaster (BTstack)
    participant Ad as USB 介面卡
    participant Sink as 耳機
    App->>Ad: 透過 WinUSB 開啟，<br>HCI reset / 初始化
    opt 介面卡需要韌體
        App->>Ad: 上傳韌體
    end
    App->>Sink: ACL 連線
    Note over App,Sink: 首次連線時進行 SSP Just Works<br>（儲存連結金鑰）
    App->>Sink: L2CAP 通道，PSM 0x0019<br>(AVDTP 信令)
    App->>Sink: AVDTP DISCOVER / GET_CAPABILITIES
    Sink-->>App: 串流端點與編解碼器
    App->>Sink: SET_CONFIGURATION<br>(所選編解碼器)、OPEN、START
    loop 串流期間
        App->>Sink: 透過 L2CAP 傳送 AVDTP 媒體封包
    end
```

### USB 復原步驟 {#usb-recovery-steps}

USB 傳輸層保留了 v1 時實際介面卡所需的復原步驟，讓下一個工作階段面對的是閒置的控制器：

- 開啟介面卡時，重設事件與 ACL 管道
- 事件讀取失敗時重試
- HCI 命令設有逾時
- 關閉介面卡時傳送 HCI Reset（仍在 bootloader 中的控制器除外）

### 在 USB 上執行 BlueCaster 自有的協定堆疊 {#bluecasters-own-stack-on-usb}

BlueCaster 自有的協定堆疊（`bt-stack-host`）使用同一個 USB 傳輸層。在 Windows 以外的系統上，這是唯一的協定堆疊。在 Windows 上，開發時可以用環境變數 `BLUECASTER_STACK=rust` 選用這個協定堆疊。

- **Linux**：傳輸層透過 usbfs 從 Linux 核心的藍牙驅動程式接手介面卡，關閉時再把介面卡交還給該驅動程式。耳機麥克風使用等時傳輸，BlueCaster 內附的 `nusb` 副本加入了對它的支援。
- **macOS**：傳輸層透過 IOKit 存取介面卡。與 Linux 上相同，耳機麥克風使用等時傳輸。麥克風尚未以實際的介面卡測試過。
- **韌體**：`bt-stack` 會在設定控制器之前執行 `bt-chips` 的晶片載入程式。`realtek_common` 涵蓋大多數 Realtek 晶片（RTL8761B 等）。`bt-stack` 會拒絕沒有載入程式的 Realtek 晶片。
- **封包順序**：事件與 ACL 資料經由不同的 USB 端點送達，因此送達的順序可能顛倒。`bt-engine` 會先保留新連結的資料，等到宣告該連結的事件送達為止。
- **LE Audio**：`bt-stack-host` 也支援播放 LE Audio、Auracast 廣播與助聽器（ASHA）音訊。LE Audio 接收器工具也能在這個堆疊上使用。這個部分目前只在模擬器上執行過。`bt-engine` 會依串流控制代碼辨識從 bulk 管道收到的 ISO 資料。

### 透過 Linux 核心的藍牙驅動程式執行 BlueCaster 自有的協定堆疊（Linux） {#bluecasters-own-stack-over-the-kernels-bluetooth-driver-linux}

採用這條路徑時，介面卡仍由 Linux 核心的藍牙驅動程式管理，韌體也由該驅動程式載入。BlueCaster 透過使用者通道模式的原始 HCI socket 與控制器交換 HCI 封包。在這個模式下，控制器由單一程式獨佔使用。

- **輔助程式**：開啟通道需要 `CAP_NET_ADMIN`。只有 `bluecaster-hci-open` 具備這項 capability。BlueCaster 的核心啟動輔助程式時，會把一對 socket 的其中一端當作輔助程式的標準輸入。輔助程式會關閉控制器、開啟通道、放棄 capability、把 socket 交給 BlueCaster 的核心，然後結束。`hci-open-proto` 定義輔助程式的引數，以及輔助程式給 BlueCaster 核心的回覆。
- **韌體**：`bt-stack` 會略過晶片載入程式，因此 Realtek 晶片也能使用。
- **封包**：每次讀取與寫入都傳送一個完整的封包。socket 會拒絕資料超過 1023 位元組的 ACL 封包，因此 `bt-engine` 會把封包控制在這個上限以內。
- **不支援**：語音連結。Linux 核心會接受封包，但不會把封包傳送給介面卡。
- **交還**：socket 關閉後，Linux 核心會把處於關閉狀態的控制器交還給系統，當機後也一樣。正常結束時，BlueCaster 會先重設控制器。當機後，已連線的耳機會維持連線，直到控制器再次開啟。

`bluecaster-emu-test` 的測試群組 `hci-socket` 會以 Linux 核心中的虛擬 USB 介面卡測試這條路徑。測試群組 `usb` 會以同一張虛擬介面卡測試透過 usbfs 的語音連結。

### 在兩條路徑之間選擇（Linux） {#choosing-between-the-two-paths-linux}

`bluecaster-core` 中的 `adapter_way` 會將每張實體介面卡列出一次，並決定開啟的方式。它以執行個體 ID 判斷 Linux 核心的控制器對應到哪個 USB 裝置。不是接在 USB 上的內建控制器，只能透過 Linux 核心的驅動程式使用。

- **自動**：如果 BlueCaster 有權存取該 USB 裝置，而且晶片不需要韌體，就會直接開啟介面卡。如果晶片需要韌體，則會使用 Linux 核心的驅動程式，因為它已經載入韌體。BlueCaster 本身的載入程式尚未在實際硬體上測試。如果只有一條路徑可用，BlueCaster 就會使用該路徑。
- **指定**：設定 `adapter_way`（`direct` 或 `system`）或選項 `--adapter-way` 可以指定其中一條路徑。`--hci-socket hci0` 會略過這項選擇，透過 Linux 核心的驅動程式開啟該控制器。
- **兩條路徑都不可用**：介面卡清單會顯示原因。開始串流時也會失敗，並顯示相同的訊息。
- **重新插拔**：每次啟動協定堆疊時，BlueCaster 都會重新選擇。BlueCaster 以執行個體 ID 記住介面卡，因為 Linux 核心可能會給控制器不同的編號。
- **韌體下載失敗**：BlueCaster 在選擇路徑之前，會先檢查韌體檔案是否存在。如果之後把韌體下載到晶片時失敗，BlueCaster 不會改用另一條路徑。

## Crate 結構 {#crate-structure}

程式碼是一個 Cargo 工作區（儲存庫根目錄的 `Cargo.toml`）。

- **程式庫**：`crates/<layer>/<crate>`，每一層一個資料夾。
- **程式**：`app/src/core`、`app/src/ui`、`app/src/driver` 與 `app/src/hci-open`。
- 內含於專案的 `aptx-adaptive` crate 是 `codec-aptx-adaptive` 的路徑相依項目，不屬於工作區。
- 只有 `*-sys` crate（包括 `win-sys`）與 `crates/vendored` 中的第三方 crate 可以包含 `unsafe` 程式碼。CI 會檢查這條規則。

音訊依下列順序經過各層：audio → codecs → processing → profiles → stack → transport。目前 `cargo tree` 可以確認下列規則：

- transport 中的 crate 不依賴協定堆疊（`btstack-sys`、`bt-host`）。
- processing 中的 crate 也不依賴協定堆疊。
- `vendor-control` 也不依賴協定堆疊。它只透過 `link-api` 中的 trait 與已連線的裝置通訊，兩個協定堆疊都實作了這些 trait。
- `bluecaster-core` 同樣只透過 `bt-api` 呼叫執行中的協定堆疊。`bt-config` 保存協定堆疊啟動時使用的設定。只有 `stack.rs` 會指明是哪一個協定堆疊：Windows 上的 `bt-host`，或 BlueCaster 自有的 `bt-stack-host`。金鑰檔案來自 `bt-store`，HCI 擷取來自 `bt-hci`。
- 協定堆疊不依賴編碼器，也不認識任何編解碼器。協定堆疊透過 `bt-api` 以原始編解碼器資訊的形式接收自己的串流端點與每次設定，並以同樣的形式向上傳遞裝置的能力。
- 協定堆疊不直接或間接依賴任何呼叫作業系統的 crate。啟動時，核心會以 `bt-hci` 中 `TransportSource` trait 的形式將傳輸層交給協定堆疊。

實線箭頭從 crate 指向它所使用的 crate。

```mermaid
flowchart LR
    core["bluecaster-core"] --> api["bt-api / link-api<br>(trait)"]
    vendor["vendor-control"] --> api
    host["bt-host<br>(BTstack)"] -.->|"實作"| api
    own["bt-stack-host<br>(自有協定堆疊)"] -.->|"實作"| api
    own --> run["bt-stack"]
    run --> eng["bt-engine"] --> proto["bt-proto"]
    host --> mq["media-queue"]
    run --> mq
    pipe["pipeline"] --> mq
    host --> hci["bt-hci<br>(TransportSource)"]
    run --> hci
    usb["hci-transport"] -.->|"實作"| hci
```

其他相依關係尚未依循這個順序。例如，`auracast` 使用 `stack` 中的 `bt-api`。

呼叫作業系統的程式碼留在負責該功能的層中：

- platform 層
- audio 層的裝置 crate（`audio-capture`、`audio-render`、`audio-devices`）
- `pcm-link`，也就是兩個處理程序共用的音訊記憶體
- 負責連接介面卡的 `hci-transport`
- 將鍵盤與滑鼠輸入傳給 Windows 的 `input-helper`
- `app/src` 中的程式，以及屬於視窗程式的 `ui-host`

其他 crate 需要作業系統的功能時，透過掛鉤或 trait 取得，由負責該功能的 crate 提供實作。啟動時，`bluecaster-core.exe` 會將 `os-api` 的實作傳給核心，核心再用它設定大多數掛鉤（`os_hooks`）。

`python tools/check_layers.py` 會檢查這些規則，CI 也會執行該指令碼。指令碼中列出了所有例外及其原因。

| 資料夾 | Crate | 工作內容 |
|:--|:--|:--|
| `crates/audio` | `audio-capture` | WASAPI 擷取（`wasapi` crate）：系統回送、虛擬裝置、單一應用程式（處理程序回送）、BlueCaster 自有的虛擬音訊線；在 Linux 上則是 PipeWire 擷取（`pipewire` crate）：預設輸出裝置、BlueCaster 自有的輸出裝置、單一應用程式；在 macOS 上則是 Core Audio 擷取（`cpal` crate）：輸出裝置、輸入裝置或單一應用程式；應用程式清單、測試音、重新開啟已停止的音源（`supervise`） |
| `crates/audio` | `audio-render` | 播放：在輸出裝置上播放耳機麥克風與 A2DP 接收工具的音樂（WASAPI、Core Audio 或 PipeWire）、Linux 上 BlueCaster 自有的麥克風裝置、WAV 檔案、在第二個輸出上播放測試訊號 |
| `crates/audio` | `audio-devices` | 系統的音訊裝置：裝置清單、預設裝置、輸出音量、各應用程式的音量（音量混音程式，僅限 Windows 與 Linux） |
| `crates/audio` | `audio-driver-proto` | 應用程式與 BlueCaster 自有虛擬音訊驅動程式之間的訊息 |
| `crates/audio` | `pcm-link` | 在兩個處理程序之間傳遞 PCM：共用記憶體中的無鎖環形緩衝區，以及喚醒事件 |
| `crates/audio` | `resample` | 在音訊 API 不會自行轉換取樣率的系統上，轉換串流音訊的取樣率。轉換採頻寬限制，並可安全地在音訊回呼中執行 |
| `crates/audio` | `test-signal` | 量測用的測試訊號（音調、掃頻、雜訊、喀噠聲）及其 WAV 檔案 |
| `crates/codecs` | `ldac-sys`、`openaptx-sys`、`fdkaac-sys`、`lhdcv5-sys`、`opus-sys`、`ssc-sys`、`lc3-sys` | 建置 C 編碼器並對外提供；每個程式庫各一個 crate，讓各自的授權維持分離 |
| `crates/codecs` | `ldacdec-sys`、`lhdcv5-dec-sys` | 建置 A2DP 接收工具的 LDAC 與 LHDC V5 解碼器並對外提供 |
| `crates/codecs` | `sbc-voice-sys` | 獨立於協定堆疊建置 BTstack 隨附的編解碼器：SBC 解碼器、mSBC 編碼器與解碼器、CVSD 封包遺失補償 |
| `crates/codecs` | `a2dp-caps` | A2DP 編解碼器及其協商所用的型別（不含編碼器）：編解碼器表（`CodecKind`）、SBC 與 AAC 的 Codec Information 格式、`Negotiate` trait 及其讀取的 `Offer`、設定用的型別、開發人員模式的覆寫值 |
| `crates/codecs` | `codec-api` | 編碼器的共用介面：`Encoder` trait 及其設定與錯誤型別，以及描述元 trait `Codec`；不含任何編解碼器專用內容 |
| `crates/codecs` | `codec-sbc`, `codec-aac`, `codec-aptx`, `codec-aptx-adaptive`, `codec-ldac`, `codec-lhdcv5`, `codec-opus`, `codec-ssc`, `codec-lc3`, `codec-g722` | 每個編解碼器系列一個 crate：該系列的編碼器；A2DP 系列還包含讀取自身 Codec Information 的程式碼（一律編入）和各編解碼器的描述元（`Codec`）。SBC 編碼器是 Bluedroid 編碼器的 Rust 移植版，也用於 SBC XQ 和 FastStream；G.722 以 Rust 撰寫；其他編碼器是安全包裝函式 |
| `crates/codecs` | `codec` | 註冊中心：提供每個編解碼器的協商與描述元（`codec::negotiation`、`codec::descriptor`）、建立編碼器、保存裝置提供的內容（`codec::caps::RemoteCaps`），並選擇編解碼器。每個編解碼器系列都有一個 feature，負責編入該系列的編碼器。關閉 feature 後，BlueCaster 仍會在裝置提供的內容中識別該編解碼器，但絕不會使用 |
| `crates/codecs` | `aptx-adaptive` | 以 Rust 撰寫的 aptX Adaptive 編碼器（內含自 AKS-Logic/aptx-adaptive-linux，MIT） |
| `crates/codecs` | `le-game-codec` | 遊戲模式：LE Audio 遊戲接收器的遊戲編解碼器，包含編碼器與解碼器 |
| `crates/codecs` | `a2dp-sink` | A2DP 接收工具的接收端：將音源傳送的資料拆封並解碼 |
| `crates/processing` | `pipeline` | PCM 環形緩衝區、格式轉換、降混、編碼、媒體酬載、送出節奏控制、ABR |
| `crates/processing` | `media-queue` | 將編碼後的音訊從編碼執行緒交給協定堆疊：媒體封包環狀緩衝區、LE Audio SDU 佇列、連結統計 |
| `crates/processing` | `le-stream` | 編碼執行緒與 LE Audio 程式碼共用的部分：串流的設定（聲道、編解碼器、時序），以及兩者之間傳遞編碼後音訊的佇列 |
| `crates/processing` | `multi-output` | 將一路擷取傳送到多個輸出：使各輸出保持同步的延遲、左右耳各用一個輸出的配對、各輸出共用的位元率 |
| `crates/processing` | `chain-api` | 音訊處理模組的共用介面：一個 trait 用於音訊分配到各輸出之前的空間處理，一個 trait 用於單一輸出的處理，以及在播放期間變更設定的方式 |
| `crates/processing` | `spatial-matrix` | 矩陣混音器（開發人員模式），第一個空間處理模組：為每個輸出混合音源的各聲道，並套用該輸出的延遲、極性、等化器與分頻 |
| `crates/processing` | `dsp`、`speaker-layout` | 等化器、雜訊閘與限幅器；各聲道對應的喇叭以及立體聲降混 |
| `crates/profiles` | `le-audio` | LE Audio：不依賴 BTstack 或 Windows 的邏輯（assigned numbers、LTV、PACS / ASCS PDU、預設組合、CSIP / VCP / MCP / CCP 模型） |
| `crates/profiles` | `auracast` | Auracast 廣播：廣播的設定與音量、透過兩張介面卡傳送 5.1、指示接收器播放廣播的助理 |
| `crates/profiles` | `voice-link` | 耳機麥克風的音訊：將擷取的音訊降混為單聲道供上行使用，以及透過 SCO 酬載傳送的 CVSD / mSBC / LC3-SWB 語音編解碼器。`audio-render` 會在所選的輸出裝置上播放麥克風的聲音，在 Linux 上也可以將麥克風作為輸入裝置提供給應用程式 |
| `crates/profiles` | `lan-audio` | PC 音訊連結：透過區域網路將 PCM 從一台 PC 傳到另一台 PC，經過配對與加密 |
| `crates/profiles` | `hid-types`、`hid-input`、`hid-bridge`、`input-helper` | 鍵盤與滑鼠：將 HID 報告解碼為按鍵與滑鼠事件，再由使用者工作階段中的協助程式傳給 Windows。`hid-types` 提供 `bt-api` 使用的輸入型別。`hid-bridge` 在 Windows 中將遊戲控制器和觸控板顯示為 USB 裝置。 |
| `crates/profiles` | `link-api` | 協定堆疊之上的程式碼與已連線裝置通訊所用的 API：RFCOMM、L2CAP、GATT 與 SDP 各一個 trait，以及其資料型別。`bt-api` 也包含這些內容 |
| `crates/profiles` | `vendor-control` | 耳機廠商自己的控制協定（降噪、等化器、多點連線、電量、編解碼器設定），透過 RFCOMM、傳統 L2CAP 與 GATT 傳輸 |
| `crates/stack` | `btstack-sys` | 以 `cc`（MSVC）建置 BTstack、手寫的 FFI 宣告與安全包裝函式、`btstack_config.h`。BTstack 只能在其 run loop 執行緒上呼叫，這由 `!Send` 的 `Stack` token 強制保證 |
| `crates/stack` | `bt-host` | 在專用執行緒上執行 BTstack，由命令與具型別的事件驅動：GAP、A2DP Source、AVRCP、SDP、供轉送使用的 RFCOMM 通道（`rfcomm.*`）、裝置的 SDP 服務、AFH、執行 `bt-chips` 中的晶片載入程式、晶片探測與晶片指令碼、LE Audio（`le/`） |
| `crates/stack` | `bt-config` | 協定堆疊啟動時使用的設定，不含協定堆疊本身：`HostConfig`、介面卡名稱、AFH 通道原則、媒體排清逾時 |
| `crates/stack` | `bt-api` | 供協定堆疊之上的程式碼使用、不依賴特定協定堆疊的 API：每種角色一個 trait（A2DP 串流、音量和按鍵、語音連結、LE Audio、廣播、助聽器、鍵盤和滑鼠、配對、裝置搜尋、RFCOMM、L2CAP、GATT、SDP）、其資料型別，以及以原始編解碼器資訊表示的 A2DP 串流端點。`bt-host`（`BtHost`）與 `bt-stack-host`（`StackHost`）實作這些 trait |
| `crates/stack` | `bt-store` | 配對檔案：連結金鑰、LE 繫結、從 Windows 取得的 LE 金鑰、協調集、GATT 快取和 HID 描述元。協定堆疊執行時由協定堆疊使用，停止時由核心修改 |
| `crates/stack` | `bt-stack-host` | 以 `bt-api` 提供的 BlueCaster 自有協定堆疊：連線原則、連結金鑰、事件與記錄行 |
| `crates/stack` | `bt-stack` | 在專用執行緒上執行 `bt-engine`，並負責傳輸層、HCI 擷取、計時器與媒體佇列。會先執行 `bt-chips` 的晶片載入程式。也負責執行晶片探測與晶片指令碼 |
| `crates/stack` | `bt-engine` | BlueCaster 自有協定堆疊的狀態機，不含 I/O、執行緒或時鐘：HCI、ACL 連結、L2CAP、SDP、AVDTP source 與 sink、AVRCP、RFCOMM、HFP、HID 主機，以及含 GATT 用戶端、配對與 ISO 串流的 LE |
| `crates/stack` | `bt-proto` | 為 `bt-engine` 編碼與解析藍牙封包：HCI、L2CAP、SDP、AVDTP、AVRCP、RFCOMM、HFP、ATT、SMP、RTP。不保存任何狀態 |
| `crates/transport` | `bt-hci` | 協定堆疊與其 HCI 傳輸之間的約定：封包、USB 控制要求、回到協定堆疊的路徑；HCI 擷取（`.pklg`） |
| `crates/transport` | `hci-transport` | HCI over USB（「H2」），以 `nusb`（WinUSB、macOS 的 IOKit、Linux 的 usbfs）或 BlueCaster 自有的 Windows 驅動程式傳輸；透過 TCP 以 H4 連線到虛擬控制器（`tools/bluecaster-emu`）；以及在 Linux 上，透過 `bluecaster-hci-open` 開啟的原始 socket 傳輸 HCI。也能與系統本身的藍牙協定堆疊共用介面卡（`shared`，實驗性） |
| `crates/transport` | `bt-chips` | HCI 初始化之前的控制器準備：晶片載入程式（`bringup`）、韌體搜尋、晶片探測與晶片指令碼、晶片偵測 |
| `crates/transport` | `hci-socket-sys` | 從 Linux 核心的藍牙驅動程式接手控制器的 Linux 系統呼叫：開啟 socket、關閉控制器、繫結。由 `bluecaster-hci-open` 與測試接收器 `bluecaster-sink` 使用 |
| `crates/transport` | `hci-open-proto` | BlueCaster 的核心傳給 `bluecaster-hci-open` 的引數，以及輔助程式的回覆 |
| `crates/transport` | `driver-proto` | 應用程式與 BlueCaster 自有 USB 驅動程式之間傳遞的訊息 |
| `crates/transport` | `driver-logic` | BlueCaster 自有 USB 驅動程式中不需呼叫 Windows 就能做出的判斷，因此不用驅動程式套件也能測試。只有該驅動程式使用 |
| `crates/transport` | `driver-info` | 以純資料表示 Windows 中有關 USB 介面卡及其驅動程式的資訊：裝置的 ID 和狀態、驅動程式套件的 INF、Zadig 等工具產生的套件、已安裝的驅動程式。由 `win-sys` 讀取，供 `bt-chips` 和核心使用 |
| `crates/platform` | `win-sys` | 沒有 Rust 程式庫的 Win32 API：MMCSS、預設音訊裝置（IPolicyConfig）、WLAN API（AFH）、電源通知、Run 機碼、媒體鍵、管道的 DACL、提高權限、WinUSB 驅動程式指派（SetupAPI），以及 Windows 本身的藍牙（其無線電、已配對的裝置與連結金鑰） |
| `crates/platform` | `mac-sys` | 沒有安全 Rust 程式庫的 macOS API：音訊執行緒的排程、音訊裝置的連接方式與音量、預設裝置、裝置變更通知、共用時鐘、睡眠與喚醒、電源來源、macOS 版本、處理程序的 CPU 時間與執行緒、為處理程序停用 App Nap、Wi-Fi 頻道、選單列中的圖示、強調色、正在錄音的應用程式、錄製應用程式或裝置所播放聲音的 tap、應用程式的通知、在所有應用程式中都有效的快速鍵，以及按下媒體鍵。在其他系統上為空 |
| `crates/platform` | `linux-sys` | 沒有安全 Rust 程式庫的 Linux 服務：提高音訊執行緒的優先順序（透過 D-Bus 使用 RealtimeKit，或直接呼叫 Linux 核心），並透過 D-Bus 處理睡眠與喚醒、與系統配對的裝置、媒體播放器、桌面通知、系統匣圖示和 Wi-Fi 頻率（來自 NetworkManager）。在其他系統上為空 |
| `crates/platform` | `os-api` | 核心需要作業系統提供的功能：每種角色一個 trait（加密檔案、USB 介面卡、Windows 本身的藍牙、Wi-Fi、電源、系統資訊、處理程序、輸入、名稱）及其資料型別 |
| `crates/platform` | `os-host` | 實作 `os-api` 的 trait：在 Windows 上使用 `win-sys`，在 macOS 上使用 `mac-sys`，在 Linux 上使用 `linux-sys`、Linux 核心與 D-Bus |
| `crates/platform` | `ipc` | 核心與視窗共用的通訊協定型別（serde；TypeScript 型別以 `ts-rs` 產生）、訊息的訊框處理，以及供 Linux 與 macOS 使用的 Unix 網域 socket |
| `crates/platform` | `service-trust` | 向 Windows 查詢 BlueCaster 服務的狀態，並檢查管道是否確實屬於該服務 |
| `crates/platform` | `session-host` | 透過單一介面 `SessionHost` 執行與工作階段綁定的工作（裝置清單、擷取、播放），可在核心的處理程序內執行，或透過具名管道在工作階段代理程式（`--session-agent`）中執行 |
| `crates/platform` | `extern-version` | 建置時檢查 `extern/` 中的每個程式庫是否位於 `extern/versions.txt` 列出的提交 |
| `crates/app` | `bluecaster-core`（目錄 `core`） | 狀態機、重新連線、睡眠 / 恢復、設定檔、設定與 v1 移轉、音量同步、輸出靜音、更新檢查、Realtek 韌體下載、接收器測試用戶端、統計資料 |
| `crates/app` | `ui-model` | 不含視窗本身的視窗邏輯：視窗所見的核心狀態、翻譯、格式化與各畫面的規則；全部都能以一般的 `cargo test` 測試 |
| `crates/app` | `ui-host` | 視窗處理程序中與 UI 無關的工作：與核心的連線、應用程式內更新（以 `minisign-verify` 驗證簽章）、服務附加元件、單一執行個體處理與記錄。在 Windows 以外的系統上，沒有服務附加元件，有更新時只會通知，不會安裝 |
| `crates/vendored` | `nusb`、`gpui-pre-windows`、`accesskit-windows` | 經 BlueCaster 修改的第三方 crate，用來取代其 crates.io 版本 |
| `app/src` | `bluecaster-core-exe`（`app/src/core`） | `bluecaster-core.exe`：核心、系統匣（在 `tao` 事件迴圈上使用 `tray-icon`，Linux 上使用 D-Bus）、IPC 伺服器、`--cli` |
| `app/src` | `bluecaster-ui`（`app/src/ui`） | `bluecaster.exe`：以 GPUI（`gpui-kit`）建構的畫面、控制項與佈景主題，以及系統匣視窗。在 macOS 上有選單列圖示（`os/macos`），沒有系統匣視窗；`os/windows` 與 `os/portable` 包含各系統不同的程式碼 |
| `app/src` | `bluecaster-driver`（`app/src/driver`） | `bluecaster-driver.exe`：提高權限的輔助程式。它的 `audio-cable` 命令使用音訊驅動程式工作區中的 `audio-cables` crate（`drivers/bluecaster-audio/cables`） |
| `app/src` | `bluecaster-hci-open`（`app/src/hci-open`） | Linux 上的輔助程式，替 BlueCaster 的核心從 Linux 核心的藍牙驅動程式接手控制器。共用介面卡時，也會開啟 Linux 核心中用於虛擬控制器的裝置節點 |

## 音訊路徑與執行緒 {#audio-path-and-threads}

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    out["系統音訊輸出 (回送 / 虛擬裝置 / 單一應用程式)"]
    out --> cap["capture 執行緒:<br>WASAPI，事件驅動 (通常為 float32，44.1–96 kHz)"]
    cap -->|"無鎖環形緩衝區 (PCM)"| enc["encode 執行緒:<br>轉換、降混、編碼器、媒體酬載 + RTP 標頭、ABR"]
    enc -->|"無鎖環形緩衝區 (封包)"| stack["bt-runloop 執行緒: BTstack → AVDTP → L2CAP → HCI"]
    stack --> usb["hci-transport → WinUSB → USB 藍牙介面卡 → 無線電"]
    usb -.-> hp["耳機 / 喇叭"]
```

| 執行緒 | 優先順序 | 工作 |
|:-------|:---------|:-----|
| capture | MMCSS "Audio" | 讀取 WASAPI；無聲的區段以靜音填補 |
| encode | MMCSS "Pro Audio" | 將 PCM 轉換為編碼器接受的格式，以完整的編碼器區塊為單位編碼（剩餘部分留待下一輪），並將訊框打包成媒體酬載；每輪約 10 ms，讓封包平均送出 |
| bt-runloop | -- | BTstack 的 run loop；每當 L2CAP 可以傳送時，就送出佇列中的封包。每次有封包加入佇列時，傳送佇列（64 個封包）會從最舊的開始，捨棄已等待 100 ms（介面卡不捨棄封包時為 350 ms）的封包。只有媒體通道的封包可清除（flushable）：介面卡會捨棄未能在 100 ms 內送達的封包 |
| USB | -- | WinUSB 傳輸：每個 IN 管道（事件、ACL 資料）上同時有三個讀取在進行，另有一個命令寫入者與一個 ACL 資料寫入者（同時最多 8 個傳輸） |
| core | Normal | 狀態機、IPC（tokio；RFCOMM 轉送的各連線佇列）、設定、統計資料（4 Hz）、更新檢查 |

- **不配置記憶體、不取得鎖**：串流開始後，音訊路徑不會配置記憶體，也不會取得任何鎖。
- **統計資料**：原子計數器，核心每秒讀取四次。
- **存取 BTstack**：BTstack 並非執行緒安全，因此其他執行緒會把命令送到 bt-runloop 執行緒上執行。

### Linux 上的執行緒優先順序 {#thread-priority-on-linux}

上表列出的是 Windows 上的優先順序。在 Linux 上，每個音訊執行緒啟動時都會要求較高的優先順序。`linux-sys` 會依序嘗試下列方法，並採用第一個成功的方法：

1. 由 RealtimeKit 授予即時優先順序。RealtimeKit 是大多數桌面環境內建的系統服務，只適用於在本機登入的使用者，不適用於透過 SSH 登入的使用者。
2. 直接設定即時優先順序。適用於 root，以及限制（`ulimit -r`）允許的使用者。
3. 由 RealtimeKit 設定 nice 值 -11。
4. 直接設定相同的 nice 值，前提是使用者的限制（`ulimit -e`）允許。

如果所有方法都失敗，執行緒會維持一般優先順序。每種結果在記錄中只會顯示一次。

| 執行緒 | 即時優先順序 |
|:--------|:-------------------|
| 編碼、藍牙協定堆疊、USB 傳輸、HCI socket | 20 |
| 擷取（僅填補無聲的區段）、測試音、從另一台 PC 接收的聲音 | 15 |
| PC 音訊連結的網路執行緒 | 無，僅使用 nice 值 |

- **擷取的聲音**由 PipeWire 的執行緒送達，該執行緒的優先順序由 PipeWire 設定。
- **失控的執行緒**：如果某個即時執行緒連續占用 CPU 達 150 ms，`linux-sys` 會將 BlueCaster 的所有音訊執行緒恢復為一般優先順序。聲音會繼續播放，系統的其他部分也能維持回應。

## 核心與 IPC {#core-and-ipc}

視窗透過使用者的具名管道 `\\.\pipe\bluecaster-<user SID>` 與核心通訊。管道的 DACL 只允許該使用者存取。訊息是附有長度前置碼的 JSON 訊框。

在 Linux 與 macOS 上，核心透過只有該使用者能開啟的 Unix 網域 socket 提供相同的訊息。路徑請參閱 [整合 (IPC)](integration#socket)。

### 連線順序 {#connection-sequence}

視窗的連線方式與其他用戶端相同。交握、事件與要求請參閱[整合 (IPC)](integration#handshake)。

- 如果核心回應 `reject`，視窗會告知兩個程式的版本不同。
- 如果視窗漏掉了某個修訂編號，視窗會重新取得快照。

### 錯誤、訂閱與其他用戶端 {#errors-subscriptions-and-other-clients}

- **其他程式** 也使用同一條管道或同一個 socket，請參閱 [整合 (IPC)](integration)。
- **錯誤** 是附有參數的代碼（例如 `adapter.driver_missing`），而不是文字。視窗會將代碼翻譯，並在訊息旁顯示解決方法。
- **高頻率的資料**（連線品質、記錄）只會在某個畫面訂閱時才傳送。

### 連線狀態機 {#connection-state-machine}

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Connecting: 開始
    Connecting --> Streaming: 串流已開始
    Connecting --> Idle: 已停止
    Connecting --> Error: 初始化 / 連線 /<br>編解碼器失敗
    Streaming --> Reconnecting: 連線中斷
    Reconnecting --> Streaming: 已重新連線
    Reconnecting --> Error: 重新連線失敗
    Reconnecting --> Idle: 停止
    Streaming --> Idle: 停止
    Error --> Connecting: 再次開始
```

| 情況 | 嘗試次數 |
|:----------|:---------|
| 連線失敗 | 最多 3 次 |
| 連結中斷：耳機超出範圍 | 立即嘗試 3 次，之後約 9 分鐘內再嘗試 10 次。開發人員模式中有一項設定可以變更後續的嘗試 |
| 連結中斷：耳機關閉後又重新連線 | 最多 3 次 |
| 藍牙堆疊重新啟動後的連結中斷（睡眠後，或介面卡停止運作後） | 最多 10 次 |

如果耳機已關閉或切換到其他裝置，BlueCaster 不會嘗試連線，因為這樣可能會把耳機從手機搶過來。BlueCaster 會等待耳機自行重新連線。

電腦進入睡眠時，核心會停止 BTstack，不把中斷的連結計為失敗。電腦恢復後，核心會重新連線。

## 驅動程式指派 {#driver-assignment}

Windows 8 以上內建由 Microsoft 簽署的 WinUSB 驅動程式（`winusb.inf`）。`bluecaster-driver.exe` 透過 SetupAPI，執行與裝置管理員「更新驅動程式 > 讓我挑選 > WinUsb Device」相同的動作：

1. 以裝置執行個體 ID 開啟介面卡。
2. 在介面卡的 `Device Parameters` 中寫入 `DeviceInterfaceGUIDs` 值，讓 WinUSB 為介面卡註冊裝置介面。
3. 選取 `%SystemRoot%\INF\winusb.inf` 的「WinUsb Device」型號，並以 `DiInstallDevice` 安裝。
   - 內建驅動程式已經簽署，因此不會安裝任何憑證。
   - 相較之下，Zadig / libwdi 會以自我簽署的憑證簽署產生的 INF。
4. **還原**：移除裝置（`DiUninstallDevice`）並重新列舉。
   - Windows 接著會再次選擇排名最高的驅動程式（通常是 `BthUSB` 或廠商的驅動程式）。
   - 介面卡先前使用的驅動程式會記錄在設定資料夾中（`adapters\driver\`），並在還原後與結果比對。
   - `restore --records <folder>` 會在一次提高權限的執行中，還原所有已記錄的介面卡。解除安裝程式在詢問使用者後會使用此功能。

**提高權限**：
- 核心絕不會以系統管理員身分執行。
- 進行指派或還原時，核心會以 UAC 提示（`ShellExecuteEx` "runas"）啟動輔助程式，並讀取輔助程式的 JSON 結果。
- 列出介面卡及其驅動程式不需要提高權限。

**BlueCaster 自有的驅動程式**（實驗性，開發人員模式）：
- `assign --method driver` 會在介面卡上安裝 BlueCaster 自有的驅動程式，而不是 WinUSB。未加上 `--method` 時，輔助程式會指派 WinUSB。
- 驅動程式套件必須位於 `bluecaster-driver.exe` 旁邊的 `driver` 資料夾。目前還沒有任何版本包含這個套件，因此指派會失敗，並傳回 `driver_package_missing`。
- 兩種驅動程式的**還原**方式相同。
- 這個驅動程式及其目前狀態，請參閱[開發人員筆記](../driver-method-dev)。

```mermaid
sequenceDiagram
    participant Core as bluecaster-core
    participant Drv as bluecaster-driver（提高權限）
    participant Win as Windows (SetupAPI)
    Core->>Drv: 透過 UAC 提示啟動
    alt 指派
        Drv->>Win: 在 Device Parameters<br>寫入 DeviceInterfaceGUIDs
        Drv->>Win: 安裝 winusb.inf（WinUsb Device）
    else 還原
        Drv->>Win: 移除裝置並重新列舉
        Win->>Win: 重新選擇最合適的驅動程式
    end
    Drv-->>Core: 結果（JSON）
```

## 主要模組 {#key-modules}

### 編解碼器選擇 (`codec::caps`) {#codec-choice-codeccaps}

`codec::caps` 會讀取遠端提供的內容，決定要以哪種編解碼器、取樣率與品質串流。

```mermaid
flowchart TD
    mode{"設定檔中的編解碼器"} -->|"自動"| pick["以「自動」選擇的<br>編解碼器串流"]
    mode -->|"指定的編解碼器"| offers{"裝置是否提供<br>該編解碼器？"}
    offers -->|"是"| use["以所選的編解碼器串流"]
    offers -->|"否"| forced{"仍在卡片上選擇了它？<br>（codec_forced）"}
    forced -->|"是"| use
    forced -->|"否（設定檔或 --fallback）"| pick
    forced -->|"否（命令列）"| err["回報錯誤"]
```

- **遠端的能力**：解析標準的 SBC 與 AAC 元素，以及廠商編解碼器。
  - 兩種 Vendor ID 下的 aptX LL 都能辨識。
  - aptX Adaptive 可辨識 R1 與 R2 接收端，且僅在支援 48 kHz 立體聲時可用。
- **選擇編解碼器**：「自動」會選用遠端提供的編解碼器中音質最高的一個。
  - 遠端未提供、但仍在卡片上選擇的編解碼器（設定檔的 `codec_forced`）仍會照樣要求，不改用其他編解碼器（`RemoteCaps::forcing`）。
  - 卡片提供的選項多於遠端所列的編解碼器（`unlisted_options`），則依 `RemoteCaps::unlisted` 設定。
- **自動選擇設定**（`auto_codec`，**編解碼器 > 自動選擇支援的音質最高的編解碼器**）：開啟此設定時，每個 A2DP 設定檔都以「自動」及其預設設定串流。
  - 自 schema 5 起，這是適用於所有裝置的單一設定。
  - 為裝置選擇的編解碼器會保留在設定檔中，供關閉此設定時使用。
- **編解碼器順序**：依照使用者拖曳裝置卡片排出的順序（設定檔的 `codec_order`；`codec::AutoOrder`，空白表示依音質由高到低）。
  - 這個順序決定「自動」的選擇，以及所選編解碼器的替代選擇，自動選擇開啟時亦同。
  - FastStream、Opus 05 與 SSC 永遠不會成為「自動」的選擇或替代選擇。
- **aptX 系列的取樣率**：從遠端公告的取樣率中選擇 44.1 或 48 kHz。擷取的音訊由 WASAPI 重新取樣。
  - aptX Adaptive 使用 48 kHz。選擇 96 kHz、品質為高，且接收端為 R2 並列出 96 kHz 時，則使用 96 kHz。
- **取樣率設為「自動」**（自動選擇開啟時亦同）：要求 48 kHz。若接收端未列出 48 kHz，則由各編解碼器的選擇邏輯，從接收端列出的取樣率中選出最佳者（issue #86：不是列出的最高取樣率，也不是 Windows 的混音取樣率）。
- **品質**：將設定檔的品質對應到編解碼器提供的等級（`Quality::for_codec`，issue #86）：

  | 編解碼器 | 品質 |
  |:------|:----------|
  | LDAC | 高 / 中（`sq`）/ 低（`mq`） |
  | LHDC V5 | 高 / 中高（`mhq`）/ 中（`sq`）/ 低（`mq`） |
  | aptX Adaptive | 高 / 低延遲 |
  | 其他所有編解碼器 | 高（裝置接受的最高位元率） |

  編解碼器已不再提供的品質（aptX Adaptive 的標準 / 行動、AAC 的較低等級）會以高執行。
- **記錄的能力**：對於裝置提供的每種編解碼器，`codec::caps` 會記錄裝置列出的內容（`KnownCodecs.caps`：取樣率、位元深度、最大位元率；`RemoteCaps::listed_*`）。編解碼器設定因此只提供這些值。SBC 的 bitpool 範圍原本就有記錄。

<details markdown="1">
<summary>從 2.0.2 搶先版升級</summary>

2.0.2 的搶先版對所有裝置使用同一個編解碼器順序，即 settings.json 的 `auto_order`。這項設定現已忽略。

</details>

### 藍牙主機 (`bt-host`) {#bluetooth-host-bt-host}

**職責**：

- **堆疊**
  - 在專用執行緒上，以 USB（或 TCP）HCI 傳輸層執行 BTstack
  - 註冊串流端點：廠商編解碼器（LDAC、aptX HD、aptX、aptX LL、LHDC V5、FastStream、Opus、Opus 05、aptX Adaptive、SSC），加上 SBC（SBC XQ 也使用）與 AAC，共 12 個。BTstack 的上限（`MAX_NR_AVDTP_STREAM_ENDPOINTS`）更高，以便供 A2DP 接收工具使用，並同時連接更多耳機
  - 註冊 SDP 記錄：A2DP Source、AVRCP Controller、AVRCP Target，以及 HFP Audio Gateway（僅用於電量，該設定開啟時）
- **連線**
  - 管理 SSP 配對（Just Works、General Bonding；保存連結金鑰）
  - 連線逾時後拆除半開的連線，讓重試能正常進行
  - 重試失敗的連線（最多 3 次），並區分失敗原因：沒有回應、連結沒有資料、遠端結束連結、驗證
  - 捨棄裝置已不認得的連結金鑰並重新配對
  - 用於裝置掃描的 GAP inquiry
- **音訊控制與連線品質**
  - AVRCP 絕對音量與耳機按鈕
  - AFH 主機通道分類，以及供連線品質畫面使用的 RSSI / AFH 讀數
- **韌體載入**
  - BTstack 的晶片組驅動程式負責載入大多數 Realtek 晶片，以及韌體資料夾中的 Broadcom `.hcd` 檔案
  - `bt-chips` 中的載入程式涵蓋 Intel、MediaTek、Qualcomm（包括 AR30xx）、Broadcom Windows 驅動程式中的修補檔，以及只有 Realtek 的 Windows 驅動程式才附有韌體的 Realtek 晶片（`realtek_btnic`）。`bt-host` 在自己的執行緒上執行這些載入程式
  - 介面卡啟動期間，**介面卡** 畫面會顯示載入進度
- **開發人員模式**
  - 晶片探測：介面卡對標準讀取命令的回應，以 JSON 報告存於 `logs\probe\`
  - 晶片指令碼：以文字撰寫、在使用 WinUSB 的介面卡上執行的請求
  - 已連線裝置列出的 SDP 服務
- **HCI 擷取**（`.pklg`），在連線途中開始擷取時，也會包含連線建立過程

**使用的主要 BTstack API**：
- `a2dp_source_create_stream_endpoint()` — 註冊編解碼器端點
- `a2dp_source_establish_stream()` — 連線到 A2DP 接收端
- `a2dp_source_set_config_other()` — 設定廠商專屬編解碼器
- `a2dp_source_stream_send_media_payload_rtp()` — 傳送附 RTP 標頭的編碼音訊（LDAC、aptX HD、AAC、SBC、SBC XQ、LHDC V5、Opus）
- `a2dp_source_stream_send_media_packet()` — 傳送不含 RTP 標頭的原始媒體封包（aptX、aptX LL、FastStream），或帶有 BlueCaster 自己 RTP 標頭的媒體封包（aptX Adaptive）

### 音訊擷取 (`audio-capture`) {#audio-capture-audio-capture}

在 Windows 上，`audio-capture` 使用 Windows Audio Session API：

- **來源**：預設輸出裝置的系統回送、所選（虛擬）裝置的回送，或單一應用程式及其子處理程序的處理程序回送（Windows 10 組建 19041 以上）
- **格式**：提供裝置共用模式的混音格式（通常為 float32）。管線會將這個格式轉換為編碼器所需的格式。
- **應用程式模式**：等待應用程式啟動，並在應用程式重新啟動後繼續擷取
- **在 macOS 上**（`src/macos/`）：透過 Core Audio（`cpal` crate）擷取。擷取輸出裝置或應用程式需要 macOS 14.6 或更新版本。
  - 應用程式模式透過 Core Audio 的 tap 錄製該應用程式各個處理程序的聲音，並隨處理程序的啟動與結束自動更新。應用程式套件內的輔助程式也屬於該應用程式。
  - 同時具備輸入的輸出裝置透過 `mac-sys` 的 tap 錄製，因為 `cpal` 會改為錄製麥克風。
  - 這兩種 tap 都尚未在 Mac 上測試過。
- **在 Linux 上**（`src/linux/`）：透過 PipeWire（`pipewire` crate）擷取。
  - 應用程式模式會將該應用程式的所有 PipeWire 串流連接到擷取串流。應用程式的聲音仍會在其自己的輸出裝置上播放。
  - 系統回送會錄製預設輸出裝置，預設裝置變更時也會跟著切換。
  - 虛擬裝置是 BlueCaster 自有的虛擬音訊裝置（僅喇叭）。這個裝置就是擷取串流本身，因此只在擷取期間存在，也不需要驅動程式。用途相同的 [Windows 驅動程式](../virtual-audio-driver-dev) 正在開發中。
  - PipeWire 會把聲音轉換成要求的取樣率，並在自己的即時執行緒上以 float32 提供。
- **應用程式音量**（`audio-devices`）：與 Windows 的音量混音程式一樣，設定預設輸出上各應用程式的音量與靜音。在 Linux 上，則會設定該應用程式的 PipeWire 串流在所有輸出上的音量。
  - 工作階段的音量會套用到回送擷取。
  - 即使核心在系統回送串流期間將該輸出靜音（`bluecaster-core::mute_output`），這一點仍然成立。

### 音訊播放 (`audio-render`) {#audio-playback-audio-render}

- **在 Windows 上**，透過 WASAPI 以共用模式播放。取樣率由 Windows 轉換。
- **在 macOS 上**（`src/macos/`），透過 Core Audio（`cpal` crate）以裝置目前的取樣率播放。取樣率由 BlueCaster 轉換。
- **在 Linux 上**（`src/linux/`），透過 PipeWire（`pipewire` crate）播放。取樣率由 PipeWire 轉換。
  - 如果沒有選擇裝置，一律在目前的預設輸出裝置上播放。
  - 耳機麥克風的聲音會送到專用的輸入裝置 **BlueCaster Microphone**。這個裝置就是播放串流本身，因此只在麥克風開啟期間存在，也不需要驅動程式。
  - 沒有應用程式從這個裝置錄音時，BlueCaster 仍會持續讀取麥克風的聲音並捨棄。因此，應用程式開始錄音時，收到的是當下的聲音。
  - 播放功能目前只在使用無聲裝置的 PipeWire 工作階段中測試過，尚未在有音效卡的桌面系統上測試。

### 廠商協定 (`vendor-control`) {#vendor-protocols-bluecaster-corevendor}

有些耳塞式耳機必須由廠商的 App 透過耳機本身的 RFCOMM 服務切換模式後，才會提供某種編解碼器或位元率。各廠商的模組會透過 BlueCaster 的連結執行相同的切換。

這些模組位於 `vendor-control` crate，`bluecaster-core` 將其重新匯出為 `vendor`。這個 crate 中也有不切換編解碼器的模組。這些模組為 AirPods、Samsung、Bose、Sennheiser、Pixel Buds、realme、Xiaomi、1MORE、TOZO、Jabra、Jieli、Baseus、Haylou、Shokz、JBL 與 Bowers & Wilkins 提供噪音控制、等化器、多點連線或電量功能。

模組辨識耳機的方式：

- **Device ID 記錄**：依記錄中的製造商 ID 判斷。
- **沒有記錄**：如果耳機列出只有該廠商耳機才提供的服務，就視為該廠商的耳機。
- **記錄中是晶片製造商的 ID**：對於 vivo、Sony、Nothing、Soundcore、Edifier、Sennheiser、realme 與 Xiaomi，不論 Device ID 寫的是哪家製造商，都以廠商本身的服務為準（`Vendor::service_over_device_id`、`Vendor::claim`）。OPPO 只要有 Device ID，就以 Device ID 為準。
- **沒有已知的 ID**：對於 SoundPEATS、QCY 與 Moondrop，只有在 **開發者 > 串流 > 廠商** 選擇 **一律** 時，才會啟用編解碼器切換。這些模組在寫入任何設定之前，會先檢查裝置本身的回應。
- **探測**：如果 Device ID 與服務都無法指出製造商，噪音控制會依序詢問部分製造商的模組（`probe.rs`）。每個模組只傳送一個不會變更任何設定的讀取請求，並且只在回應符合該製造商的格式時才繼續。
- **絕不依裝置名稱判斷**，因為使用者可以變更名稱。

每次連線時，核心都會記錄 Device ID（`vendor::device_id_text`，會標示出晶片製造商的 ID），以及裝置列出了哪些製造商本身的服務（`vendor::makers_by_service`）。開發人員模式會在 **無線電** 分頁的裝置卡片上顯示 Device ID（`RemoteChip.device_id`），讓使用者可以回報尚未得知的 ID。

表格中從 Sony 開始以下的每個模組：

- 只在開發人員模式下執行，而且尚未在實際耳機上試過
- 使用表格下方說明的通用編解碼器切換機制

這些模組與華為的模組，只在設定檔中選擇了特定編解碼器時執行，「自動」時一律不執行。

| 廠商 | 執行時機 | 模組的作用 |
|:-------|:----------|:---------------------|
| **華為 / 榮耀** | 設定檔要求 LDAC，但耳機沒有列出 LDAC 時 | 開啟耳機的「音質優先」模式並重新連線。如果仍然沒有出現 LDAC，而且耳機原本關閉此模式，模組會再將其關閉 |
| **OPPO** | LHDC V5 串流時（手動選擇或由「自動」選擇） | 向耳機要求一次 Hi-Res，並重新連線一次，讀取耳機之後列出的內容。結果會與裝置的編解碼器一起記錄（`device_codecs.json`），直到 `device.forget_codecs` 將其清除。如果 Hi-Res 沒有帶來任何改變，而且耳機原本關閉 Hi-Res，模組會再將其關閉 |
| **vivo / iQOO** | 介面卡可以串流 LE Audio 時，在 [LE Audio 檢查](#le-audio-check) 之前執行。即使 Device ID 寫的是其他製造商，也以 vivo 本身的服務為準（TWS 5 Pro 的 Device ID 是其晶片製造商 Bestechnic） | 開啟遊戲模式，因為耳機只有在此模式下才提供 LE Audio。如果檢查後沒有發現 LE Audio，而且耳機原本關閉遊戲模式，模組會再將其關閉。如果耳機在 BlueCaster 中使用 LE Audio，模組會讓遊戲模式保持開啟 |
| **Sony** | 設定檔要求 LDAC，但耳機沒有列出 LDAC 時 | 將連線模式設為音質優先，然後重新連線。耳機可能會因為這項變更而重新啟動，因此最多嘗試 15 秒。如果仍然沒有出現 LDAC，模組會還原先前的模式 |
| **Nothing / CMF** | 設定檔要求 LDAC 或 LHDC V5，但耳機沒有列出該編解碼器時 | 將高解析度編解碼器設定切換為該編解碼器，然後重新連線。耳機可能會因為這項變更而重新啟動，因此最多嘗試 15 秒。已知沒有該編解碼器的型號不會變更。如果仍然沒有出現該編解碼器，模組會還原先前的值 |
| **Soundcore** | 設定檔要求 LDAC，但耳機沒有列出 LDAC 時 | 開啟耳機的 LDAC 設定並重新連線，做法與 Sony 模組相同。如果仍然沒有出現 LDAC，模組會再將此設定關閉。服務 UUID 的最後幾位數因型號而異，因此模組只比對 UUID 的前綴，並開啟耳機 SDP 記錄中列出的 UUID |
| **EarFun** | 設定檔要求 LDAC、aptX、aptX HD 或 aptX Adaptive，但耳機沒有列出該編解碼器時 | 透過耳機的序列埠服務讀取編解碼器設定，並寫入能讓耳機提供該編解碼器的值（LDAC 或 aptX 系列）。耳機會因為這項變更而重新啟動。與 Sony 相同，串流會重新連線；如果仍然沒有出現該編解碼器，模組會還原先前的值。許多裝置都有序列埠服務，因此如果裝置沒有以 EarFun 的格式回應讀取請求，模組就不會寫入 |
| **Technics** | 設定檔要求 LDAC，但耳機沒有列出 LDAC 時 | 讀取耳機回報的型號，只有已知的 Technics 型號才會繼續。控制服務屬於晶片製造商，其他廠商的耳機會把相同的命令用於其他用途。接著將連線模式設為支援 LDAC 的模式。多點連線設定只會讀取：如果允許連線三部裝置，模組不會寫入任何設定 |
| **Edifier** | 設定檔要求 LDAC，但耳機沒有列出 LDAC 時 | 透過 Edifier 本身的服務（或序列埠服務）開啟 LDAC 設定，支援 Edifier 的兩種封包格式。之後耳機可能只接受 LDAC，因此如果沒有出現 LDAC，模組會再將此設定關閉 |
| **Audio-Technica** | 設定檔要求 LDAC，但耳機沒有列出 LDAC 時 | 在採用 Realtek 晶片的型號上，將編解碼器偏好設為 LDAC。如果仍然沒有出現 LDAC，模組會還原先前的偏好。在採用其他晶片的型號上，模組只會讀取 |
| **UGREEN** | 設定檔要求 LDAC，但耳機沒有列出 LDAC 時 | 透過序列埠服務開啟 Hi-Res 設定，但必須先讀取到總和檢查碼正確的狀態。模組還原此設定時，如果耳機先前因此關閉了雙裝置連線與遊戲模式，也會重新開啟這兩項功能 |
| **Cambridge Audio** | 設定檔要求 LDAC，但耳機沒有列出 LDAC 時 | 先讀取耳機已啟用的編解碼器清單，再以 Cambridge Audio 本身的 GAIA vendor ID 將 LDAC 加入清單。絕不會移除其他編解碼器。在這些耳機上，開啟 LDAC 會關閉多點連線；模組不會寫入多點連線設定。如果沒有出現 LDAC，模組只會移除 LDAC |
| **FiiO** | 設定檔要求 LDAC、aptX、aptX HD 或 AAC，但接收器沒有列出該編解碼器時 | FiiO Control 會關閉所有未勾選的編解碼器，因此模組會將該編解碼器加入接收器的編解碼器清單。模組絕不會移除編解碼器；如果仍然沒有出現該編解碼器，則會還原先前的清單。只有模組認得裝置類型的接收器才會變更，其他接收器只會讀取 |
| **SoundPEATS** | 設定檔要求 LDAC，但耳機沒有列出 LDAC 時。沒有已知的 ID：僅限 **一律** | 透過序列埠服務開啟 LDAC 設定，但僅限耳機回報的韌體字串符合 SoundPEATS 的格式時。如果多點連線已開啟，模組不會寫入任何設定 |
| **QCY** | 設定檔要求 LDAC，但耳機沒有列出 LDAC 時。沒有已知的 ID：僅限 **一律**。需要使用介面卡的 LE 功能（開啟 LE Audio 或助聽器） | 耳機的 LE 廣播中帶有傳統藍牙位址，模組藉此找到耳機，再透過 GATT 開啟 LDAC 設定 |
| **Moondrop** | 設定檔要求 LDAC，但耳機沒有列出 LDAC 時。沒有已知的 ID：僅限 **一律** | 以 App 的編解碼器設定開啟 LDAC，但僅限耳機的功能清單中有 Moondrop 的編解碼器功能時 |

**開發者 > 串流 > 廠商** 可設定各模組的執行時機（自動、一律、不使用），並提供該廠商自己的選項。

較新的模組不在串流中加入專用的程式碼，而是接到同一個通用步驟：一個帶有 `CodecSwitch` 的 `Vendor` 項目（其設定能帶來的編解碼器、`ask`、`set_back`）。串流會詢問第一個能切換到設定檔所選編解碼器的製造商。如果設定沒有帶來該編解碼器，或原本就已開啟，串流會將該編解碼器記錄下來（`device_codecs.json` 中的 `switch_asked`），以免每次連線都詢問耳機。標示為 `untested` 的模組只在開發人員模式下執行。

#### 傳統藍牙裝置的 LE Audio 檢查 (`le_gatt_check`) {#le-audio-check}

有些耳機支援 LE Audio，卻不會在廣播中表明。如果 BlueCaster 在與傳統藍牙裝置配對時也取得了 LE 金鑰，就會在第一次開始串流之前檢查裝置是否支援 LE Audio：

- BlueCaster 透過 LE 連線並讀取 GATT 服務。如果裝置列出 PACS 與 ASCS，BlueCaster 會為裝置加入 LE Audio 的部分，並與傳統藍牙的部分儲存為同一個裝置。
- 結果會記錄在 `device_codecs.json` 中，因此每次配對只會檢查一次。檢查失敗時，會在之後連線時重試，總共最多 3 次。

如果所選的編解碼器無法使用而改用其他編解碼器，而且 Device ID 或製造商本身的服務指出，該製造商的 App 可能會隱藏該編解碼器（`vendor::APP_HINTS`），**首頁** 會在該串流播放期間顯示應檢查哪個 App。在其他頁面上，編解碼器的警告標記會指出該 App。這項提示不需要廠商協定，對所有使用者都有效。

### 配對 (`link_keys`、`win-sys::bt_keys`) {#pairings-link_keys-win-sysbt_keys}

- **連結金鑰** 保存在 `link_keys.txt`。
- **從 Windows 匯入**：新增裝置時，核心可以匯入 Windows 藍牙為 BlueCaster 現在使用的介面卡所保存的金鑰。
  - 由 `bluecaster-driver.exe windows-keys` 讀取（一次 UAC 提示）。
  - BlueCaster 已有的金鑰會保留。
  - 匯入的音訊裝置會以 Windows 中的名稱儲存。
- **開發人員模式** 會顯示裝置的連結金鑰，以及裝置列出的 SDP 服務。

#### 金鑰檔案加密 {#key-file-encryption}

- `pairing\` 中的金鑰檔案（連結金鑰、LE 綁定資訊、協調集、從 Windows 匯入的 LE 金鑰、被取代的 Windows 金鑰）會以 DPAPI 依 Windows 使用者加密（`win-sys::dpapi`）。
- 其他使用者無法讀取這些檔案，複製到其他電腦後也無法讀取。
- 舊版本的明文檔案會被讀取，並以加密形式重新寫入。
- 在 Linux 和 macOS 上，BlueCaster 會使用儲存在桌面金鑰圈或 macOS 鑰匙圈中的金鑰加密這些檔案（`os-host::secret_store`）。如果 Linux 系統沒有金鑰圈，這些檔案會維持明文，但只有該使用者可以讀取。
- 無法解密的檔案會保留為 `<name>.undecryptable`，對應的裝置則需重新配對。
- BTstack 的 LE TLV 由 BlueCaster 自行保存（`bt-store` 的 `TlvFile`，內容與 `btstack_tlv_windows` 寫入的相同）。
- 還原時由提高權限的輔助程式讀取的 `keys_for_windows.json` 仍為明文，因為輔助程式可能以另一位系統管理員的身分執行。輔助程式結束後，這個檔案會被刪除。

### 音訊編碼器 {#audio-encoders}

| 編碼器 | 程式庫 | 位元率 | 特色 |
|---------|---------|---------|----------|
| LHDC V5 | lhdcv5-enc（AOSP 編碼器的 C 語言移植版） | 400/500/900/1000 kbps（低/中/中高/高），不超過接收端列出的最大值，ABR 160–400 kbps | 16/24 位元、5 ms 訊框、2 位元組媒體酬載標頭、RTP 標頭；接收端有列出時支援低延遲（每 10 ms 而非 20 ms 編碼一次；ABR 關閉時，另加下文的佇列保護） |
| LDAC | libldac (AOSP) | 330/660/990 kbps | 高/中/低（HQ/SQ/MQ）模式、ABR |
| aptX Adaptive | aptx-adaptive（AKS-Logic/aptx-adaptive-linux 的純 Rust 編碼器，MIT） | 高 427 kbps、低延遲 265 kbps（R2 接收端：270）；ABR 降至 364/318（R2：270/204） | 48 kHz 立體聲（選擇 96 kHz 時，對列出 96 kHz 的 R2 接收端於高品質使用 96 kHz：646/340/255 kbps）、24 位元；每個媒體封包一個編解碼器封包，前面加上 BlueCaster 自己的 RTP 標頭；高品質時使用 ABR；「自動」將它排在 LHDC V5 與 LDAC 之後 |
| Opus | libopus 1.6.1 | 256 kbps（立體聲；單聲道為一半） | Android 的 A2DP Opus：48 kHz、20 ms 訊框（接收端只支援 10 ms 時使用 10 ms）、以媒體酬載大小為上限的受限 VBR、每個封包一個訊框、1 位元組媒體酬載標頭、RTP 標頭 |
| SSC | ssc-enc（開放原始碼的 SSC 編碼器，以 libopus 1.1 的 CELT 為基礎） | 192 kbps（96 kHz：584）；ABR 降至 128/88（96 kHz：291/152）；接收端未設定「不限位元率」旗標時，最高 128 | Samsung Scalable / Seamless Codec：44.1/48 kHz 16 位元、48 kHz 24 位元、96 kHz 24 位元，立體聲；每個訊框 864 個樣本，帶有標示位元率的 4 位元組標頭；每個封包一個訊框（291 與 152 kbps 時為兩個）、沒有媒體酬載標頭、RTP 標頭的時間戳記以封包為單位計數 |
| aptX HD | libopenaptx | 529/576 kbps | 24 位元輸入、固定位元率、RTP 標頭 |
| aptX | libopenaptx | 352/384 kbps (44.1/48 kHz) | 16 位元立體聲、無 RTP 標頭 |
| aptX LL | libopenaptx | 352/384 kbps | 約 32 ms 延遲、無 RTP 標頭、封包 ≤ 約 7.5 ms |
| AAC | fdk-aac | 最高 256 kbps（不超過接收端列出的位元率） | AAC-LC、LATM 傳輸 |
| SBC XQ | 同一個 SBC 編碼器 | 約 385/505/552 kbps | 雙聲道（dual channel），44.1 / 48 kHz 時 bitpool 47 / 43（高）；只在接收端的 SBC 允許雙聲道且 bitpool 至少為 29 時使用（之後與 PipeWire 一樣，將 bitpool 限制在接收端的最大值）；與 SBC 共用串流端點、媒體酬載標頭與 RTP 標頭 |
| SBC | Bluedroid 編碼器的 Rust 移植版 | 最高約 345 kbps | A2DP 必備的基本編解碼器；輸出與 C 編碼器位元完全一致（已測試所有設定組合） |
| FastStream | 同一個 SBC 編碼器 | 198/216 kbps (44.1/48 kHz) | CSR 廠商編解碼器，只傳送音樂（無語音回傳通道）：SBC joint stereo、bitpool 29，訊框補齊至 72 位元組，每個封包 3 個訊框，沒有媒體酬載標頭也沒有 RTP 標頭（與 PipeWire 相同）；「自動」永遠不會選用 |
| LC3 | liblc3 | 每聲道 32–124 kbps | LE Audio：16/24/32/48 kHz、16 位元、7.5 或 10 ms 訊框、每聲道一個訊框，透過等時通道傳送，沒有 RTP 標頭 |
| LC3 LL | 同一個 LC3 編碼器 | 每聲道 64–124 kbps | 32/48 kHz 的低延遲預設集：耳機支援 GMAP 時使用 GMAP 的預設集，否則使用 BAP 的預設集 |
| 遊戲模式 | le-game-codec | 立體聲 328 kbps，或每隻耳機 138 kbps | LE Audio、48 kHz：5 ms 立體聲訊框，或每隻耳機 6.25 ms 訊框；僅限開發人員模式，「自動」永遠不會選用 |

#### LHDC V5 佇列保護 {#lhdc-v5-queue-guard}

在低延遲開啟、ABR 關閉時套用。

- **開始**：編碼器從 500 kbps 開始，在第一次降低之前，每平穩 10 秒就將位元率提高一級。
- **降低**：傳送佇列在一秒內平均有 12 個以上的封包時，編碼器會將位元率降低一級（1000、900、再到 500 kbps），兩次之間至少間隔 2 s。
- **提高**：降低之後，編碼器會等到平穩 20 秒後，再將位元率提高一級。
- **退避**：若提高後未能維持 30 s，等待時間加倍，最長 10 分鐘。若提高後能夠維持，等待時間就恢復為 20 s。

#### LHDC V5 ABR {#lhdc-v5-abr}

- **級距**：Android 的級距，160 到 400 kbps（96 與 192 kHz 時為 256 到 400）。
- **降低**：與 Android 相同。每傳送 4 個封包，若傳送佇列的平均值大於 0，位元率就降到最低級距。
- **串流開始時**：串流開始後的前 3 s 內，只有在佇列平均有 4 個以上的封包時才會降低位元率。
- **提高**：BlueCaster 自己的做法。Android 每個級距要等 3000 個封包（約一分鐘）。BlueCaster 則在佇列淨空 5 s 後提高一個級距。
- **重試**：佇列曾經塞住的級距，等待時間與 SBC 相同後才重試：10 s，該級距每多一次停滯就加倍，最長 2 分鐘。

#### 延伸 ABR {#extended-abr}

開發人員模式，`abr_extended`。

- **LHDC V5**：
  - 在 400 kbps 以上，依編碼器的位元率增加級距（480 / 500、900、1000 kbps），上限為接收端的最大值與 MTU。
  - ABR 仍從 400 kbps 開始。
  - 在 400 kbps 以上，佇列在一秒內平均有 12 個以上的封包時降低一個級距，下一次降低要等 1 s。
  - 在 400 kbps 以上，提高時最多容許佇列中有 3 個封包。
  - 較短的突發在這些位元率下是正常的，不算停滯。
  - 在 400 kbps 以下，仍套用 Android 降到最低級距的做法。
- **LDAC**：保留 libldac 的 ABR，並加上自己的提高方式。
  - 佇列每保持淨空一秒，就沿著級距（MQ、396、492 kbps、SQ、HQ）提高一級。
  - 以與 SBC 相同的方式記住停滯。

#### 編碼器介面 {#encoder-interface}

- 所有編碼器都實作 `codec::Encoder` trait。編碼器會說明 PCM 格式與每次呼叫消耗的訊框數，並傳回編解碼器訊框。如需新增編解碼器，請參閱[開發人員筆記](../codec-dev)。
- libopenaptx 預期的輸入是以 4 個立體聲取樣為一組、packed 24-bit little-endian 的 PCM。
  - aptX 包裝函式會把 16 位元或 32 位元取樣轉換為這種格式。
  - 單聲道輸入會複製到兩個聲道。

## 廠商編解碼器資訊元素 {#vendor-codec-information-elements}

非標準編解碼器在 AVDTP 中以 Vendor Specific 註冊：

| 編解碼器 | Vendor ID | Codec ID |
|-------|-----------|----------|
| LHDC V5 | Savitech (0x0000053A) | 0x4C35 |
| LDAC | Sony (0x0000012D) | 0x00AA |
| aptX Adaptive | Qualcomm (0x000000D7) | 0x00AD |
| Opus | Google (0x000000E0) | 0x0001 |
| aptX HD | Qualcomm (0x000000D7) | 0x0024 |
| aptX | APT (0x0000004F) | 0x0001 |
| aptX Low Latency | CSR (0x0000000A) 或 Qualcomm (0x000000D7) | 0x0002 |
| FastStream | CSR (0x0000000A) | 0x0001 |
| Opus 05 | The Linux Foundation (0x000005F1，PipeWire) | 0x1005 |
| SSC | Samsung (0x00000075) | 0x0103 |

AAC 與 SBC 使用 A2DP 規格中定義的標準 Codec ID。

### 元素大小與配置 {#element-sizes-and-layout}

編解碼器資訊元素的大小（含 6 位元組的 vendor/codec ID）：

- **aptX**：7 位元組（第 6 位元組 = 取樣率 / 聲道模式）
- **aptX HD**：11 位元組（第 6 位元組同 aptX，另加 4 個保留位元組）；必須為立體聲
- **aptX LL**：8 位元組；接收端設定延伸（「new caps」）旗標時為 17 位元組。
  - BlueCaster 註冊一個 aptX LL 端點，並以接收端使用的 Vendor ID 設定串流。
- **LHDC V5**：11 位元組（Android `a2dp_vendor_lhdcv5_constants.h`）。只支援立體聲。
  - 第 6 位元組：取樣率（0x20 44.1k、0x10 48k、0x04 96k、0x01 192k）
  - 第 7 位元組：位元深度（0x04 16-bit、0x02 24-bit）與接收端的最小 / 最大位元率限制
  - 第 8 位元組：編解碼器子版本（0x01 = V5 ver.1）與 0x10 = 5 ms 訊框
  - 第 9-10 位元組：選用功能（low latency、lossless、JAS、AR、META）
  - LHDC V5 設定中開啟低延遲且接收端有列出時，BlueCaster 會要求低延遲（第 9 位元組，0x40）。其他功能 BlueCaster 都不提供。
  - 與 Android 相同，接收端的位元率限制會在設定中回傳，並套用到編碼器。
  - 媒體封包帶有 2 位元組的酬載標頭：訊框數 << 2（延遲位元為 0）與序號。
- **FastStream**：8 位元組（PipeWire `a2dp_faststream_t`）。
  - 第 6 位元組：方向（0x01 sink = 音樂、0x02 source = 語音）
  - 第 7 位元組：低 4 位元為接收端取樣率（0x2 44.1k、0x1 48k），高 4 位元為來源端取樣率（0x2 16k）
  - BlueCaster 只提供並設定音樂方向。
- **Opus**：7 位元組（Android `a2dp_vendor_opus_constants.h`）。
  - 第 6 位元組：位元 2..0 為聲道模式（0x01 單聲道、0x02 立體聲、0x04 雙單聲道），位元 4..3 為訊框長度（0x08 10 ms、0x10 20 ms），位元 7 為 48 kHz
  - BlueCaster 提供單聲道與立體聲、10 與 20 ms，並設定為 20 ms 立體聲（只有在輸入為單聲道且接收端支援單聲道時才使用單聲道）。
  - 媒體封包在 1 位元組的酬載標頭（低 4 位元為訊框數 1）之後帶有一個 Opus 封包。
- **aptX Adaptive**：40 位元組。
  - BTstack 的能力事件會把接收端的編解碼器資訊截斷為 30 位元組，但其中仍包含 BlueCaster 使用的所有內容。
  - SET_CONFIGURATION：48 kHz、來源類型 2（主機編碼器：由接收端自行控制播放時序）、立體聲。
  - R1 接收端會收到自己的目標延遲位元組，其中 LL0 提高到至少 80 ms，HQ 延遲為 0 時改為 200 ms。
  - R2 接收端則會收到來源端自己的 R2 區塊。

### RTP 標頭 {#rtp-header}

**RTP 與無 RTP**：

| RTP 標頭 | 編解碼器 |
|:-----------|:-------|
| 12 位元組的 RTP 標頭 | LDAC、aptX HD、AAC、SBC、SBC XQ、LHDC V5、Opus |
| **不帶** RTP 標頭（與 Android 及 PipeWire 相同），因此整個 L2CAP MTU 都可用於 aptX 訊框 | aptX、aptX LL、FastStream |
| BlueCaster 自己的 12 位元組 RTP 標頭（BTstack 不另外加） | aptX Adaptive |

**aptX Adaptive** 在每個媒體封包中傳送一個編解碼器封包，前面加上 BlueCaster 自己的 RTP 標頭：

- 酬載類型 96
- 序號每個封包 +1
- 時間戳記 = 封包中每聲道的取樣數（不是時鐘）
- SSRC = 接收端的延遲模式（HQ 0x000000A3、LL 0x000000A1）
- 酬載以 16 位元字組為單位交換位元組順序。
- HQ 封包為 656 位元組（12 ms），LL 封包為 348 位元組（10 ms）。

## 設定與檔案 {#settings-and-files}

所有內容都保存在設定資料夾中：Windows 上是 `%APPDATA%\BlueCaster`，Linux 上是 `~/.config/bluecaster`（或 `$XDG_CONFIG_HOME/bluecaster`），macOS 上是 `~/Library/Application Support/BlueCaster`。可以用環境變數 `BLUECASTER_CONFIG_DIR` 指定其他資料夾。

| 路徑 | 內容 |
|:-----|:---------|
| `settings.json` | 應用程式設定，附 `schema_version`；未知的鍵會保留 |
| `ui-state.json` | 跨啟動保留的視窗狀態：按 **稍後** 延後的更新、**僅顯示支援的編解碼器** 的選擇，以及已關閉的通知 |
| `profiles.json` | 設定檔 |
| `eq_presets.json` | 已儲存的等化器預設集，所有裝置共用 |
| `devices\devices.txt` | 已知裝置 |
| `devices\le_audio_devices.txt` | LE Audio：裝置清單中的 LE Audio 項目 |
| `devices\play_record.json` | 每個裝置使用各編解碼器與介面卡型號順利播放的時間，用於決定是否請您提交裝置回報；僅保存在電腦上 |
| `devices\le_audio_sets.txt` | LE Audio：已儲存裝置的協調集（僅成員位址；一對耳機視為一個裝置） |
| `devices\device_codecs.json` | 每個傳統藍牙裝置上次連線時提供的內容（以及是否曾向 OPPO 耳機要求 Hi-Res、是否已檢查裝置的 LE Audio 支援，以及哪些編解碼器在變更製造商的設定後仍未出現） |
| `pairing\link_keys.txt` | 連結金鑰：與 v1 或 2.0.x 配對過的耳機不需重新配對即可重新連線 |
| `pairing\le_audio_bonds.tlv`、`pairing\le_audio_csip.txt` | LE Audio：LE 綁定資訊（含 GATT 伺服器持久保存的 CCC 值）以及協調集 |
| `pairing\windows_le_keys.txt`、`pairing\replaced_windows_keys.json` | 從 Windows 匯入的 LE 金鑰（保存到藍牙堆疊將其加入為止）；以及 **還原原始驅動程式** 所取代的 Windows 金鑰 |
| `adapters\adapter_caps.json` | 堆疊對每個介面卡得知的資訊（是否支援 LE Audio、位址、HCI 版本、Windows 中的名稱，在 Linux 和 macOS 上還有 USB 序號） |
| `adapters\driver\<instance id>.json` | 每個曾由 BlueCaster 變更驅動程式的介面卡先前使用的驅動程式 |
| `firmware\` | 韌體檔案（`*.bin`、`*.hcd`、`ibt-*`；Intel 的也放在 `firmware\intel\`，與 linux-firmware 的配置相同）；舊版直接放在設定資料夾中的檔案會移到這裡 |
| `logs\<YYYY-MM-DD>\core.log`、`ui.log`、`driver.log` | 核心、視窗與驅動程式輔助程式的記錄，每天一個資料夾（UTC）；未經遮蔽 |
| `hci_<date>_<time>.pklg` | 您自行開始的 HCI 擷取檔（診斷）。診斷套件只包含經過遮蔽的擷取檔：不含音訊、位址、名稱、金鑰以及鍵盤和滑鼠輸入 |
| `logs\hci\*.pklg` | HCI 擷取檔：飛行記錄器的擷取檔，在串流失敗或連線中斷時寫入（最新的 10 個） |
| `logs\probe\` | 晶片探測與晶片指令碼的報告（最新的 10 個） |
| `logs\crash\` | 當機報告：每次當機一個文字檔，在 Windows 上還有一個 minidump（`*.dmp`）（每個程式最新的 5 個） |
| `logs\bundles\*.zip` | 診斷套件（最新的 3 個） |
| `backup\v1\` | v1 設定的複本，在 v2 首次啟動時建立一次 |
| `backup\v2\` | 2.0.x 設定與配對的複本，在 3.0.0 首次啟動時建立一次 |
| `backup\profiles-before-codecs.json` | 「編解碼器」畫面將同一裝置的多個設定檔併為一個之前的 `profiles.json`（只寫入一次） |

### 其他資料夾 {#other-folders}

- **程式資料夾**：`%LOCALAPPDATA%\BlueCaster\`。其中有三個程式、解除安裝程式與 `licenses\`（`licenses\README.txt`、`licenses\bluecaster\LICENSE...`、`licenses\third-party\...`）。
- **韌體下載快取**：`%TEMP%\bluecaster-cache`。

### 從舊版升級 {#upgrading-from-earlier-versions}

- v1 與 2.0.x 的檔案沿用原本的格式。
- 2.0.x 使用 `%APPDATA%\A2DPWB`。3.0.0 第一次啟動時會將該資料夾重新命名，並把檔案分類到上列的資料夾中。

## 建置系統 {#build-system}

- 程式由 **Cargo** 建置，不需要 CMake。
  - 每個 `-sys` crate 會在 `build.rs` 中以 MSVC 編譯 `extern/` 內 git 子模組的 C 程式庫。
  - 只有開發者工具 `tools/a2dp_decode` 以 CMake 建置。
- **供第三方工具使用的 TypeScript 型別**：`cargo test -p ipc export_bindings` 會從 Rust 型別產生 IPC 通訊協定的 TypeScript 型別，輸出到 `crates/platform/ipc/bindings`。
- **語言檔**（`app/lang/*.json`）：由視窗與核心的系統匣選單共同使用。
- **發行**：`installer/build-release.ps1` 會產生安裝程式（Inno Setup，`installer/BlueCaster.iss`）、免安裝版 zip、符號 zip 與更新程式資訊清單。在 macOS 上，`packaging/macos/build-bundle.sh` 會產生應用程式套件與 `.dmg`。在 Linux 上，`packaging/linux/build-deb.sh` 會產生兩個 Debian 套件：`bluecaster-core` 包含核心及其輔助程式，`bluecaster` 包含視窗。沒有桌面環境的電腦只需要 `bluecaster-core`。請參閱 [建置](building)。

## 重要注意事項 {#important-considerations}

- **介面卡相容性**：Realtek（測試最完整）、CSR、Intel、Broadcom、MediaTek 等（[已驗證的硬體](hardware)）。
  - Realtek 介面卡，以及處於 bootloader 模式的 Intel 介面卡，啟動時需要上傳韌體。
  - 部分介面卡的韌體會限制可達到的位元率。
  - 支援藍牙 5.0 以上的 USB 介面卡，通常很適合 LDAC。
- **建議使用第二個介面卡**：內建藍牙留給 Windows 使用，BlueCaster 則使用專用的 USB 介面卡。
- **「自動」選擇編解碼器的優先順序**（依音質，issue #86）：LHDC V5 > LDAC > aptX Adaptive > Opus > aptX HD > aptX > aptX LL > AAC > SBC XQ > SBC。
  - FastStream、Opus 05 與 SSC 只在明確選擇時使用。
