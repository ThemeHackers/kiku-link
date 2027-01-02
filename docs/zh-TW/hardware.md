---
title: 已驗證的硬體
layout: default
parent: 首頁
nav_order: 2.5
---

# 已驗證的硬體
{: .no_toc }

以下是曾與 BlueCaster 搭配使用的介面卡與耳機，資料來自維護者的測試與使用者的回報。

✅ 可用 · ⚠️ 可用但有限制，或部分可用 · ❌ 無法使用 · ❓ 尚未確認

{: .note }
您在其他硬體上試過 BlueCaster 嗎？請填寫[裝置回報表單](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/new?template=device_report.yml)。將 **診斷 > 複製診斷資訊** 複製的文字貼到 Notes 欄位，即可附上晶片、驅動程式和韌體資訊。

## 目錄
{: .no_toc .text-delta }

1. TOC
{:toc}

## 藍牙介面卡 {#bluetooth-adapters}

| 介面卡 | 晶片 | USB ID | 類型 | 結果 | 備註 | 來源 |
|:--|:--|:--|:--|:--|:--|:--|
| TP-Link UB500 | Realtek RTL8761BU | 2357:0604 | USB 接收器 | ✅ 測試最完整 | 韌體 `rtl8761bu`。不支援 LE Audio | 維護者；[#84](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/84)、[#87](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/87) |
| 通用 RTL8761B 接收器 | Realtek RTL8761BU | 0BDA:A729 | USB 接收器 | ✅ | 韌體 `rtl8761bu`。不支援 LE Audio | [#66](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/66)、[#86](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/86) |
| 筆電內建的 Realtek RTL8852BE | Realtek RTL8852BU | 0BDA:4853 | 內建 | ✅ | 韌體 `rtl8852bu` | [#81](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/81) |
| 筆電內建的 Realtek RTL8922A | Realtek RTL8922A | 0BDA:D922 | 內建 | ✅ | LE Audio，包含麥克風 | [#662](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/662), [#686](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/686) |
| ASUS BT400 | Broadcom BCM20702 | 0B05:17CB | USB 接收器 | ✅ | 不需要韌體檔案 | [#18](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/18)、[#27](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/27)、[#30](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/30) |
| ASUS USB-BT600 | Realtek RTL8761C | 0B05:1D70 | USB 接收器 | ✅ | LE Audio 與 Auracast（最多同時兩路廣播） | [#498](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/498)、[#1212](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/1212) |
| ASUS USB-BT540 | Realtek RTL8761C | 0B05:1BEF | USB 接收器 | ✅ | LE Audio，包含麥克風 | [#498](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/498) |
| 「Realtek Bluetooth 6.0」接收器 | Realtek RTL8761B | 0BDA:A760 | USB 接收器 | ✅ | 不支援 LE Audio | [#208](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/208) |
| Edimax Bluetooth 5.4 Nano USB Adapter | Realtek RTL8761C | 7392:F611 | USB 接收器 | ✅ | 不需要韌體檔案。支援 LE Audio 與 Auracast（僅測試過公開廣播） | [#936](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/936) |
| CSR8510 A10 接收器 | CSR8510 | 0A12:0001 | USB 接收器 | ✅ | 不需要韌體檔案 | [#32](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/32) |
| Intel AX211 | Intel AX211 | 8087:0033 | 內建 | ✅ | AAC 與 LDAC。韌體為 linux-firmware `intel/` 中的 `ibt-0180-0041` 或 `ibt-1040-0041`（記錄中會顯示檔案名稱） | [#261](https://github.com/SeiyaFunaokaJP/BlueCaster/pull/261)、[#237](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/237) |
| Intel AX200 | Intel AX200 | 8087:0029 | 內建 | ✅ | LHDC V5 1000 kbps / 192 kHz | [#237](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/237) |
| Intel Wireless-AC 9560 (9560NGW R) | Intel 9560 | 8087:0AAA | 內建 | ✅ | – | [#602](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/602) |
| MediaTek MT7925 | MediaTek MT7925 | 0E8D:7925 | 內建 | ✅ | 韌體取自 MediaTek 的 Windows 驅動程式。LE Audio 尚無法穩定運作 | [#86](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/86) |
| MediaTek MT7922 (AMD RZ616) | MediaTek MT7922 | 0489:E0D8, 0E8D:0616 | 內建 | ✅ | LDAC 990 kbps。LE Audio，包含麥克風 | [#674](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/674), [#983](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/983) |
| MediaTek MT7921 | MediaTek MT7921 | 13D3:3606 | 內建 | ✅ | – | [#432](https://github.com/SeiyaFunaokaJP/BlueCaster/pull/432) |
| Qualcomm FastConnect 7800 | Qualcomm WCN785x | 0489:E10D | 內建 | ✅ | LDAC。麥克風需要 3.2.0-beta.1.alpha.1 以上版本 | [#979](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/979) |
| 「MA530」介面卡 | 未提供 | – | USB 接收器 | ✅ | – | [#3](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/3)、[#9](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/9) |
| UGREEN 藍牙 5.4 與 6.0 接收器 | 未提供 | – | USB 接收器 | ✅ | – | [#11](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/11#issuecomment-6563908711) |

另請參閱 [建議的介面卡](setup#adapters)。

## 耳機 {#headphones}

| 耳機 | 介面卡 | 編解碼器 | 備註 | 版本 | 來源 |
|:--|:--|:--|:--|:--|:--|
| Sony WH-1000XM4 | TP-Link UB500 | ✅ LDAC 990 kbps（最高 96 kHz） · ✅ AAC · ✅ SBC · ✅ SBC XQ 552 kbps | 此型號不支援 aptX。開啟多點連線時無法使用 LDAC | 1.0 – 2.0 | 維護者 |
| Sony WH-1000XM4 | ASUS BT400 | ✅ LDAC 990 kbps、48 kHz / 24 位元 | Windows 10 22H2 | 1.0.12、1.0.15 | [#18](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/18)、[#27](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/27) |
| Sony WH-1000XM6 | 內建 RTL8852BU | ✅ LDAC 990 kbps、48 kHz / 24 位元（5 分鐘內沒有遺失封包） | 請關閉耳機的 LE Audio。第一次連線時請使用配對模式 | 2.0.1、2.0.2-beta.1 | [#81](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/81) |
| Sony WH-1000XM6 | 內建 MediaTek MT7922 | ✅ LC3 248 kbps、48 kHz | 麥克風也能使用。以 3.1.4 測試時，有一次重新連線後才有聲音 | 3.1.4、3.1.6 | [#674](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/674) |
| Sony WF-1000XM5 | 內建 MediaTek MT7922 | ✅ LC3 248 kbps、48 kHz | 兩邊耳機都能正常播放 | 3.0.5-beta.9 | [#674](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/674) |
| Sony ULT WEAR (WH-ULT900N) | 內建 Intel 9560 | ✅ LDAC 990 kbps、48 kHz / 24 位元 | ABR 關閉 | 3.0.5-beta.10 | [#602](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/602) |
| Samsung Galaxy Buds 2 | 內建 Intel AX211 | ✅ SSC 192 kbps、48 kHz / 24 位元 · ✅ AAC · ✅ SBC | 耳機未列出 96 kHz 模式 | 3.0.5-beta.11 | [#700](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/700) |
| EarFun Air Pro 4+ | RTL8761B (0BDA:A729) | ✅ LDAC · ✅ AAC · ✅ SBC · ✅ SBC XQ · ✅ aptX · ✅ aptX Adaptive | | 2.0.2-beta.1、2.0.2-beta.6 | [#86](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/86) |
| EarFun Air Pro 4 | 內建 RTL8922A（0BDA:D922） | ✅ LC3 LL（192/248 kbps @ 48 kHz 立體聲 + LC3 16 kHz 麥克風） · ✅ LC3 · ✅ LDAC · ✅ AAC · ✅ aptX · ✅ aptX Adaptive · ✅ aptX Adaptive LL · ✅ SBC · ✅ SBC XQ | 麥克風開啟時，LC3 LL 以 48 kHz 播放，以 16 kHz 錄音 | 3.0.5-beta.13 | [#686](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/686), [#730](https://github.com/SeiyaFunaokaJP/BlueCaster/pull/730), [#731](https://github.com/SeiyaFunaokaJP/BlueCaster/pull/731) |
| Grado GW100x | 「MA530」 | ✅ aptX | 尚未測試 aptX Adaptive | 1.0.9 | [#9](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/9) |
| LHDC V5 耳機（未提供型號） | RTL8761B | ✅ LHDC V5 1000 kbps / 192 kHz | 請在耳機的 App 中設為 192 kHz 模式。96 kHz 模式只允許 400 kbps | 1.1.1-beta.1 | [#50](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/50) |
| OPPO Enco Free4 | Intel AX200 | ✅ LHDC V5 1000 kbps / 192 kHz（10 分鐘內沒有遺失封包） | BlueCaster 會開啟 Hi-Res 並重新連線。未開啟 Hi-Res 時，耳機只允許 48 kHz 與 400 kbps | 2.0.2-beta.17 | [#237](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/237) |
| OPPO Enco X4 | Intel AX211 | ⚠️ LHDC V5 1000 kbps | 請在耳機的 App 中開啟 Hi-Res。在 1000 kbps 下會掉封包，可能是附近的 Wi-Fi 造成 | 2.0.2-beta.18 | [#237](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/237) |
| JBL Tune 510BT | TP-Link UB500 | ✅ SBC · ⚠️ AAC（無聲） | AAC 的修正（[#89](https://github.com/SeiyaFunaokaJP/BlueCaster/pull/89)）尚未在這個型號上確認 | 2.0.1 | [#43](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/43)、[#84](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/84)、[#87](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/87) |
| Huawei FreeBuds Pro 4 | ASUS BT400 | ✅ AAC 256 kbps · ❓ LDAC | 在設定檔中選擇 LDAC（並關閉自動選擇）後，BlueCaster 會把耳機切換到「音質優先」模式。尚未確認。不支援 L2HC（專有格式） | 1.0.16 | [#30](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/30) |
| Huawei FreeBuds 5i | RTL8761B (0BDA:A760) | ✅ LDAC 990 / 660 kbps · ✅ AAC 256 kbps · ✅ SBC | 只有部分連線會提供 LDAC。不支援華為的編解碼器（0x027D/0x4C36） | 2.0.1 | [#208](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/208) |
| Huawei FreeBuds Neo | RTL8761B (0BDA:A760) | ✅ LDAC 990 kbps · ✅ AAC 256 kbps · ✅ SBC | 在設定檔中選擇 LDAC（並關閉自動選擇）。在壅塞的 2.4 GHz Wi-Fi 環境下，請將 AFH 設為「手動」並指定路由器的通道 | 2.0.2-beta.13 | [#208](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/208)、[#30](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/30) |
| EDIFIER W820NB（雙金標） | CSR8510 A10 | ✅ SBC · ❓ LDAC | LDAC 的修正尚未確認 | 1.0.16 | [#32](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/32) |
| EDIFIER WH950NB | 內建 Qualcomm WCN785x | ✅ LDAC、48 kHz / 24 位元 | 麥克風需要 3.2.0-beta.1.alpha.1 以上版本 | 3.1.9、3.2.0-beta.1.alpha.1 | [#979](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/979) |
| ROSESELSA Ceramics Ultra | UGREEN 藍牙 5.4 / 6.0 | ✅ LDAC · ⚠️ LHDC V5 · ✅ AAC · ✅ SBC | LDAC 最穩定。LHDC V5 偶爾會斷音 | 2.0.1 | [#11](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/11#issuecomment-6563908711) |
| FiiO LC-BT2 | 未提供 | ✅ aptX HD · ✅ aptX Low Latency | | 3.1.6 | [#867](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/867#issuecomment-7674402713) |
| beyerdynamic Free BYRD | 未提供 | ✅ 可正常播放（未提供編解碼器） | BlueCaster 不支援噪音控制 | – | [#931](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/931) |
| FiiO FW5 | 未提供 | ✅ LDAC · ❌ LHDC V3 | 其他編解碼器也都能正常使用。LDAC 需要 FiiO 的測試版韌體。由於沒有開放原始碼編碼器，不支援 LHDC V3 | – | [#931](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/931) |
| Moondrop Pudding | Edimax Bluetooth 5.4 Nano | ✅ LHDC | | 3.1.7-beta.2 | [#936](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/936#issuecomment-7739332558) |
| Creative Aurvana Ace 2 | Edimax Bluetooth 5.4 Nano | ✅ aptX Adaptive · ✅ LE Audio · ✅ 遊戲模式（48 kHz、6.25 ms、每聲道 138 kbps） | 噪音控制可用。僅短時間測試過 | 3.1.7-beta.2 | [#936](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/936) |
| Creative Aurvana Ace Mimi | Edimax Bluetooth 5.4 Nano | ✅ LE Audio · ❌ 遊戲模式 | 選擇遊戲模式時，耳機仍以一般的 10 ms 訊框連線。僅短時間測試過 | 3.1.7-beta.2 | [#936](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/936) |
| Moondrop Pills (ZZZ edition) | Edimax Bluetooth 5.4 Nano | ⚠️ LE Audio | 需在耳機上開啟 LE Audio。有短暫斷續。這款耳機的 LE Audio 本身就不穩定 | 3.1.7-beta.2 | [#936](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/936#issuecomment-7739332558) |
| OnePlus Bullets Wireless Z3 | ASUS USB-BT600 | ✅ AAC 250 kbps | 麥克風在自動模式下可用（六天內使用 291 次）。Windows 10 | 3.1.9 | [#1212](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/1212) |

## 尚未驗證 {#not-verified-yet}

- **實際耳機上的編解碼器**：Opus、Opus 05、FastStream
- **ARM64 版 Windows**

另請參閱 [BlueCaster 的測試方式](advanced#test-equipment)。
