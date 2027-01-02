---
title: Verified Hardware
layout: default
nav_order: 3.5
---

# Verified Hardware
{: .no_toc }

Adapters and headphones used with KikuLink, from the maintainer's tests and user reports.

✅ Works · ⚠️ Works with limitations, or partly · ❌ Does not work · ❓ Not confirmed

{: .note }
Tried other hardware? Please send a [device report](https://github.com/ThemeHackers/kiku-link/issues/new?template=device_report.yml). For the chip, driver and firmware details, paste the text from **Diagnostics > Copy Diagnostics** into the notes.

## Table of contents
{: .no_toc .text-delta }

1. TOC
{:toc}

## Bluetooth adapters {#bluetooth-adapters}

| Adapter | Chip | USB ID | Kind | Result | Notes | Source |
|:--|:--|:--|:--|:--|:--|:--|
| TP-Link UB500 | Realtek RTL8761BU | 2357:0604 | USB dongle | ✅ Best tested | Firmware `rtl8761bu`. No LE Audio | Maintainer; [#84](https://github.com/ThemeHackers/kiku-link/issues/84), [#87](https://github.com/ThemeHackers/kiku-link/issues/87) |
| Generic RTL8761B dongle | Realtek RTL8761BU | 0BDA:A729 | USB dongle | ✅ | Firmware `rtl8761bu`. No LE Audio | [#66](https://github.com/ThemeHackers/kiku-link/issues/66), [#86](https://github.com/ThemeHackers/kiku-link/issues/86) |
| Realtek RTL8852BE (laptop) | Realtek RTL8852BU | 0BDA:4853 | Built in | ✅ | Firmware `rtl8852bu` | [#81](https://github.com/ThemeHackers/kiku-link/issues/81) |
| Realtek RTL8922A (laptop) | Realtek RTL8922A | 0BDA:D922 | Built in | ✅ | LE Audio, including the microphone | [#662](https://github.com/ThemeHackers/kiku-link/issues/662), [#686](https://github.com/ThemeHackers/kiku-link/issues/686) |
| ASUS BT400 | Broadcom BCM20702 | 0B05:17CB | USB dongle | ✅ | No firmware files needed | [#18](https://github.com/ThemeHackers/kiku-link/issues/18), [#27](https://github.com/ThemeHackers/kiku-link/issues/27), [#30](https://github.com/ThemeHackers/kiku-link/issues/30) |
| ASUS USB-BT600 | Realtek RTL8761C | 0B05:1D70 | USB dongle | ✅ | LE Audio and Auracast (up to two broadcasts at once) | [#498](https://github.com/ThemeHackers/kiku-link/issues/498), [#1212](https://github.com/ThemeHackers/kiku-link/issues/1212) |
| ASUS USB-BT540 | Realtek RTL8761C | 0B05:1BEF | USB dongle | ✅ | LE Audio, including the microphone | [#498](https://github.com/ThemeHackers/kiku-link/issues/498) |
| "Realtek Bluetooth 6.0" dongle | Realtek RTL8761B | 0BDA:A760 | USB dongle | ✅ | No LE Audio | [#208](https://github.com/ThemeHackers/kiku-link/issues/208) |
| Edimax Bluetooth 5.4 Nano USB Adapter | Realtek RTL8761C | 7392:F611 | USB dongle | ✅ | No firmware files needed. LE Audio and Auracast (only public broadcasts tested) | [#936](https://github.com/ThemeHackers/kiku-link/issues/936) |
| CSR8510 A10 dongle | CSR8510 | 0A12:0001 | USB dongle | ✅ | No firmware files needed | [#32](https://github.com/ThemeHackers/kiku-link/issues/32) |
| Intel AX211 | Intel AX211 | 8087:0033 | Built in | ✅ | AAC and LDAC. Firmware `ibt-0180-0041` or `ibt-1040-0041` from linux-firmware `intel/` (the log names it) | [#261](https://github.com/ThemeHackers/kiku-link/pull/261), [#237](https://github.com/ThemeHackers/kiku-link/issues/237) |
| Intel AX200 | Intel AX200 | 8087:0029 | Built in | ✅ | LHDC V5 1000 kbps / 192 kHz | [#237](https://github.com/ThemeHackers/kiku-link/issues/237) |
| Intel Wireless-AC 9560 (9560NGW R) | Intel 9560 | 8087:0AAA | Built in | ✅ | – | [#602](https://github.com/ThemeHackers/kiku-link/issues/602) |
| MediaTek MT7925 | MediaTek MT7925 | 0E8D:7925 | Built in | ✅ | Firmware from MediaTek's Windows driver. LE Audio not reliable yet | [#86](https://github.com/ThemeHackers/kiku-link/issues/86) |
| MediaTek MT7922 (AMD RZ616) | MediaTek MT7922 | 0489:E0D8, 0E8D:0616 | Built in | ✅ | LDAC 990 kbps. LE Audio, including the microphone | [#674](https://github.com/ThemeHackers/kiku-link/issues/674), [#983](https://github.com/ThemeHackers/kiku-link/issues/983) |
| MediaTek MT7921 | MediaTek MT7921 | 13D3:3606 | Built in | ✅ | – | [#432](https://github.com/ThemeHackers/kiku-link/pull/432) |
| Qualcomm FastConnect 7800 | Qualcomm WCN785x | 0489:E10D | Built in | ✅ | LDAC. The microphone needs 3.2.0-beta.1.alpha.1 or later | [#979](https://github.com/ThemeHackers/kiku-link/issues/979) |
| "MA530" adapter | Not given | – | USB dongle | ✅ | – | [#3](https://github.com/ThemeHackers/kiku-link/issues/3), [#9](https://github.com/ThemeHackers/kiku-link/issues/9) |
| UGREEN Bluetooth 5.4 and 6.0 dongles | Not given | – | USB dongle | ✅ | – | [#11](https://github.com/ThemeHackers/kiku-link/issues/11#issuecomment-6563908711) |

See also [Recommended Adapters](setup#adapters).

## Headphones {#headphones}

| Headphones | Adapter | Codecs | Notes | Version | Source |
|:--|:--|:--|:--|:--|:--|
| Sony WH-1000XM4 | TP-Link UB500 | ✅ LDAC 990 kbps (up to 96 kHz) · ✅ AAC · ✅ SBC · ✅ SBC XQ 552 kbps | No aptX on this model. No LDAC while multipoint is on | 1.0 – 2.0 | Maintainer |
| Sony WH-1000XM4 | ASUS BT400 | ✅ LDAC 990 kbps, 48 kHz / 24 bit | Windows 10 22H2 | 1.0.12, 1.0.15 | [#18](https://github.com/ThemeHackers/kiku-link/issues/18), [#27](https://github.com/ThemeHackers/kiku-link/issues/27) |
| Sony WH-1000XM6 | Built-in RTL8852BU | ✅ LDAC 990 kbps, 48 kHz / 24 bit (no packet loss in 5 minutes) | Turn LE Audio off on the headphones. Use pairing mode for the first connection | 2.0.1, 2.0.2-beta.1 | [#81](https://github.com/ThemeHackers/kiku-link/issues/81) |
| Sony ULT WEAR (WH-ULT900N) | Built-in Intel 9560 | ✅ LDAC 990 kbps, 48 kHz / 24 bit | ABR off | 3.0.5-beta.10 | [#602](https://github.com/ThemeHackers/kiku-link/issues/602) |
| Samsung Galaxy Buds 2 | Built-in Intel AX211 | ✅ SSC 192 kbps, 48 kHz / 24 bit · ✅ AAC · ✅ SBC | The earbuds list no 96 kHz mode | 3.0.5-beta.11 | [#700](https://github.com/ThemeHackers/kiku-link/issues/700) |
| EarFun Air Pro 4+ | RTL8761B (0BDA:A729) | ✅ LDAC · ✅ AAC · ✅ SBC · ✅ SBC XQ · ✅ aptX · ✅ aptX Adaptive | | 2.0.2-beta.1, 2.0.2-beta.6 | [#86](https://github.com/ThemeHackers/kiku-link/issues/86) |
| EarFun Air Pro 4 | Built-in RTL8922A (0BDA:D922) | ✅ LC3 LL (192/248 kbps @ 48 kHz stereo + LC3 16 kHz mic) · ✅ LC3 · ✅ LDAC · ✅ AAC · ✅ aptX · ✅ aptX Adaptive · ✅ aptX Adaptive LL · ✅ SBC · ✅ SBC XQ | With the microphone on, LC3 LL plays at 48 kHz and records at 16 kHz | 3.0.5-beta.13 | [#686](https://github.com/ThemeHackers/kiku-link/issues/686), [#730](https://github.com/ThemeHackers/kiku-link/pull/730), [#731](https://github.com/ThemeHackers/kiku-link/pull/731) |
| Grado GW100x | "MA530" | ✅ aptX | aptX Adaptive not yet tested | 1.0.9 | [#9](https://github.com/ThemeHackers/kiku-link/issues/9) |
| LHDC V5 headphones (model not given) | RTL8761B | ✅ LHDC V5 1000 kbps / 192 kHz | Set the headphones' app to 192 kHz mode. The 96 kHz mode allows only 400 kbps | 1.1.1-beta.1 | [#50](https://github.com/ThemeHackers/kiku-link/issues/50) |
| OPPO Enco Free4 | Intel AX200 | ✅ LHDC V5 1000 kbps / 192 kHz (no packet loss in 10 minutes) | KikuLink turns on Hi-Res and reconnects. Without Hi-Res, the earbuds allow only 48 kHz and 400 kbps | 2.0.2-beta.17 | [#237](https://github.com/ThemeHackers/kiku-link/issues/237) |
| OPPO Enco X4 | Intel AX211 | ⚠️ LHDC V5 1000 kbps | Turn on Hi-Res in the earbuds' app. Packets dropped at 1000 kbps, likely due to nearby Wi-Fi | 2.0.2-beta.18 | [#237](https://github.com/ThemeHackers/kiku-link/issues/237) |
| JBL Tune 510BT | TP-Link UB500 | ✅ SBC · ⚠️ AAC (silent) | The AAC fix ([#89](https://github.com/ThemeHackers/kiku-link/pull/89)) is not confirmed on this model yet | 2.0.1 | [#43](https://github.com/ThemeHackers/kiku-link/issues/43), [#84](https://github.com/ThemeHackers/kiku-link/issues/84), [#87](https://github.com/ThemeHackers/kiku-link/issues/87) |
| Huawei FreeBuds Pro 4 | ASUS BT400 | ✅ AAC 256 kbps · ❓ LDAC | Choose LDAC in the profile (Auto-select off): KikuLink then switches the earbuds to "sound quality first". Not confirmed yet. No L2HC (proprietary) | 1.0.16 | [#30](https://github.com/ThemeHackers/kiku-link/issues/30) |
| Huawei FreeBuds 5i | RTL8761B (0BDA:A760) | ✅ LDAC 990 / 660 kbps · ✅ AAC 256 kbps · ✅ SBC | LDAC on some connections only. No Huawei codec (0x027D/0x4C36) | 2.0.1 | [#208](https://github.com/ThemeHackers/kiku-link/issues/208) |
| Huawei FreeBuds Neo | RTL8761B (0BDA:A760) | ✅ LDAC 990 kbps · ✅ AAC 256 kbps · ✅ SBC | Choose LDAC in the profile (Auto-select off). On busy 2.4 GHz Wi-Fi, set AFH to Manual on the router's channel | 2.0.2-beta.13 | [#208](https://github.com/ThemeHackers/kiku-link/issues/208), [#30](https://github.com/ThemeHackers/kiku-link/issues/30) |
| iSUPER SOUND PRO Ultra (QCY MeloBuds N70 platform) | Actions 10D7:B012 | ✅ LDAC 990 kbps, 48 kHz / 24 bit · ✅ status read over BLE (battery, firmware, noise control, Game Mode, LDAC, Sleep Mode, Multipoint) | Read-only, developer mode. The case lid must be open for the BLE link (see [iSUPER earbuds](advanced#isuper)) | 0.4.0-beta.2 | Maintainer |
| EDIFIER W820NB (dual gold label) | CSR8510 A10 | ✅ SBC · ❓ LDAC | LDAC fix not confirmed yet | 1.0.16 | [#32](https://github.com/ThemeHackers/kiku-link/issues/32) |
| ROSESELSA Ceramics Ultra | UGREEN Bluetooth 5.4 / 6.0 | ✅ LDAC · ⚠️ LHDC V5 · ✅ AAC · ✅ SBC | LDAC was the most stable. LHDC V5 can drop out at random | 2.0.1 | [#11](https://github.com/ThemeHackers/kiku-link/issues/11#issuecomment-6563908711) |
| FiiO LC-BT2 | Not given | ✅ aptX HD · ✅ aptX Low Latency | | 3.1.6 | [#867](https://github.com/ThemeHackers/kiku-link/issues/867#issuecomment-7674402713) |
| beyerdynamic Free BYRD | Not given | ✅ Plays (codec not given) | No noise control in KikuLink | – | [#931](https://github.com/ThemeHackers/kiku-link/issues/931) |
| FiiO FW5 | Not given | ✅ LDAC · ❌ LHDC V3 | All other codecs work too. LDAC needs FiiO's beta firmware. No LHDC V3, as no open-source encoder exists | – | [#931](https://github.com/ThemeHackers/kiku-link/issues/931) |
| Moondrop Pudding | Edimax Bluetooth 5.4 Nano | ✅ LHDC | | 3.1.7-beta.2 | [#936](https://github.com/ThemeHackers/kiku-link/issues/936#issuecomment-7739332558) |
| Creative Aurvana Ace 2 | Edimax Bluetooth 5.4 Nano | ✅ aptX Adaptive · ✅ LE Audio · ✅ Game Mode (48 kHz, 6.25 ms, 138 kbps per channel) | Noise control works. Tested only briefly | 3.1.7-beta.2 | [#936](https://github.com/ThemeHackers/kiku-link/issues/936) |
| Creative Aurvana Ace Mimi | Edimax Bluetooth 5.4 Nano | ✅ LE Audio · ❌ Game Mode | With Game Mode chosen, the earbuds connect with normal 10 ms frames. Tested only briefly | 3.1.7-beta.2 | [#936](https://github.com/ThemeHackers/kiku-link/issues/936) |
| Moondrop Pills (ZZZ edition) | Edimax Bluetooth 5.4 Nano | ⚠️ LE Audio | Turn on LE Audio on the earbuds. Brief stutters. LE Audio on these earbuds is buggy in general | 3.1.7-beta.2 | [#936](https://github.com/ThemeHackers/kiku-link/issues/936#issuecomment-7739332558) |

| Sony WH-1000XM4 | ASUS BT400 | ✅ LDAC 990 kbps, 48 kHz / 24 bit | Windows 10 22H2 | 1.0.12, 1.0.15 | [#18](https://github.com/ThemeHackers/kiku-link/issues/18), [#27](https://github.com/ThemeHackers/kiku-link/issues/27) |
| Sony WH-1000XM6 | Built-in RTL8852BU | ✅ LDAC 990 kbps, 48 kHz / 24 bit (no packet loss in 5 minutes) | Turn LE Audio off on the headphones. Use pairing mode for the first connection | 2.0.1, 2.0.2-beta.1 | [#81](https://github.com/ThemeHackers/kiku-link/issues/81) |
| Sony WH-1000XM6 | Built-in MediaTek MT7922 | ✅ LC3 248 kbps, 48 kHz | The microphone works too. In one test with 3.1.4, sound started only after reconnecting | 3.1.4, 3.1.6 | [#674](https://github.com/ThemeHackers/kiku-link/issues/674) |
| Sony WF-1000XM5 | Built-in MediaTek MT7922 | ✅ LC3 248 kbps, 48 kHz | Both earbuds play | 3.0.5-beta.9 | [#674](https://github.com/ThemeHackers/kiku-link/issues/674) |
| Sony ULT WEAR (WH-ULT900N) | Built-in Intel 9560 | ✅ LDAC 990 kbps, 48 kHz / 24 bit | ABR off | 3.0.5-beta.10 | [#602](https://github.com/ThemeHackers/kiku-link/issues/602) |
| Samsung Galaxy Buds 2 | Built-in Intel AX211 | ✅ SSC 192 kbps, 48 kHz / 24 bit · ✅ AAC · ✅ SBC | The earbuds list no 96 kHz mode | 3.0.5-beta.11 | [#700](https://github.com/ThemeHackers/kiku-link/issues/700) |
| EarFun Air Pro 4+ | RTL8761B (0BDA:A729) | ✅ LDAC · ✅ AAC · ✅ SBC · ✅ SBC XQ · ✅ aptX · ✅ aptX Adaptive | | 2.0.2-beta.1, 2.0.2-beta.6 | [#86](https://github.com/ThemeHackers/kiku-link/issues/86) |
| EarFun Air Pro 4 | Built-in RTL8922A (0BDA:D922) | ✅ LC3 LL (192/248 kbps @ 48 kHz stereo + LC3 16 kHz mic) · ✅ LC3 · ✅ LDAC · ✅ AAC · ✅ aptX · ✅ aptX Adaptive · ✅ aptX Adaptive LL · ✅ SBC · ✅ SBC XQ | With the microphone on, LC3 LL plays at 48 kHz and records at 16 kHz | 3.0.5-beta.13 | [#686](https://github.com/ThemeHackers/kiku-link/issues/686), [#730](https://github.com/ThemeHackers/kiku-link/pull/730), [#731](https://github.com/ThemeHackers/kiku-link/pull/731) |
| Grado GW100x | "MA530" | ✅ aptX | aptX Adaptive not yet tested | 1.0.9 | [#9](https://github.com/ThemeHackers/kiku-link/issues/9) |
| LHDC V5 headphones (model not given) | RTL8761B | ✅ LHDC V5 1000 kbps / 192 kHz | Set the headphones' app to 192 kHz mode. The 96 kHz mode allows only 400 kbps | 1.1.1-beta.1 | [#50](https://github.com/ThemeHackers/kiku-link/issues/50) |
| OPPO Enco Free4 | Intel AX200 | ✅ LHDC V5 1000 kbps / 192 kHz (no packet loss in 10 minutes) | KikuLink turns on Hi-Res and reconnects. Without Hi-Res, the earbuds allow only 48 kHz and 400 kbps | 2.0.2-beta.17 | [#237](https://github.com/ThemeHackers/kiku-link/issues/237) |
| OPPO Enco X4 | Intel AX211 | ⚠️ LHDC V5 1000 kbps | Turn on Hi-Res in the earbuds' app. Packets dropped at 1000 kbps, likely due to nearby Wi-Fi | 2.0.2-beta.18 | [#237](https://github.com/ThemeHackers/kiku-link/issues/237) |
| JBL Tune 510BT | TP-Link UB500 | ✅ SBC · ⚠️ AAC (silent) | The AAC fix ([#89](https://github.com/ThemeHackers/kiku-link/pull/89)) is not confirmed on this model yet | 2.0.1 | [#43](https://github.com/ThemeHackers/kiku-link/issues/43), [#84](https://github.com/ThemeHackers/kiku-link/issues/84), [#87](https://github.com/ThemeHackers/kiku-link/issues/87) |
| Huawei FreeBuds Pro 4 | ASUS BT400 | ✅ AAC 256 kbps · ❓ LDAC | Choose LDAC in the profile (Auto-select off): KikuLink then switches the earbuds to "sound quality first". Not confirmed yet. No L2HC (proprietary) | 1.0.16 | [#30](https://github.com/ThemeHackers/kiku-link/issues/30) |
| Huawei FreeBuds 5i | RTL8761B (0BDA:A760) | ✅ LDAC 990 / 660 kbps · ✅ AAC 256 kbps · ✅ SBC | LDAC on some connections only. No Huawei codec (0x027D/0x4C36) | 2.0.1 | [#208](https://github.com/ThemeHackers/kiku-link/issues/208) |
| Huawei FreeBuds Neo | RTL8761B (0BDA:A760) | ✅ LDAC 990 kbps · ✅ AAC 256 kbps · ✅ SBC | Choose LDAC in the profile (Auto-select off). On busy 2.4 GHz Wi-Fi, set AFH to Manual on the router's channel | 2.0.2-beta.13 | [#208](https://github.com/ThemeHackers/kiku-link/issues/208), [#30](https://github.com/ThemeHackers/kiku-link/issues/30) |
| EDIFIER W820NB (dual gold label) | CSR8510 A10 | ✅ SBC · ❓ LDAC | LDAC fix not confirmed yet | 1.0.16 | [#32](https://github.com/ThemeHackers/kiku-link/issues/32) |
| EDIFIER WH950NB | Built-in Qualcomm WCN785x | ✅ LDAC, 48 kHz / 24 bit | The microphone needs 3.2.0-beta.1.alpha.1 or later | 3.1.9, 3.2.0-beta.1.alpha.1 | [#979](https://github.com/ThemeHackers/kiku-link/issues/979) |
| ROSESELSA Ceramics Ultra | UGREEN Bluetooth 5.4 / 6.0 | ✅ LDAC · ⚠️ LHDC V5 · ✅ AAC · ✅ SBC | LDAC was the most stable. LHDC V5 can drop out at random | 2.0.1 | [#11](https://github.com/ThemeHackers/kiku-link/issues/11#issuecomment-6563908711) |
| FiiO LC-BT2 | Not given | ✅ aptX HD · ✅ aptX Low Latency | | 3.1.6 | [#867](https://github.com/ThemeHackers/kiku-link/issues/867#issuecomment-7674402713) |
| beyerdynamic Free BYRD | Not given | ✅ Plays (codec not given) | No noise control in KikuLink | – | [#931](https://github.com/ThemeHackers/kiku-link/issues/931) |
| FiiO FW5 | Not given | ✅ LDAC · ❌ LHDC V3 | All other codecs work too. LDAC needs FiiO's beta firmware. No LHDC V3, as no open-source encoder exists | – | [#931](https://github.com/ThemeHackers/kiku-link/issues/931) |
| Moondrop Pudding | Edimax Bluetooth 5.4 Nano | ✅ LHDC | | 3.1.7-beta.2 | [#936](https://github.com/ThemeHackers/kiku-link/issues/936#issuecomment-7739332558) |
| Creative Aurvana Ace 2 | Edimax Bluetooth 5.4 Nano | ✅ aptX Adaptive · ✅ LE Audio · ✅ Game Mode (48 kHz, 6.25 ms, 138 kbps per channel) | Noise control works. Tested only briefly | 3.1.7-beta.2 | [#936](https://github.com/ThemeHackers/kiku-link/issues/936) |
| Creative Aurvana Ace Mimi | Edimax Bluetooth 5.4 Nano | ✅ LE Audio · ❌ Game Mode | With Game Mode chosen, the earbuds connect with normal 10 ms frames. Tested only briefly | 3.1.7-beta.2 | [#936](https://github.com/ThemeHackers/kiku-link/issues/936) |
| Moondrop Pills (ZZZ edition) | Edimax Bluetooth 5.4 Nano | ⚠️ LE Audio | Turn on LE Audio on the earbuds. Brief stutters. LE Audio on these earbuds is buggy in general | 3.1.7-beta.2 | [#936](https://github.com/ThemeHackers/kiku-link/issues/936#issuecomment-7739332558) |
| OnePlus Bullets Wireless Z3 | ASUS USB-BT600 | ✅ AAC 250 kbps | The microphone works in Auto mode (used 291 times over six days). Windows 10 | 3.1.9 | [#1212](https://github.com/ThemeHackers/kiku-link/issues/1212) |

## Not verified yet {#not-verified-yet}

- **Codecs on real headphones**: Opus, Opus 05, FastStream
- **Windows on ARM64**

See also [How KikuLink is tested](advanced#test-equipment).
