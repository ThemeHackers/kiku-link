---
title: 加入晶片支援
layout: default
parent: 首頁
nav_order: 3.5
---

# 加入晶片支援

BlueCaster 直接驅動藍牙介面卡（在 Windows 上透過 WinUSB）。因此 BlueCaster 必須完成廠商 Windows 驅動程式所做的工作，介面卡才能運作。對許多晶片來說，這代表每次啟動都要載入韌體。

| 廠商 | 已支援 | 尚未在實際硬體上測試 | 尚無載入程式 |
|:--|:--|:--|:--|
| Intel、Broadcom、CSR | 全部 | | |
| Realtek | 其他全部 | RTL8852BD、RTL8852BT | RTL8922D |
| MediaTek | MT7925、MT7922、MT7921 | MT7927、MT7920、MT7902、MT7663 | MT7935，以及 MT7630、MT7650 等較舊的晶片 |
| Qualcomm | WCN785x（FastConnect 7800） | QCA61x4、QCA9377、WCN6855、AR30xx | QCA6290 |
| Barrot | Bluetooth 5.3 到 6.0 接收器 | 33FA:0013、33FA:0014 | |
| Marvell、Actions | | 88W8897、ATS2851 | |

CSR、Barrot 與 Actions 晶片直接從 ROM 執行，因此不需要載入程式。Marvell 晶片的韌體由 Wi-Fi 驅動程式載入。

若要支援其他 MediaTek 晶片，請從 `crates/transport/bt-chips/src/mediatek.rs` 中的 MT79xx 載入程式著手。

### Linux 上的 Realtek 晶片 {#realtek-chips-on-linux}

在 Linux 上，BlueCaster 會用另一個載入程式（`bt-chips` 中的 `realtek_common`）載入 Realtek 韌體。這個載入程式尚未在實際的介面卡上測試過。

| | Realtek 晶片 |
|:--|:--|
| 已有載入程式 | RTL8723B、RTL8723D、RTL8761A、RTL8761B、RTL8821A、RTL8821C、RTL8822B、RTL8822C、RTL8851B、RTL8852A、RTL8852B、RTL8852BT、RTL8852C、RTL8922A |
| 尚無載入程式 | RTL8723A、RTL8723F、RTL8725A、RTL8821D、RTL8822E、RTL8851A、RTL8922D |

大多數發行版都在 `/lib/firmware/rtl_bt` 內附韌體檔案。如果您的發行版沒有，請把 linux-firmware 的 `rtl_bt/` 資料夾中的檔案複製到 `~/.config/bluecaster/firmware`。TP-Link UB500 需要 `rtl8761bu_fw.bin` 與 `rtl8761bu_config.bin`。

BlueCaster 可以讀取 `/lib/firmware` 中的壓縮檔（`.zst`、`.xz`）。如果要把壓縮檔複製到 `~/.config/bluecaster/firmware`，請先解壓縮。

### 加入載入程式 {#adding-a-loader}

- 您需要一張採用目標晶片的介面卡。維護者手上沒有這些介面卡。
- 即使不寫程式，您也能幫忙：步驟 1 與 2 可以產生貢獻者所需的回報。

{: .note }
這項功能的設計與尚待解決的問題，請參閱 [開發者筆記](../chip-bringup-dev)。

## 目錄
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## 需要準備的東西 {#what-you-need}

- 該介面卡，插在 Windows 10 / 11 電腦上
- BlueCaster 2.0.2 或更新版本（以下步驟只需要應用程式本身）
- 若要撰寫載入程式：依照 [建置](building) 準備的建置環境，以及用來記錄 Windows 驅動程式動作的 [USBPcap](https://desowin.org/usbpcap/) 與 [Wireshark](https://www.wireshark.org/)

### Linux 與 macOS {#linux-macos}

下方的步驟 1 至 3 適用於 Windows。在 Linux 與 macOS 上，您也可以讀取晶片資訊及執行[晶片指令碼](#chip-scripts)。這些工具尚未在 Linux 或 macOS 上以實際的介面卡測試過。

1. 在 [Linux](building#linux) 或 [macOS](building#macos) 上從原始碼建置 BlueCaster。
2. 確認 BlueCaster 可以開啟介面卡。不需要安裝驅動程式。
   - **Linux**：安裝 [udev 規則](setup#linux-direct)，然後拔下介面卡再重新插上。Debian 套件 `bluecaster-core` 已包含這項規則。這些工具一律直接開啟 USB 介面卡，因此只安裝供系統驅動程式使用的輔助程式並不足夠。
   - **macOS**：如果系統的藍牙正在使用介面卡，請[關閉藍牙](setup#macos-adapter)。
3. 在 BlueCaster 視窗中，依照步驟 1 開啟 **開發人員模式** 與 **晶片工具與不支援的介面卡**，然後繼續進行[步驟 2](#step-2-read-what-the-chip-says-chip-probe)。

若要使用命令列，請先結束 BlueCaster，然後在原始碼資料夾中執行探測：

```bash
target/release/bluecaster-core --quit
target/release/bluecaster-core --cli -u 0e8d:7961 --probe
```

報告與韌體位於以下資料夾：

| | Linux | macOS |
|:--|:--|:--|
| 報告 | `~/.config/bluecaster/logs/probe` | `~/Library/Application Support/BlueCaster/logs/probe` |
| 韌體 | `~/.config/bluecaster/firmware` | `~/Library/Application Support/BlueCaster/firmware` |

如果報告中出現 `could not open the Bluetooth adapter`，表示 BlueCaster 無法開啟介面卡。請關閉正在使用該介面卡的其他程式，並檢查上方清單的第 2 項。

## 步驟 1：將介面卡交給 BlueCaster {#step-1-give-the-adapter-to-bluecaster}

1. **設定 > 進階 > 開發人員模式**：開啟
2. **工具 > 選擇工具 > 晶片工具與不支援的介面卡**：開啟
3. **介面卡**：在該介面卡的卡片上按 **替換為 WinUSB 驅動程式**（Windows 會要求系統管理員權限）。對於 BlueCaster 尚無法使用的晶片，這個按鈕只有在開啟 **晶片工具與不支援的介面卡** 時才能使用。
4. 如果卡片顯示 **請重新插拔或重新啟動 Windows**，請照著做。

{: .warning }
介面卡使用 WinUSB 期間，Windows 本身的藍牙無法使用這張介面卡。如果筆電唯一的藍牙就是這顆晶片，透過 Windows 連線的鍵盤、滑鼠與耳機都會停止運作。若要恢復，請在同一張卡片上按 **還原原始驅動程式**。

## 步驟 2：讀取晶片的回應（晶片探測） {#step-2-read-what-the-chip-says-chip-probe}

1. 在介面卡卡片的 **韌體** 區段按 **讀取晶片資訊**。探測執行期間，藍牙堆疊會短暫停止。
2. 檔案總管會開啟報告：設定資料夾（`%APPDATA%\BlueCaster`）內 `logs\probe\` 中的 `probe-<date>_<time>.json`。最多保留最新的 10 份。

### 探測讀取的內容 {#what-the-probe-reads}

探測只會讀取資料。探測不會傳送 HCI Reset，也不會傳送任何廠商命令。

| 請求 | 可得知的內容 |
|:--|:--|
| Read Local Version Information | HCI / LMP 版本、製造商（company ID）、LMP subversion：通常就是 ROM 或韌體的版本 |
| Read BD_ADDR | 介面卡的位址（部分晶片在韌體執行前為零或佔位值） |
| Read Local Supported Commands / Features, Read Buffer Size | 目前執行中的程式碼提供哪些功能：ROM 提供的功能通常比韌體少得多 |
| Read Local Name | 有些 ROM 會回報自己的名稱 |
| LE Read Local Supported Features, LE Read Buffer Size | LE 的同類資訊 |
| USB 裝置描述元、製造商與產品字串 | 在預設管道上發出的標準 USB 請求 |

報告也會記錄：

- Windows 回報的 USB 組態（介面、端點）
- 晶片主動送出的任何事件
- 每個沒有回應的請求。載入韌體前完全不回應的晶片，本身就是一項發現。

### 從命令列執行 {#from-the-command-line}

請指定介面卡的 VID:PID 或執行個體 ID（顯示在介面卡卡片上）：

```bat
"%LOCALAPPDATA%\BlueCaster\bluecaster-core.exe" --cli -u 0e8d:7961 --probe
```

請先從系統匣結束 BlueCaster。同一時間只有一個程式能使用介面卡。

### 傳送回報 {#sending-a-report}

按下 **讀取晶片資訊** 後，介面卡卡片會顯示讀取到的內容，以及 **在 GitHub 上回報** 按鈕。

1. 按 **在 GitHub 上回報**。這會開啟新的 issue，並預先填入版本、介面卡、摘要、您的 Windows 組建以及報告內容。
2. 補充說明介面卡的來源。筆電內建的介面卡請註明筆電型號。

如果報告太長，無法填入 issue，**Probe report** 欄位會保持空白。BlueCaster 會將報告複製到剪貼簿，檔案總管則會顯示報告檔案。請將報告貼到這個欄位，或將檔案拖曳到這個欄位。沒有報告，GitHub 不會建立 issue。

- 報告包含介面卡的藍牙位址與名稱。報告不含任何與您耳機有關的資訊。
- 開啟 HCI 擷取的 **診斷套件**（**診斷** 畫面）也會在 `probe/` 下附上探測報告。

## 步驟 3：記錄 Windows 驅動程式的動作 {#step-3-record-what-windows-driver-does}

探測只能看出晶片目前的狀態，看不出如何改變這個狀態。廠商的 Windows 驅動程式知道該怎麼做。只要記錄一次驅動程式的動作，載入程式就能重複相同的步驟。

1. 在介面卡卡片上按 **還原原始驅動程式**，讓 Windows 的驅動程式重新接管介面卡。
2. 安裝 USBPcap 與 Wireshark。以系統管理員身分啟動 Wireshark，擷取介面卡所在的 USBPcap 介面。
   - `USBPcapCMD.exe`（位於 USBPcap 的資料夾）會列出每個根集線器上的裝置。
   - 筆電的內建介面卡位於內部集線器上，通常只顯示為「USB Composite Device」或 VID:PID。
   - 不確定時，請同時擷取所有 USBPcap 介面。
3. 讓驅動程式載入韌體：拔下介面卡再重新插入。內建介面卡則在裝置管理員中按 **停用裝置**，再按 **啟用裝置**。如果韌體在暖開機後仍會保留，可能要完全關機後才會重新載入。
4. 介面卡出現在 Windows 的藍牙設定後，停止擷取。
5. 在最前面的幾個封包中找到介面卡的裝置描述元（VID:PID）。以介面卡的位址篩選（`usb.bus_id == <bus> && usb.device_address == <address>`），然後儲存擷取檔。

### 要檢查的內容 {#what-to-look-for}

請依序檢查：

- 任何 HCI 命令之前的 **控制傳輸**：`bmRequestType` 為 0x40 / 0xC0（廠商，OUT / IN），以及對應的 `bRequest`、`wValue`、`wIndex`。這些傳輸通常用來讀取晶片 ID，或重設晶片的某個部分。
- opcode 介於 0xFC00 到 0xFFFF 的 **HCI 命令**（類別請求，`bmRequestType` 0x20）：也就是廠商命令。
  - 一長串參數很大的相同 opcode，就是正在傳送韌體。
  - 從回應可以看出每個部分如何確認。
- 不是 Command Complete / Status 的 **事件**：廠商事件（代碼 0xFF，或廠商自訂的代碼，例如 0xE4）。例如「韌體已啟動」，或是取代 Command Complete、用來確認每個韌體部分的事件。
- 第一個 HCI Reset 之前的 **Bulk OUT** 資料：有些晶片透過 ACL 管道接收韌體。
- **檔案的來源**：將傳送的資料與以下檔案比對：
  - 驅動程式資料夾中的檔案（裝置管理員 > 驅動程式詳細資料，或 `C:\Windows\System32\DriverStore\FileRepository\`）
  - [linux-firmware](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/) 中該晶片的檔案（`mediatek/`、`qca/`）。這些檔案可以再散布，BlueCaster 的使用者也能下載。

記下驅動程式在各步驟之間等待的時間（請看擷取檔的時間戳記）。仍在重設中的晶片不會回應。

{: .warning }
請以擷取檔、探測報告與廠商文件為依據。請勿複製或密切參照 GPL 程式碼，例如 Linux 核心的 `btmtk` 或 `btqca` 驅動程式：BlueCaster 採用 Apache-2.0 或 MIT 授權，衍生自這些程式碼的載入程式無法收錄。

## 不必建置也能試：晶片指令碼 {#chip-scripts}

撰寫載入程式之前，可以先用 **晶片指令碼** 在介面卡上試試擷取到的序列。晶片指令碼就是以文字寫成的序列，每行一個請求，取代藍牙堆疊來執行。

- 沒有該介面卡的人也能撰寫指令碼，再交給擁有介面卡的人執行。
- 結果會以報告的形式傳回，不需要重新建置。

### 執行指令碼 {#running-a-script}

1. 在開發人員模式下，開啟 **工具 > 選擇工具**，並開啟 **晶片工具與不支援的介面卡**。接著開啟 **工具 > 晶片**。
2. 選擇介面卡（使用 WinUSB）。
3. 輸入指令碼或開啟檔案。
4. 按 **執行**。
5. **顯示報告** 會開啟 `logs\probe\` 中的 `script-<date>_<time>.json`。報告中也包含指令碼。

從命令列執行：`bluecaster-core --cli -u <adapter> --script <file>`。

### 指令碼的各行 {#script-lines}

```text
# 每行一個請求；數字為十六進位（0x 可省略），wait、timeout= 與 chunk= 除外
hci 1001                           # HCI 命令：opcode，接著是參數位元組
hci fc05 ff
bulk fc09 00 01 02                 # 同上，但走 bulk OUT 管道
usb in vendor device 63 0 0 4      # 控制 IN：類型、接收者、請求、value、index、長度
usb out vendor device 64 0 0 01    # 控制 OUT：...，接著是資料位元組
wait 100                           # 毫秒
expect e4 02 01 timeout=5000       # 事件：其代碼與最前面的參數位元組
bootloader off                     # bootloader 模式（從一開始就開啟）
upload mediatek/patch.bin fc6f 01 01 chunk=240 ack=event:e4:02,01
upload-bulk patch.bin fc09 01      # 同上，但走 bulk OUT 管道
```

- `hci` 與 `bulk` 會等待該命令的 Command Complete 或 Command Status（2 秒）並記錄下來，不論狀態為何。
- `upload` 會把韌體資料夾中的檔案，以該 opcode 的命令分段傳送。
  - 每個命令包含標頭位元組，以及檔案中最多 `chunk` 個位元組（預設 240）。
  - `upload` 會等待每一段的確認：`ack=complete`（預設：該 opcode 狀態為 0 的 Command Complete 或 Command Status）或 `ack=event:<code>[:<bytes>]`。
  - 遇到錯誤狀態就會停止上傳。
- 指令碼會在第一個失敗的行（沒有回應、發生錯誤、找不到檔案）停止，並指出是哪一行。
- 沒有對應任何一行的事件，也會保留在報告中。

### 安全性 {#safety}

- **直接執行**：只有已知為唯讀的請求。包括標準 HCI 讀取（資訊參數與狀態參數、Read Local Name、LE 讀取）、標準 USB 描述元請求、`wait`、`expect` 與 `bootloader`。
- **經您允許才執行**：含有其他任何一行的指令碼。請在這些行的清單下方按 **允許執行**，命令列則使用 `--allow-writes`。
- **一律不執行**：可能寫入晶片斷電後仍會保留之記憶體的廠商命令，無論您是否允許。這些命令列在 `crates/transport/bt-chips/src/chips.rs` 的 `denied_opcodes` 中（目前為 CSR 的 BCCMD）。
- bootloader 模式從一開始就是開啟的，因此執行後關閉介面卡時不會傳送 HCI Reset。
- 載入到晶片 RAM 的韌體，在重新插拔後就會消失。

## 步驟 4：撰寫載入程式 {#step-4-write-the-loader}

從這裡開始，路徑都是相對於儲存庫根目錄。相關的 crate 如下：

| Crate（套件） | 資料夾 | 內容 |
|:--|:--|:--|
| `bt-chips` | `crates/transport/bt-chips` | 晶片準備：載入程式、探測、晶片偵測 |
| `bt-config` | `crates/stack/bt-config` | `HostConfig`，用來告訴協定堆疊要執行哪個載入程式 |
| `bt-host` | `crates/stack/bt-host` | Windows 上的藍牙主機（BTstack）：在協定堆疊的執行緒上執行載入程式 |
| `bt-stack-host` | `crates/stack/bt-stack-host` | Linux 與 macOS 上的藍牙主機（BlueCaster 自有的協定堆疊）：執行相同的載入程式 |
| `bluecaster-core`（程式庫） | `crates/app/core` | 設定與介面卡：決定執行哪個載入程式 |
| `bluecaster-core-exe` | `app/src/core` | 核心程式（`bluecaster-core.exe`）：處理視窗的請求、介面卡說明 |

後兩者的名稱中都有「core」。`cargo -p` 使用的是上表中的套件名稱。

載入程式是一個本身不做 I/O 的狀態機：

```mermaid
sequenceDiagram
    participant L as 載入程式
    participant A as 應用程式
    participant C as 晶片
    A->>L: start()
    loop 直到 Done
        L-->>A: 動作<br>（Command、UsbControl、Timer）
        A->>C: HCI 命令或 USB 請求
        C-->>A: 事件或 USB 結果
        A->>L: on_event / on_control / on_timeout
    end
    L-->>A: Done (Ok / Err)
```

因此不需要晶片也能測試載入程式，USB 與執行緒的細節也不會混入其中。

1. 將 `crates/transport/bt-chips/src/bringup/sample.rs` 複製為 `crates/transport/bt-chips/src/<vendor>.rs`（例如 `mediatek.rs`）。這個範例是一個虛構晶片的完整載入程式，附有測試。
2. 在 `crates/transport/bt-chips/src/lib.rs` 中加入 `pub mod <vendor>;`，並與其他模組依字母順序排列。接著在 `crates/stack/bt-host/src/lib.rs` 的 `pub use bt_chips::{...}` 清單中加入 `<vendor>`。其餘程式碼透過這份清單以 `bt_host::<vendor>` 使用該模組。
3. 保留名稱：型別為 `Loader`（以 `<vendor>::Loader` 使用），`vendor()` 傳回廠商名稱。比照範例，將測試保留在同一個檔案中。記錄目標維持範例的格式：`LOG_TARGET` 為 `"bt_host::<vendor>"`。核心的診斷功能依據這個名稱判斷。
4. 將範例中標示為「made up」的所有內容，換成步驟 2 與 3 得到的資訊：版本檢查、USB 請求、檔案名稱、下載命令及其確認方式，以及韌體的啟動方式。
5. 改寫最上方的模組註解：晶片需要什麼、各步驟的順序，以及每項資訊的來源（您擷取的 Windows 驅動程式動作、廠商文件、探測報告）。請勿把其他驅動程式的原始碼列為任何步驟的來源。

### 介面 {#the-interface}

全部位於 `crates/transport/bt-chips/src/bringup.rs`。

| `ChipLoader` 方法 | 呼叫時機 |
|:--|:--|
| `vendor()` | 用於記錄行（"MediaTek"） |
| `start()` | 介面卡開啟後、HCI 初始化之前，呼叫一次 |
| `on_event(event)` | 每個 HCI 事件：代碼、長度、參數 |
| `on_control(result)` | 傳入最後一個 `UsbControl` 的結果：讀到的位元組，或失敗原因 |
| `on_timeout()` | 最後一個 `Timer` 的計時器到期時 |
| `missing_file_hint(file)` | 載入程式以 `MissingFile` 結束時寫入記錄：該把什麼檔案放到哪裡（"x.bin from linux-firmware (mediatek/)"） |
| `missing_files(file)` | 缺少檔案時，供視窗中的錯誤訊息使用：需要一起使用的所有檔案名稱 |
| `step()`, `progress()` | 每批動作之後：步驟名稱（"download"）與進度（已傳送的命令數 / 總數），供介面卡啟動期間的介面卡畫面顯示 |

`Done` 之後，應用程式會捨棄載入程式：遲到的回應不會再送到載入程式。

| `Action` | 作用 |
|:--|:--|
| `Command(bytes)` | 在控制管道上傳送 HCI 命令（opcode、長度、參數）；會記錄在 HCI 擷取中 |
| `BulkCommand(bytes)` | 在 bulk OUT 管道上傳送命令（位元組與 `Command` 相同）；有些 bootloader 會從這裡接收韌體 |
| `UsbControl(request)` | 在預設管道上進行控制傳輸（廠商暫存器）；會立即執行，`on_control` 會在下一個動作之前收到結果。以註記形式記錄在 HCI 擷取中 |
| `Bootloader(on)` | 適用於載入程式在 bulk IN 管道上回應，或不能收到 HCI Reset 的晶片（有些晶片收到後會當住）；請參閱「模式」。能正常回應 HCI 的 ROM 晶片不需要 |
| `Timer(ms)` | 啟動或重新啟動載入程式唯一的計時器 |
| `Done(Ok(outcome))` | 完成，接著進行 HCI 初始化。`AlreadyRunning`、`Loaded { firmware, detail }`、`Rom`（`Probed` 為探測專用） |
| `Done(Err(error))` | 介面卡無法使用：`MissingFile(name)`、`BadFile { file, why }`、`Command { opcode, status }`、`Timeout(step)`、`Rejected(code)`、`BadVersion`、`UnsupportedVariant(v)`、`Unsupported(why)`、`Host(why)`、`Replug(error)`（只有將介面卡斷電再通電才能恢復） |

以下輔助函式讓載入程式不必手動解析位元組：

- `hci_command(opcode, params)` 建立命令。
- `parse_event(event)` 會傳回下列其中之一：
  - `HciEvent::Complete { opcode, status, ret }`（status 之後的回傳參數）
  - `Status { opcode, status }`
  - `Vendor(params)`（事件 0xFF）
  - `Other { code, params }`（其他任何代碼，包括廠商自訂的代碼，例如 0xE4）

**韌體檔案**：載入程式會取得一個 `FileReader`，並以 **不含資料夾的檔名**（`"BT_RAM_CODE_MT7961_1_2_hdr.bin"`）要求檔案。`bt-chips` 中的 `firmware_pick` 會依下列順序尋找：

1. 韌體資料夾（`%APPDATA%\BlueCaster\firmware`，在 [Linux 與 macOS](#linux-macos) 上路徑不同），接著是其中的廠商子資料夾（`firmware\mediatek\`）
2. 廠商的 Windows 驅動程式（如果已安裝）
3. 在 Linux 上為 `/lib/firmware`

載入程式的 `SOURCE`（型別為 `firmware_pick::Source`）會指定子資料夾與驅動程式的檔案，並檢查每個檔案。請參考 `mediatek.rs` 中的 `SOURCE`。

### 模式 {#patterns}

範例示範了以下每一種模式；用不到的請刪除。

#### 確認 {#acknowledgments}

- **一個命令，一個確認**：傳送命令、啟動計時器，並在等待狀態中只接受該 opcode 的確認。也就是 Command Complete，或是（結果稍後才傳回的命令）status 為 0 的 Command Status。其他一律忽略，以免遲到的回應讓載入程式往下走。
- **以廠商事件確認**：有些晶片會以自己的事件，而不是 Command Complete，來回應每個韌體部分。
  - 只等待該事件（其代碼，以及用來識別該事件的參數）。
  - 在該狀態下，忽略該命令的 Command Complete 或 status 為 0 的 Command Status，但兩者帶有錯誤 status 時仍要結束。
  - 範例把 Command Complete 與 Command Status 視為同一種確認。因此在這種模式下，`on_event` 需要同時比對狀態與事件。
- **回應兩次的命令**（先確認，再送出「韌體已啟動」之類的廠商事件）：使用兩個狀態，第二個狀態有自己的計時器。範例中的 `Launching` 與 `Starting` 就是如此。如果事件帶有結果代碼，代碼錯誤時以 `Rejected(code)` 結束載入程式。
- Command Complete 或 Command Status 中的 **錯誤 status** 會以 `Command { opcode, status }` 結束載入程式。

#### 檔案 {#files}

- **多個檔案**（先 patch，再 configuration）：傳送前先載入並檢查所有檔案，再依序傳送。在 `Loaded { firmware, .. }` 中寫出最後一個檔案；其他檔案會寫在記錄中。
- **先檢查檔案**：傳送任何內容之前，先解析並檢查整個檔案（`BadFile` 附上原因），並指出缺少的確切檔案。

#### 時序與狀態 {#timing-and-state}

- **刻意的暫停**（驅動程式在下一步之前等待 100 ms）：為暫停建立一個狀態，並送出 `Timer(100)`。在該狀態下，`on_timeout` 會傳送下一步，而不是視為失敗。測試中的 `SimRun::timeouts` 也會計入這類暫停。
- **Bootloader 模式**：在第一個命令之前（甚至在版本檢查之前）送出 `Bootloader(true)`。
  - 成功時（`Loaded` 以及 `AlreadyRunning`），在 `Done` 之前送出 `Bootloader(false)`，讓 HCI 初始化正常進行。
  - 失敗時則保持開啟，因為晶片仍在 bootloader 中。
  - 範例的 `finish()` 就是這樣做。
- **已在執行**：版本或暫存器顯示正式韌體已在執行時，立即以 `AlreadyRunning` 結束。介面卡在斷電之前都會保留韌體，再次下載可能會失敗。
- **只限您的晶片**：如果載入程式只涵蓋某廠商的部分晶片，傳送任何內容之前，請先確認介面卡是其中之一。請使用晶片本身的晶片 ID 暫存器，或以 `ControlRequest::device_descriptor()` 取得的 USB ID。否則以 `Unsupported` 結束。

#### 記錄與限制 {#logging-and-limits}

- 以 `info` 等級 **記錄** 從晶片得知的資訊（晶片 ID、ROM 版本、選用的檔案）。回報中看到的就是這些記錄。
- 絕對不要寫入晶片的快閃記憶體或 OTP 記憶體，並且只透過 `FileReader` 讀取檔案。

## 步驟 5：以模擬控制器測試 {#step-5-test-it-against-a-simulated-controller}

測試使用 `crates/transport/bt-chips/src/bringup/sim.rs`。

1. 撰寫一個小型的模擬晶片（`impl SimController`）。模擬晶片要依照擷取檔中真實晶片的方式回應命令與控制傳輸。bulk 命令則在 `bulk_command` 中回應。
2. `sim::run(&mut loader, &mut chip)` 會完全比照應用程式（包括計時器）來驅動載入程式。
3. 檢查結果（`SimRun`）。結果包含：
   - 最終結果
   - 每個已傳送的命令及其管道（`commands[i].bulk`）
   - 每次控制傳輸
   - 結束時的 bootloader 模式（`bootloader`）
   - 計時器觸發的次數

`sim::command_complete`、`command_status`、`vendor_event`、`event`（任何代碼）、`opcode` 與 `params` 用來建立及讀取位元組。

請比照範例，至少涵蓋：

- 完整的下載流程，檢查傳送的命令（數量、順序、大小、管道）
- 如果載入程式使用 bootloader 模式，檢查每個案例結束時的狀態
- 韌體已在執行
- 缺少檔案，以及損毀的檔案（不傳送任何內容）
- 被拒絕的命令（錯誤 status）、沒有回應的控制器（逾時），以及每個可能逾時的等待
- 如果載入程式使用 USB 傳輸，檢查傳輸失敗的情況

從擷取檔複製的位元組是最好的測試資料。使用下列命令執行測試：

```bat
cargo test -p bt-chips
```

## 步驟 6：接入應用程式 {#step-6-hook-it-into-the-app}

以下是需要修改的檔案。不論是為 BlueCaster 已認得的廠商（MediaTek、Qualcomm）加入更多晶片，還是加入新廠商，都適用。

- 若是新廠商，編譯器會指出哪些 `match` 需要加入新的變體。
- 其餘部分都只能靠這份清單。
- 如果該廠商現有的載入程式也適用於新晶片，只需完成 [偵測](#detection) 與 [文件](#docs) 中的步驟。

### 一顆晶片還是整個廠商？ {#one-chip-or-the-whole-vendor}

載入程式通常只涵蓋某廠商的部分晶片（例如 MT7925，但不含 MT7935）。此時只有這些晶片可以移除「不支援」的狀態：

- 在 `crates/transport/bt-chips/src/chips.rs` 的 `LOADER_CHIPS` 中列出這些晶片的 VID:PID，並將該廠商保留在 `listed_chips_only()` 中。
- 這樣 `chips::chip_supported(vendor, vid, pid)` 與 `chip_support_tag()` 就會逐一判斷每張介面卡。
- 以下項目會依據判斷結果變化：介面卡的名稱標籤、**介面卡** 畫面上的說明、該畫面是否提供 WinUSB，以及「not implemented」警告。

只有涵蓋該廠商所有晶片的載入程式（例如 Intel 的），才可以把該廠商從 `listed_chips_only()` 中移除。

{: .note }
請保留每個檔案原本的換行字元：有些原始檔使用 CRLF，有些使用 LF。部分編輯器與 Git Bash 中的 `sed -i` 會在不知不覺中改寫換行字元，而 `cargo fmt` 不會改回來。`git diff --stat` 可以看出這個問題：只改了幾處的檔案，卻顯示每一行都有變更。此時請在提交前把檔案轉回原本的換行字元（例如使用 VS Code 狀態列中的換行字元切換）。

### 偵測 {#detection}

在 `crates/transport/bt-chips/src/chips.rs` 中：

1. `ChipVendor`：新廠商需要一個變體（附一行文件註解），以及 `name()` 中的一個分支。不論是哪個廠商，都要更新 enum 的文件註解（哪些廠商有載入程式）與變體的文件註解（"not supported"）。
2. 部分晶片：將 VID:PID 加入 `LOADER_CHIPS`，並在載入程式的模組中加入測試，確認載入程式本身的晶片檢查（晶片 ID、版本）只接受這些項目。整個廠商：將廠商從 `listed_chips_only()` 中移除。
3. `vendor_for_usb()`：該廠商的 USB VID。
   - 其他製造商也會使用的 VID，必須以 `VID if pid == PID` 比對，絕不能比對整個 VID。這包括以模組製造商 VID 出貨的筆電模組（AzureWave 0x13D3、Foxconn 0x0489），以及 pid.codes 0x1209 這類共用 VID。
   - 這裡列出的每個 VID，也會讓 `is_bluetooth_vendor_vid` 把該製造商的裝置視為藍牙介面卡。
   - BTstack 的 Realtek 表或 `OEM_TABLE`（兩者都在本檔案的 `resolve_realtek_pid` 中）裡的 VID:PID，會在查詢 `vendor_for_usb` 之前就被視為 Realtek。請確認您的 VID:PID 不在兩者之中。
4. `company_name()`：Read Local Version 傳回的 Bluetooth SIG company ID（如果尚未列出）。
5. 測試：`crates/transport/bt-chips/tests/chips.rs`（VID:PID 與標籤）。

### 開啟介面卡 {#opening-the-adapter}

- 藍牙類別的裝置（類別 E0/01/01）不需修改即可開啟。
- 如果晶片在 ROM 狀態下回報廠商類別（FF），還需要將晶片的 VID:PID 加入 `crates/app/core/src/adapter.rs` 的 `BUILTIN_VENDOR_CLASS`。探測報告中的 `usb.interfaces` 一行會顯示類別。

### 啟動載入程式 {#starting-the-loader}

比照 Intel 的做法（搜尋 `intel_loader`）：

6. `crates/stack/bt-host/src/lib.rs`：
   - 在 `crates/stack/bt-config/src/lib.rs` 中，加入一個類似 `intel_loader` 的 `HostConfig` 欄位，並在 `HostConfig::new` 中設定預設值。在 `bt-host` 中，把這個欄位加入 `BtHost::launch` 的解構與除錯記錄行。
   - 在 `crates/stack/bt-host/src/chip_setup.rs` 的 `FirmwareLoader` 和 `firmware_loader()` 中加入這個載入程式，並在 `start_firmware_loader`（`app.rs`）中啟動。這樣，播放一般音訊或與 Windows 共用時都會執行載入程式。模擬器的控制器並非真正的晶片，因此不會執行載入程式。
   - 每次啟動只會執行一個載入程式。如果兩個廠商的旗標都已設定（兩張介面卡都使用 WinUSB），會由前面的分支優先，因此測試時請用 `-u` 指定您的介面卡，或只讓您的介面卡使用 WinUSB。
7. 啟動函式，每個協定堆疊各一個：
   - `crates/stack/bt-host/src/app.rs`：一個類似 `start_mediatek_loader` 的 `start_<vendor>_loader`（在列出載入程式的 `use crate::{...}` 這一行加入 `<vendor>`）。這個函式會把 `firmware_pick::reader(dir, adapter, <vendor>::SOURCE)` 交給載入程式，並呼叫 `start_loader`。
   - `crates/stack/bt-stack-host/src/firmware.rs`：一個 `ChipFirmware` 變體，以及 `Firmware::loader` 中的對應分支。`crates/app/core/src/stack.rs` 中的 `chip_firmware()` 會依新的 `HostConfig` 欄位選擇變體。
   - `crates/transport/bt-chips/src/firmware_pick.rs` 中的 `family()`：加入一個分支，讓 **介面卡** 畫面顯示是否已有韌體。
8. `crates/app/core/src/adapter.rs` 的 `configure()`：
   - 當該廠商的介面卡符合 `chips::chip_supported(a.vendor, a.device.vid, a.device.pid)`、使用 WinUSB 且未被占用時，設定這個欄位（比照 `config.intel_loader`；其他介面卡則使用 Intel 的「in use by another program」記錄）。
   - 把欄位加入 `firmware_adapter()` 與 `adapter:` 除錯記錄行。
   - 下方的「firmware loading for this chip is not implemented」警告已經依循 `chip_supported`。
9. `crates/app/core/src/service.rs` 的 `host_config()`：把這個欄位加入除錯記錄行。

### 視窗顯示的內容 {#what-the-window-shows}

10. `app/src/core/src/state.rs` 的 `vendor_note()`：加入一個使用新鍵 `firmware.vendor_<vendor>` 的分支，並加入測試。
    - 在這個分支之前，函式會對 `chip_supported` 拒絕的晶片傳回 `firmware.vendor_unsupported`，因此該廠商的其他晶片仍會顯示原本的說明。
    - **介面卡** 畫面會為說明不是 `firmware.vendor_unsupported` 的每張介面卡提供 WinUSB。
11. `app/lang/*.json`（全部 12 種語言，每個檔案的同一行）：新增鍵，比照 Intel 的鍵（「Intel 介面卡。…」）。
    - 提到按鈕或資料夾時，請使用同一檔案中該語言的用語（韌體資料夾的按鈕為 `firmware.open_folder`）。
12. `crates/app/ui-model/src/links.rs`：該廠商的韌體頁面（加在 `LINKS`、`firmware_url()` 與 `vendor_firmware_url()` 中，比照 Intel 的 linux-firmware 資料夾），讓 **介面卡** 畫面顯示檔案的取得位置。測試請加在同一個檔案中。
    - **介面卡** 畫面只會為說明不是 `firmware.vendor_unsupported` 的介面卡顯示這個頁面，因此該廠商的其他晶片不會看到。

### 文件 {#docs}

13. `docs/setup.md` 與 `docs/*/setup.md`（所有語言）中 [建議的介面卡](setup#adapters) 下方的表格：比照 MediaTek 新增一列。
    - 這一列要寫出涵蓋的晶片、韌體檔案及存放位置：韌體資料夾（`%APPDATA%\BlueCaster\firmware`）或其中的 `<vendor>` 子資料夾。
    - 視窗中的按鈕名稱，請依照各語言的 `app/lang/*.json`：**介面卡** 畫面為 `ui.nav.adapter`，開啟該資料夾的按鈕為 `firmware.open_folder`。
    - 從「不支援」那一列中移除這些晶片。
    - 若是新廠商，也要在 [其他廠商](setup#other-vendors) 下方的標籤表格中新增一列。
14. 有人實際使用過該介面卡後，更新 [已驗證的硬體](hardware)（`docs/hardware.md`）。
15. 本頁最上方的表格（`docs/chip-support.md`，所有語言）。

## 步驟 7：在介面卡上實測 {#step-7-try-it-on-the-adapter}

1. 在儲存庫根目錄建置：`cargo build --release -p bluecaster-core-exe`。
2. 結束已安裝的應用程式（從系統匣圖示）。
3. 從命令列執行核心，並進行 HCI 擷取：

   ```bat
   target\release\bluecaster-core.exe --cli -u 0e8d:7961 --scan 5 --hci-capture loader.pklg
   ```

4. 查看記錄：記錄會顯示每個步驟。`loader.pklg` 可在 Wireshark 中開啟，依序列出每個命令、事件與控制傳輸。
5. 拔下介面卡（或關機）後再試一次。晶片冷啟動時下載必須成功，韌體已在執行時則不做任何事。

{: .note }
如果有多張介面卡使用 WinUSB，BlueCaster 會優先使用 Realtek 介面卡並套用其晶片設定。在命令列中，用 `-u` 指定介面卡後，BlueCaster 只會使用該介面卡。在視窗中，請在您的介面卡的卡片上按 **使用此介面卡**。

接著透過視窗測試：

- 串流到耳機一段時間。
- 確認 **重新啟動藍牙** 與重新插拔都能讓介面卡恢復運作。
- 介面卡啟動期間，**介面卡** 畫面會在藍牙狀態下方顯示載入程式的狀態（「正在載入 42%」或載入失敗）。在開發人員模式下，介面卡就緒後狀態仍會顯示，並附上您的 `step()` 名稱與結果。

## 步驟 8：開啟 pull request {#step-8-open-the-pull-request}

開啟之前，請在儲存庫根目錄執行以下檢查（環境準備請參閱 [建置](building)）。`cargo test` 也會檢查您在步驟 6 對 `links.rs` 的修改（第 12 項）。

```bat
cargo fmt --all
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
python tools/check_lang.py
```

`pwsh ./build.ps1 -Test` 會建置 BlueCaster 並執行上述所有檢查。

- Clippy 也會檢查命名：名為 `PatchState` 的 `State` 變體會因 `enum_variant_names` 而失敗，請改名為 `Patch`。
- `check_lang.py` 可能會回報您修改之前就已存在的「long hints left」。您只需要修正錯誤與缺少的鍵。
- 視窗的測試使用虛構的不支援介面卡（MediaTek 與 Qualcomm）。請維持原樣。

在 pull request 中：

- 以目前的 `develop-v*` 分支為基礎。
- 說明您測試了哪些介面卡（產品、VID:PID、晶片），以及冷啟動與暖啟動的情況，並附上一份探測報告與一次下載的 HCI 擷取。
- 說明載入程式中的資訊來自何處。
