---
title: 安裝設定
layout: default
parent: 首頁
nav_order: 1
---

# 安裝設定
{: .no_toc }

## 目錄
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## 必要條件 {#prerequisites}

- **Windows 10 / 11** (x64 或 ARM64)
- **供 BlueCaster 使用的 USB 藍牙介面卡。** 最好使用另一張獨立的介面卡。USB 類型的內建介面卡也可以使用，但這段期間 Windows 將無法使用藍牙（請參閱 [步驟 2](#winusb)）。

BlueCaster 會自動為介面卡指派 WinUSB 驅動程式，因此不需要 [Zadig](#zadig)。

使用 Linux 或 Mac？請參閱 [Linux](#linux) 或 [macOS](#macos)。對這兩個系統的支援都仍為實驗性。

## 安裝 BlueCaster {#installing-bluecaster}

每個 [發行版本](https://github.com/SeiyaFunaokaJP/BlueCaster/releases) 都提供兩種形式，內含的檔案相同。

| | 安裝程式 | 免安裝版 |
|:--|:--|:--|
| 檔案 (x64) | `BlueCaster-<version>-win64-setup.exe` | `BlueCaster-<version>-win64-portable.zip` |
| 檔案 (ARM64) | `BlueCaster-<version>-arm64-setup.exe` | `BlueCaster-<version>-arm64-portable.zip` |
| 啟動方式 | 「開始」功能表項目 **BlueCaster** | 解壓縮到任意位置，然後執行 `bluecaster.exe` |
| 更新 | **設定 > 更新 > 立即更新** | 應用程式只會通知您 |
| 程式位置 | `%LOCALAPPDATA%\BlueCaster\` | 解壓縮的位置 |

- 安裝程式不需要系統管理員權限，並會新增解除安裝程式。
- 免安裝版需要把 `bluecaster.exe`、`bluecaster-core.exe` 與 `bluecaster-driver.exe` 放在同一個資料夾。
- 兩種形式都會把設定、設定檔、連結金鑰與韌體儲存在 `%APPDATA%\BlueCaster`，因此可以互相切換。

{: .warning }
解除安裝時會刪除 `%APPDATA%\BlueCaster`，除非您關閉 **刪除使用者資料**。

要從 v1 或 2.0.x（A2DP Windows Bridge）升級嗎？直接在舊版本上執行安裝程式即可。設定與配對都會沿用（[詳細資訊](upgrading#from-v1)）。

## 步驟 1：首次執行設定 {#first-run}

請插入 USB 藍牙介面卡並啟動 BlueCaster。**設定精靈** 以四個步驟帶您完成第一次連線。

- 還沒有任何音訊裝置，或沒有介面卡使用 WinUSB 時，精靈會自動開啟。
- **稍後設定** 會略過其餘步驟。**設定 > 進階 > 執行設定精靈** 可再次開啟精靈。

### 1. 選擇介面卡 {#1-choose-the-adapter}

- 如果沒有看到您的介面卡，請插入後按 **重新整理**。
- 標示為 **不支援** 的介面卡無法選取。

### 2. 驅動程式與韌體 {#2-driver-and-firmware}

**準備此介面卡** 會把介面卡的驅動程式替換為 WinUSB（[步驟 2](#winusb)），並下載介面卡所需的 Realtek 韌體（[韌體](#firmware)）。Windows 會要求系統管理員權限。

{: .warning }
BlueCaster 使用這張介面卡期間，Windows 透過這張介面卡配對的裝置（例如鍵盤或滑鼠）在 Windows 中將無法使用。**準備此介面卡** 會先列出這些裝置，按 **取消** 即可讓這些裝置繼續運作。使用自有 USB 接收器的裝置不受影響。

### 3. 尋找音訊裝置 {#3-find-your-audio-devices}

1. 讓音訊裝置進入配對模式。掃描會自動開始。
2. 按裝置旁的 **連線**，或輸入位址後按 **使用**。
3. BlueCaster 會儲存裝置並連線，編解碼器設為「自動」（裝置支援的最佳編解碼器）。

- **新增裝置** 會中斷目前裝置的連線，並掃描另一個裝置。
- **匯入 Windows 的配對** 會帶入 Windows 透過這張介面卡配對過的裝置（[步驟 3](#headphones)）。
- 沒有裝置也可以按 **下一步**。音訊裝置之後可以在 **音訊裝置** 畫面新增。

#### 虛擬音訊線 {#virtual-cables}

BlueCaster 會依已安裝的音訊線，為新裝置選擇輸出來源與麥克風用的音訊線（[詳細資訊](usage#microphone-cables)）。

| 音訊線 | 建議用途 | 在設定精靈中 |
|:--|:--|:--|
| Hi-Fi Cable | 聲音（增加的延遲最少） | **下載** 會開啟 VB-Audio 的網頁 |
| VB-CABLE | 耳機的麥克風 | **安裝** 會下載並安裝 VB-Audio 的套件（1.3 MB） |

- 如果安裝 VB-CABLE 時沒有出現系統管理員權限的提示，請重新啟動 Windows。
- 之後安裝音訊線時，BlueCaster 會重新設定自動設定過的裝置。

{: .note }
兩者都是 VB-Audio 的捐贈軟體（[vb-cable.com](https://vb-cable.com/)）。BlueCaster 並未隨附 VB-CABLE，捐款歸 VB-Audio 所有。公司及其他組織每次安裝都需取得授權（[授權](https://vb-audio.com/Services/licensing.htm)）。

### 4. 一般設定 {#4-general-settings}

「設定」中也有這些選項。首次設定會開啟 **隨 Windows 啟動** 與 **在系統匣中啟動**。

## 步驟 2：為介面卡指派 WinUSB {#winusb}

BlueCaster 透過 WinUSB（Windows 內建的通用 USB 驅動程式）直接控制介面卡。

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 60
---
flowchart LR
    win["Windows 驅動程式<br>介面卡供 Windows 使用"] -->|"準備此介面卡"| usb["WinUSB<br>介面卡供 BlueCaster 使用"]
    usb -->|"還原原始驅動程式"| win
```

設定精靈的 **準備此介面卡** 會自動完成這個步驟。若要手動操作，請在 **介面卡** 畫面上按一下 **替換為 WinUSB 驅動程式**。

如果驅動程式那一行顯示 **請重新插拔或重新啟動 Windows**，請拔下介面卡再重新插入（內建介面卡則請重新啟動 Windows）。在此之前，連線都會失敗，並顯示 `failed to initialize WinUSB (error 50)`。

{: .warning }
介面卡使用 WinUSB 期間，Windows 本身的藍牙無法使用這張介面卡。如果把內建介面卡交給 BlueCaster，在還原驅動程式之前，**電腦將完全無法使用 Windows 藍牙**（滑鼠、鍵盤與其他音訊裝置都無法使用）。

### 把介面卡交還給 Windows {#giving-the-adapter-back-to-windows}

**介面卡** 畫面上的 **還原原始驅動程式** 會把介面卡交還給 Windows 藍牙。

- Windows 一次只會使用一張藍牙介面卡。如果另一張介面卡正在使用中，請在裝置管理員中停用另一張，再重新插拔這張。
- Windows 曾透過這張介面卡配對的耳機，不必重新配對就能在 Windows 中連線。BlueCaster 會把新的金鑰交給 Windows。
- LE 裝置（LE Audio）必須在 Windows 中重新配對。開發人員模式也可以嘗試轉移 LE 金鑰（[進階](advanced#developer-debug)）。

### 解除安裝時 {#when-you-uninstall}

| 選項 | 作用 | 預設 |
|:--|:--|:--|
| **還原原本的藍牙驅動程式** | 還原 BlueCaster 指派過 WinUSB 的每張介面卡 | 開啟 |
| **刪除使用者資料** | 刪除 `%APPDATA%\BlueCaster` 中的設定、編解碼器、配對與韌體 | 開啟 |
| **移除 VB-CABLE**、**移除 Hi-Fi Cable** | 解除安裝該虛擬音訊線 | 關閉，因為其他應用程式也可能在使用 |

- 以 Zadig 設定的介面卡，**還原原本的藍牙驅動程式** 預設為關閉。開啟後，由 Windows 為這些介面卡選擇驅動程式。
- 更新與無訊息解除安裝（`/S`）都會保留 WinUSB 與使用者資料。

### 改用 Zadig {#zadig}

以 [Zadig](https://zadig.akeo.ie/) 安裝的 WinUSB 驅動程式也一樣可以使用：

1. 在 Zadig 中選擇 **Options > List All Devices**。
2. 選取您的 USB 藍牙介面卡。
3. 選擇 **WinUSB**，然後按一下 **Replace Driver**。

### 在裝置管理員中手動操作 {#device-manager}

如果 BlueCaster 的清單中沒有這張介面卡，或 **介面卡** 畫面上的按鈕操作失敗，請使用裝置管理員（以滑鼠右鍵按一下 **開始**）。這兩項操作都需要系統管理員權限。

**替換為 WinUSB 驅動程式**

1. 在 **藍牙** 下方找到介面卡。**檢視 > 依連線排列裝置** 可協助您區分這張介面卡與內建的藍牙。
2. 以滑鼠右鍵按一下介面卡 > **更新驅動程式** > **瀏覽電腦上的驅動程式** > **讓我從電腦上的可用驅動程式清單中挑選**。
3. 如果 Windows 詢問裝置類型，請選擇 **通用序列匯流排裝置**。
4. 取消勾選 **顯示相容硬體**，製造商與型號都選擇 **WinUsb 裝置**，按一下 **下一步** 並確認。
5. 重新啟動 BlueCaster，或重新開啟 **介面卡** 畫面。

**還原原本的驅動程式**

1. 在 **通用序列匯流排裝置** 下方，以滑鼠右鍵按一下介面卡 > **解除安裝裝置**。如果驅動程式來自 Zadig，請同時勾選 **嘗試移除此裝置的驅動程式**。
2. 拔下介面卡再重新插入。Windows 會安裝自己的驅動程式。
3. 如果介面卡之後帶有黃色標記（例如代碼 31），請選擇 **更新驅動程式** > **瀏覽電腦上的驅動程式** > **讓我從電腦上的可用驅動程式清單中挑選** > **一般藍牙介面卡**。

## 步驟 3：尋找耳機 {#headphones}

讓耳機進入配對模式，然後在 **音訊裝置** 畫面按 **新增裝置 > 掃描裝置**。掃描會持續 30 秒。在設定精靈中，掃描會持續到有裝置連線為止。

### 手動輸入位址 {#entering-the-address-by-hand}

如果掃描找不到耳機，請在 **手動：** 欄位輸入耳機的藍牙位址，然後按一下 **使用**。常見的格式都可以，例如 `AA:BB:CC:DD:EE:FF` 或 `AABBCCDDEEFF`。

若要查看已與 Windows 配對的耳機位址，請開啟 **設定 > 藍牙與裝置**，按一下裝置，再按 **內容**。

### 匯入 Windows 的配對 {#importing-pairings-from-windows}

Windows 透過這張介面卡配對的耳機，可以沿用原本的配對。

- 設定精靈中的 **匯入 Windows 的配對** 會列出這些裝置。匯入的裝置不必進入配對模式即可連線。
- **仍要新增** 會把這類裝置當成新裝置重新配對。

其他內容請參閱 [使用方式](usage)。

---

## 韌體（Realtek 介面卡） {#firmware}

採用 Realtek 晶片的介面卡（例如 TP-Link UB500）需要 Realtek 的韌體。CSR 介面卡不需要韌體。其他晶片請參閱 [建議的介面卡](#adapters)。

{: .note }
沒有韌體時，Realtek 介面卡仍會開啟，看起來一切正常，但連線或串流會失敗。介面卡會保留已載入的韌體直到斷電為止，因此即使刪除檔案，在重新啟動或重新插拔之前都不會有影響。

### 在應用程式中（下載引導） {#in-the-app-guided-download}

**介面卡** 畫面與設定精靈會顯示韌體狀態。顯示 **找不到韌體** 時，也會列出缺少的檔案名稱。**不需要 Realtek 檔案** 表示晶片設為 **非 Realtek**。

**下載韌體** 會從 linux-firmware (kernel.org) 下載檔案，檢查後儲存到韌體資料夾。這些檔案不屬於 BlueCaster，只有在您要求時才會下載。

### 手動下載 {#manual-download}

1. **開啟下載頁面** 會開啟 [linux-firmware/rtl_bt](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/rtl_bt)。請下載適用於您晶片的韌體與 config `.bin` 檔案（例如 `rtl8761bu_fw.bin` 與 `rtl8761bu_config.bin`）。
2. **開啟韌體資料夾** 會開啟 `%APPDATA%\BlueCaster\firmware`。請把兩個檔案放到這裡。

{: .note }
這些 Realtek 專有檔案來自 linux-firmware 專案。再散布條款請參閱 [WHENCE](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/WHENCE)。

### 搭配 Realtek Windows 驅動程式的 RTL8761B {#rtl8761b-with-realteks-windows-driver}

若已安裝 Realtek 的 Windows 驅動程式，RTL8761B 介面卡（例如 TP-Link UB500）就不需要下載韌體。BlueCaster 會使用該驅動程式的韌體。

若要改為載入韌體資料夾中的檔案，請在該介面卡的韌體區塊選取 **使用自訂韌體**。選取 **使用驅動程式的韌體** 即可切換回來。

### 其他廠商 {#other-vendors}

其他廠商的介面卡會以標籤顯示韌體的來源：

| 標籤 | 廠商 | 備註 |
|:--|:--|:--|
| **來自 MediaTek 的驅動程式** | MediaTek | 請保留廠商的 Windows 驅動程式 |
| **來自 Qualcomm 的驅動程式** | Qualcomm | 請保留廠商的 Windows 驅動程式 |
| **來自 Wi-Fi 驅動程式** | Marvell | 請保持 Wi-Fi 開啟 |
| **來自韌體資料夾** | Intel | 請參閱 [Intel 詳細資訊](#intel-details) |
| **選用** | Broadcom | 請參閱 [Broadcom 詳細資訊](#broadcom-details) |
| **不需要** | CSR、Barrot、Actions、Realtek RTL8761C | |

載入後，標籤會顯示 **已載入** 或 **未載入**。

### 藍牙晶片設定 {#bluetooth-chip-setting}

**介面卡** 畫面上的 **藍牙晶片** 清單，決定 BlueCaster 是否要上傳 Realtek 韌體：

| 選項 | 意義 |
|:-------|:--------|
| **自動**（預設） | 為已知的 Realtek 介面卡選擇晶片。其他介面卡不會上傳 Realtek 韌體 |
| **非 Realtek** | 一律不上傳 Realtek 韌體 |
| **RTL8761BU**、**RTL8822CU**、... | 適用於「自動」無法辨識的 Realtek 介面卡，例如 OEM 產品 |
| **Custom** | 上傳韌體資料夾中的 `custom_fw.bin` 與 `custom_config.bin`，取代晶片本身的檔案。僅適用於「自動」能辨識的 Realtek 介面卡 |

{: .warning }
請勿為非 Realtek 介面卡選擇 Realtek 晶片或 **Custom**，否則介面卡可能無法啟動。

---

## 建議的介面卡 {#adapters}

支援藍牙 5.0 以上的 USB 介面卡最適合 LDAC 等高位元率。使用者試過的介面卡與耳機，請參閱 [已驗證的硬體](hardware)。

| 晶片組 | 產品範例 | 韌體 | 備註 |
|:--------|:-----------------|:---------|:------|
| Realtek | TP-Link UB500, RTL8761BU | 來自 Realtek 的驅動程式，或 [下載](#firmware) | 測試最完整 |
| Realtek | RTL8852BD（`0BDA:B853`）、RTL8852BT | 來自 Realtek 的 Windows 驅動程式，或記錄中列出的檔案 | 尚未在實際硬體上測試 |
| Realtek | RTL8922A（`0BDA:D922`） | 來自 Realtek 的 Windows 驅動程式，或記錄中列出的檔案 | 可用，包含 LE Audio |
| Realtek | RTL8761C 接收器（ASUS USB-BT540、USB-BT600、Edimax `7392:F611`） | 不需要 | 隨插即用 |
| Realtek | RTL8922D | – | 不支援（[協助加入支援](chip-support)） |
| CSR | CSR8510 接收器 | 不需要 | 隨插即用 |
| Barrot | Bluetooth 5.3 / 5.4 / 6.0 接收器（`33FA:0001`、`33FA:0010`、`33FA:0012`） | 不需要 | 目前有兩份使用者回報 |
| Barrot | Bluetooth 6.0 接收器（`33FA:0013`、`33FA:0014`） | 不需要 | 尚未在實際硬體上測試 |
| Marvell | Microsoft Surface Pro / Surface Book（88W8897） | 來自 Wi-Fi 驅動程式：請保持 Wi-Fi 開啟 | 尚未在實際硬體上測試 |
| Actions | ATS2851 接收器（`10D7:B012`） | 不需要 | 尚未在實際硬體上測試 |
| Broadcom | ASUS BT400 (BCM20702) 及其他 BCM20702 / BCM20703 / BCM43142 | 選用的修補檔（[詳細資訊](#broadcom-details)） | 沒有修補檔也能運作 |
| Intel | 7260 / 3160 / 7265 / 3165 / 3168 / 8260 / 8265 / 9260 / 9560 / AX200 / AX201 / AX210 / AX211 | `ibt-*.sfi` + `ibt-*.ddc`（[詳細資訊](#intel-details)） | 從 Intel 驅動程式讀取檔案的功能尚未在實際硬體上測試 |
| MediaTek | MT7925、MT7927、MT7922、MT7921、MT7920、MT7902（AMD RZ717、RZ738、RZ616、RZ608） | 來自 MediaTek 驅動程式的 `BT_RAM_CODE_MT*_hdr.bin`，或 linux-firmware `mediatek/` | MT7927、MT7920 與 MT7902 尚未在實際硬體上測試 |
| MediaTek | MT7663 | 來自 MediaTek 驅動程式的修補檔，或記錄中列出的檔案 | 尚未在實際硬體上測試 |
| Qualcomm | WCN785x（FastConnect 7800） | 來自 Qualcomm 的驅動程式，或 linux-firmware `qca/` | 可用，包含麥克風。目前有一則使用者回報 |
| Qualcomm | QCA61x4、QCA9377、WCN6855（FastConnect 6900） | 來自 Qualcomm 的驅動程式，或 linux-firmware `qca/` | 尚未在實際硬體上測試 |
| Qualcomm Atheros | AR3012 及其他 AR30xx（較舊的筆記型電腦） | 來自 Qualcomm Atheros 的驅動程式，或記錄中列出的檔案 | 尚未在實際硬體上測試 |
| MediaTek、Qualcomm | MT7935、MT7630、MT7650、QCA6290 | – | 不支援（[協助加入支援](chip-support)） |

從 linux-firmware 取得的檔案，或記錄中列出的檔案，請放入韌體資料夾。

### 在多張介面卡之間選擇 {#choosing-between-several-adapters}

如果您在 **設定精靈** 中從多張介面卡裡選了一張，BlueCaster 就會使用該介面卡；否則會使用找到的第一張 WinUSB 介面卡。若要使用另一張，請在 **介面卡** 畫面中該介面卡的卡片上按 **使用此介面卡**。

### Broadcom 詳細資訊 {#broadcom-details}

- 若已安裝 Broadcom 的 Windows 驅動程式，BlueCaster 會上傳該驅動程式中的修補檔。韌體資料夾中的 PatchRAM `.hcd` 會優先使用。
- 如果修補檔上傳失敗，BlueCaster 會請您重新插拔介面卡，之後就會略過修補檔。
- 驅動程式的修補檔尚未在實際硬體上測試。

### Intel 詳細資訊 {#intel-details}

- 冷開機後，介面卡需要記錄中列出的 `ibt-*.sfi` 與 `ibt-*.ddc` 檔案。
- 若已安裝 Intel 的 Windows 驅動程式，BlueCaster 會從中讀取這些檔案。否則，請將 linux-firmware `intel/` 內的檔案放入韌體資料夾。
- 7260 / 3160 / 7265 / 3165 / 3168 不需要檔案。

---

## Linux（實驗性） {#linux}

目前還沒有 Linux 版的發行檔，但您可以 [從原始碼建置](building#linux) BlueCaster。BlueCaster 尚未在 Linux 上以實際的 USB 介面卡測試過，視窗也尚未在實際的 Linux 桌面上測試過。本指南使用 BlueCaster 的命令列程式 `bluecaster-core`。

在 Linux 上不需要安裝驅動程式。BlueCaster 可以用兩種方式使用介面卡，並會自動選擇其中一種：

| | 透過系統的驅動程式 | 直接使用 |
|:--|:--|:--|
| 介面卡 | Linux 支援的所有藍牙介面卡，包含內建介面卡 | 僅部分 USB 介面卡 |
| 耳機麥克風 | 不支援 | 支援，尚未在硬體上測試 |
| 準備工作 | 安裝一個小型輔助程式 | 安裝一條 udev 規則 |
| 一律使用此方式的選項 | `--adapter-way system` | `--adapter-way direct` |

請先使用系統的驅動程式，它支援的介面卡最多。如果兩種方式都已準備好，BlueCaster 會依介面卡的晶片來選擇：

- **晶片不需要韌體**：BlueCaster 會直接使用介面卡。
- **晶片需要韌體**：BlueCaster 會使用系統的驅動程式，因為它已經載入韌體。若要在這類介面卡上使用耳機麥克風，請將**介面卡 > 介面卡存取方式**設為**直接**，或加上 `--adapter-way direct`。

兩種方式都尚未在實際的介面卡上測試過 LE Audio。

{: .warning }
BlueCaster 使用介面卡期間，系統本身的藍牙無法使用這張介面卡。透過這張介面卡連線的鍵盤、滑鼠與其他裝置都會中斷連線。

### 安裝 Debian 套件 {#linux-package}

在 Debian 與 Ubuntu 上，安裝兩個套件就能裝好 BlueCaster，並同時準備好兩種方式，因此可以略過下方的手動步驟。

- **`bluecaster`**：BlueCaster 的視窗。
- **`bluecaster-core`**：播放聲音的程式，並負責設定介面卡。若要使用視窗，必須安裝此套件。

目前還沒有可供下載的套件，但您可以自行建置：

1. 安裝[建置所需的軟體](building#linux)與 cargo-about：

   ```bash
   cargo install cargo-about --locked
   ```

2. 先建置 BlueCaster，再建置套件：

   ```bash
   cargo build --release --locked -p bluecaster-core-exe -p bluecaster-hci-open
   cargo build --release --locked -p bluecaster-ui
   sh packaging/linux/build-deb.sh
   ```

3. 安裝套件：

   ```bash
   sudo apt install ./target/dist/bluecaster_*.deb ./target/dist/bluecaster-core_*.deb
   ```

4. 如果介面卡原本就已插入，請拔下再重新插入。

現在您可以從應用程式選單開啟 BlueCaster。若要使用命令列，可在任何資料夾中執行 `bluecaster-core`。

- **沒有桌面環境**：只安裝 `bluecaster-core` 套件。BlueCaster 會在背景或命令列中執行。
- **更新**：建置並安裝新的套件。之後不需要執行任何指令碼。
- **解除安裝**：執行 `sudo apt remove bluecaster bluecaster-core`。您的設定與配對資訊會保留。
- **先前手動設定過**：請使用 `sudo rm -rf /usr/local/libexec/bluecaster /etc/udev/rules.d/60-bluecaster.rules` 移除舊檔案。

### 登入時啟動 BlueCaster {#linux-autostart}

如果您安裝了套件，BlueCaster 可以從您登入時起在背景執行。請選擇下列其中一種方法：

- **使用 BlueCaster 視窗**：開啟 **設定 > 一般 > 登入時啟動**。如果同時開啟 **在系統匣中啟動**，則只會顯示系統匣圖示。桌面沒有系統匣時，會改為開啟視窗。

- **使用 systemd**：BlueCaster 當機後也會自動重新啟動。

  ```bash
  systemctl --user enable --now bluecaster.service
  ```

  若要關閉此功能，請執行 `systemctl --user disable --now bluecaster.service`。

- **使用桌面環境的自動啟動功能**：如果沒有安裝視窗程式，且系統沒有 systemd，請使用此方法。

  ```bash
  mkdir -p ~/.config/autostart
  cp /usr/share/doc/bluecaster-core/examples/BlueCaster.desktop ~/.config/autostart/
  ```

  若要關閉此功能，請從該資料夾刪除 `BlueCaster.desktop`。

BlueCaster 在背景執行時，其他程式可以透過它的 [socket](integration#socket) 控制 BlueCaster。若要結束 BlueCaster，請執行 `bluecaster-core --quit`。

### 透過系統的驅動程式使用 {#linux-system-driver}

1. 建置 BlueCaster 與輔助程式：

   ```bash
   cargo build --release -p bluecaster-core-exe -p bluecaster-hci-open
   ```

2. 安裝輔助程式。指令碼需要 `setcap`（在 Debian 與 Ubuntu 上是 `libcap2-bin` 套件，在 Fedora 上是 `libcap`）。

   ```bash
   sudo sh packaging/linux/install-helper.sh
   ```

3. 以耳機的藍牙位址啟動 BlueCaster：

   ```bash
   target/release/bluecaster-core --cli -d XX:XX:XX:XX:XX:XX
   ```

   如果您也安裝了 udev 規則，而且介面卡的晶片不需要韌體，請加上 `--adapter-way system`。

   如果耳機已在系統的藍牙設定中配對，可以省略 `-d`，BlueCaster 會連線到第一個已配對的音訊裝置。執行 `target/release/bluecaster-core -l` 可列出已配對的裝置及其位址。耳機仍須與 BlueCaster 另外配對，因此第一次連線時請讓耳機進入配對模式。

- **權限**：輔助程式會替 BlueCaster 開啟介面卡，因此執行 BlueCaster 時不需要 `sudo`。這部電腦的所有使用者都能使用輔助程式。
- **更新**：更新 BlueCaster 之後，請再執行一次安裝指令碼。
- **介面卡使用中**：如果 BlueCaster 回報介面卡正在使用中，請在系統設定中關閉藍牙，然後再試一次。
- **藍牙已關閉**：如果 BlueCaster 回報藍牙已關閉，請關閉飛航模式，或在系統設定中開啟藍牙，然後再試一次。
- **把介面卡交還給系統**：結束 BlueCaster。如果藍牙仍然關閉，請在系統設定中開啟藍牙。

### 直接使用介面卡 {#linux-direct}

1. 安裝原始碼資料夾中的 udev 規則：

   ```bash
   sudo cp packaging/linux/60-bluecaster.rules /etc/udev/rules.d/
   sudo udevadm control --reload
   ```

2. 拔下介面卡再重新插入。

- **把介面卡交還給系統**：結束 BlueCaster。如果系統的藍牙仍然無法使用介面卡，請拔下介面卡再重新插入。
- **韌體**：BlueCaster 會先搜尋自己的韌體資料夾，再搜尋 `/lib/firmware`。`/lib/firmware` 中的壓縮檔（`.zst`、`.xz`）也可以使用。
- **Realtek 介面卡**：適用於 TP-Link UB500 這類介面卡的韌體載入程式是新寫的，尚未在實際硬體上測試。請參閱 [Linux 上的 Realtek 晶片](chip-support#realtek-chips-on-linux)。

### 選擇介面卡 {#linux-choose-adapter}

如果電腦有多張介面卡，請用 `-u` 選擇其中一張。若要選擇 BlueCaster 使用介面卡的方式，請加上 `--adapter-way`，或在視窗中變更**介面卡 > 介面卡存取方式**。這兩個命令列選項可搭配 `--cli` 使用，也可在 BlueCaster [於背景執行](integration#socket) 時使用。

| 選項 | 作用 |
|:--|:--|
| `-u 0bda:8771` | 使用具有此廠商識別碼與產品識別碼的 USB 介面卡 |
| `-u hci0` | 使用系統稱為 `hci0` 的介面卡。`ls /sys/class/bluetooth` 會列出名稱 |
| `--adapter-way auto` | 自動選擇使用介面卡的方式（預設） |
| `--adapter-way direct` | 一律直接使用介面卡 |
| `--adapter-way system` | 一律使用系統的驅動程式 |

如果拔下了介面卡，請插回同一個 USB 連接埠。這樣即使介面卡的 `hci` 名稱變了，BlueCaster 也能再次找到它。

### 選擇要傳送的聲音 {#linux-sound}

BlueCaster 需要 [PipeWire](https://pipewire.org) 搭配 WirePlumber 工作階段管理員才能擷取聲音。Ubuntu、Fedora 與 Debian（搭配 GNOME）目前的桌面版預設使用 PipeWire。如果系統使用 PulseAudio，請先切換到 PipeWire。

| 選項 | 傳送的聲音 | 喇叭 |
|:-------|:------|:--------------|
| 無 | 預設輸出裝置的聲音 | 繼續播放 |
| `-m virtual` | 應用程式播放到 **BlueCaster** 輸出裝置的所有聲音 | 沒有聲音 |
| `-m virtual --audio-device <name>` | PipeWire 節點名稱為 `<name>` 的輸出裝置的聲音 | 沒有聲音，除非您選擇的是喇叭本身的裝置 |
| `-m app --app <name>` | 單一應用程式的聲音，例如 `firefox` | 繼續播放 |

- **如果只想從耳機聽到聲音**，請使用 `-m virtual`。BlueCaster 會新增一個名為 **BlueCaster** 的輸出裝置，並在串流期間將這個裝置設為預設裝置。串流結束後，BlueCaster 會還原先前的預設輸出裝置。
- **不加選項時**，喇叭也會繼續播放。即使將喇叭靜音，耳機仍會繼續播放。
- 如果在串流期間變更預設輸出裝置，BlueCaster 會切換到新的裝置。
- **音量**：BlueCaster [在背景執行](integration#socket)時，喇叭的音量滑桿也會調整耳機的音量，按下耳機上的音量按鈕時，滑桿也會跟著移動。串流結束後，喇叭會恢復先前的音量。使用 `--cli` 時，兩者的音量互不影響。
- **使用 `-m virtual` 時的音量**：**BlueCaster** 輸出裝置的音量滑桿會變更傳送到耳機的音訊音量。耳機本身的音量維持不變。
- **只傳送一個應用程式的聲音**：`<name>` 是應用程式的執行檔名稱，例如 `firefox`。如果應用程式尚未執行，BlueCaster 會等到它啟動。
- **如果電腦忙碌時聲音斷斷續續**，請在 BlueCaster 的記錄中尋找 `normal priority`。如果找到這段文字，請安裝 `rtkit` 套件，然後重新啟動 BlueCaster。

### 使用耳機的麥克風 {#linux-microphone}

若要使用耳機的麥克風，BlueCaster 需要[直接使用介面卡](#linux-direct)。

耳機連線期間，系統中會有一個名為 **BlueCaster Microphone** 的輸入裝置。請在應用程式或系統的音效設定中，選擇這個裝置作為麥克風。應用程式開始錄音時，耳機的麥克風會自動開啟，錄音結束後自動關閉。不需要虛擬音源線。

在 BlueCaster 的視窗中，新耳機預設就會使用這項設定。在命令列中，請加上 `--headset-mic auto`：

```bash
target/release/bluecaster-core --cli -d XX:XX:XX:XX:XX:XX --headset-mic auto
```

| 選項 | 麥克風聲音的去向 |
|:-------|:------|
| 無 | **BlueCaster Microphone** 輸入裝置 |
| `--mic-output <name>` | 使用此名稱的輸出裝置 |
| `--mic-output <file>.wav` | WAV 檔案 |

- 若要讓麥克風在耳機連線期間一直開啟，請使用不加 `auto` 的 `--headset-mic`。
- BlueCaster 在 Linux 上的麥克風功能尚未以實際的耳機測試過。

### 解鎖金鑰圈 {#linux-keyring}

BlueCaster 會加密已儲存的配對資訊。加密所用的金鑰儲存在桌面的金鑰圈中，例如 GNOME Keyring 或 KWallet。

- **如果桌面要求解鎖金鑰圈**，請輸入金鑰圈的密碼。這通常與您的登入密碼相同。
- **如果一分鐘內沒有解鎖金鑰圈**，BlueCaster 將無法讀取已儲存的配對資訊，也無法儲存新的配對資訊。若要再次顯示解鎖提示，請重新啟動 BlueCaster。
- **如果系統沒有金鑰圈**，BlueCaster 會將配對資訊以未加密的形式儲存在 `~/.config/bluecaster/pairing` 中。只有您的使用者帳戶可以讀取這些檔案。

### 媒體按鈕、通知與睡眠 {#linux-desktop}

- **媒體按鈕**：耳機上的播放、暫停、停止與切換曲目按鈕可以控制正在播放的媒體播放器，或您上次使用的播放器。播放器必須支援桌面的媒體控制功能。
- **曲目資訊**：LE Audio 耳機還可以讀取目前曲目的標題、長度與播放位置。
- **通知**：BlueCaster [在背景執行](integration#socket)時，桌面會在耳機連線或電量不足時顯示通知。
- **睡眠**：電腦從睡眠中喚醒後，BlueCaster 會重新連線到耳機。這項功能需要 systemd 或 elogind。
- **系統匣**：如果桌面提供系統匣，BlueCaster 會在其中顯示圖示。您可以從圖示的選單連接裝置或中斷連線，以及結束 BlueCaster。在 GNOME 上，顯示系統匣圖示需要安裝擴充功能。

這些功能尚未以實際的耳機或桌面環境測試過。

## macOS（實驗性） {#macos}

macOS 版 BlueCaster 才剛推出，尚未以實際的藍牙介面卡或耳機測試過。目前還沒有 macOS 版的發行檔，但您可以 [從原始碼建置](building#macos) 這個應用程式。

您需要：

- **macOS 14.6 以上版本**
- **供 BlueCaster 使用的 USB 藍牙介面卡**

在 macOS 上不需要安裝驅動程式。

### 第一次打開 BlueCaster {#macos-first-start}

BlueCaster 沒有使用 Apple 憑證簽署，因此 macOS 會阻擋下載的版本（例如測試版）。若要允許打開，請依下列步驟操作：

1. 打開 `.dmg` 檔案，將 BlueCaster 拖到**應用程式**檔案夾。
2. 打開 BlueCaster，然後關閉 macOS 顯示的訊息。
3. 前往**系統設定 > 隱私權與安全性**，按一下**強制打開**。

在 macOS 14 上，也可以按住 Control 鍵並按一下應用程式，然後選擇**打開**。

### 權限 {#macos-permissions}

macOS 可能會要求下列權限：

| 權限 | BlueCaster 的用途 |
|:--|:--|
| 系統錄音 | 將 Mac 的聲音傳送到耳機 |
| 麥克風 | 傳送麥克風或其他音訊輸入的聲音 |
| 區域網路 | 與網路上的其他電腦分享聲音 |
| 鑰匙圈 | 保護已儲存的配對資訊 |
| 通知 | 在裝置連線或電量不足時提醒您 |

- **如果耳機沒有聲音**，請在**系統設定 > 隱私權與安全性**中確認已允許 BlueCaster 錄製系統音訊。
- **更新後**，macOS 會再次要求取用鑰匙圈。請按一下**永遠允許**。macOS 也可能會再次要求系統錄音與麥克風的權限。

### 使用耳機的麥克風 {#macos-microphone}

BlueCaster 無法在 macOS 中加入自己的麥克風。若要在應用程式中使用耳機的麥克風，需要一個同時具備輸出與輸入的虛擬音訊裝置，例如 VB-CABLE。

1. 安裝虛擬音訊裝置。
2. 在 BlueCaster 中開啟**音訊裝置**，然後選擇您的耳機。
3. 在**輸入來源**中選擇**自動**，再從清單中選擇該虛擬音訊裝置。
4. 在應用程式中選擇同一個虛擬音訊裝置作為麥克風。

- 應用程式開始錄音時，耳機的麥克風會自動開啟，錄音結束後自動關閉。
- 耳機連線期間，虛擬音訊裝置會成為 Mac 的預設輸入。耳機中斷連線後，BlueCaster 會恢復先前的預設輸入。
- 請勿將同一個虛擬音訊裝置選為 Mac 的聲音輸出或 BlueCaster 的**輸出來源**，否則應用程式可能會一併錄下正在播放的聲音。
- 如果只是用耳機聽 Mac 的聲音，則不需要虛擬音訊裝置。
- 耳機的麥克風尚未在 Mac 上測試過。

### 介面卡正在使用中時 {#macos-adapter}

插入 USB 藍牙介面卡時，macOS 可能會將它用於系統本身的藍牙。這時 BlueCaster 會顯示介面卡正在使用中。請在**系統設定 > 藍牙**中關閉藍牙，然後再試一次。

{: .warning }
關閉藍牙後，所有藍牙裝置都會與 Mac 中斷連線，包括鍵盤與滑鼠。

### 與 Windows 版的差異 {#macos-differences}

- **選單列**：BlueCaster 會在選單列顯示圖示，而不是系統匣圖示。選單中會顯示連線狀態與電池電量。您也可以從選單連接裝置或中斷連線、切換噪音控制模式，以及開啟或結束 BlueCaster。
- **關閉視窗**：聲音會繼續播放，BlueCaster 也會留在 Dock 中。若要停止 BlueCaster，請選擇**結束 BlueCaster** 或按下 Cmd+Q。
- **更新**：BlueCaster 會通知您有新版本，但無法在應用程式內安裝。請從發行頁面下載新版本。如果沒有 macOS 版本，請[自行建置](building#macos)。最後，以新版本取代原有的應用程式。
- **耳機按鈕**：若要用耳機的播放/暫停按鈕與切換曲目按鈕控制播放，請在開發人員模式下開啟 **開發者 > 功能 > 用音訊裝置的按鈕控制播放**。此功能尚未在 Mac 上測試過。
