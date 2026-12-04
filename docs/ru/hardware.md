---
title: Проверенное оборудование
layout: default
parent: Главная
nav_order: 2.5
---

# Проверенное оборудование
{: .no_toc }

Адаптеры и наушники, с которыми работал KikuLink, по тестам сопровождающего и сообщениям пользователей.

| Значок | Значение |
|:--|:--|
| ✅ | Работает |
| ⚠️ | Работает с ограничениями или частично |
| ❌ | Не работает |
| ❓ | Не подтверждено |

{: .note }
Пробовали другое оборудование? Расскажите об этом в [issue](https://github.com/ThemeHackers/kiku-link/issues) (или в upstream #11, если речь о кодеках) и приложите текст из **Диагностика > Копировать диагностику**.

## Содержание
{: .no_toc .text-delta }

1. TOC
{:toc}

## Адаптеры Bluetooth

| Адаптер | Чип | USB ID | Тип | Результат | Примечания | Источник |
|:--|:--|:--|:--|:--|:--|:--|
| TP-Link UB500 | Realtek RTL8761BU | 2357:0604 | USB-адаптер | ✅ Проверен лучше всего | Прошивка `rtl8761bu`. Нет LE Audio | Сопровождающий; upstream #84, upstream #87 |
| Безымянный адаптер на RTL8761B | Realtek RTL8761BU | 0BDA:A729 | USB-адаптер | ✅ | Прошивка `rtl8761bu`. Нет LE Audio | upstream #66, upstream #86 |
| Realtek RTL8852BE (ноутбук) | Realtek RTL8852BU | 0BDA:4853 | Встроенный | ✅ | Прошивка `rtl8852bu` | upstream #81 |
| ASUS BT400 | Broadcom BCM20702 | 0B05:17CB | USB-адаптер | ✅ | Файлы прошивки не нужны | upstream #18, upstream #27, upstream #30 |
| ASUS USB-BT600 | Realtek | 0B05:1D70 | USB-адаптер | ✅ | LE Audio и Auracast (до двух трансляций одновременно) | upstream #498 |
| ASUS USB-BT540 | Realtek | 0B05:1BEF | USB-адаптер | ✅ | LE Audio, включая микрофон | upstream #498 |
| Адаптер «Realtek Bluetooth 6.0» | Realtek RTL8761B | 0BDA:A760 | USB-адаптер | ✅ | Пока не определяется автоматически. Нет LE Audio | upstream #208 |
| Адаптер CSR8510 A10 | CSR8510 | 0A12:0001 | USB-адаптер | ✅ | Файлы прошивки не нужны | upstream #32 |
| Intel AX211 | Intel AX211 | 8087:0033 | Встроенный | ✅ | AAC и LDAC. Прошивка `ibt-0180-0041` или `ibt-1040-0041` из папки `intel/` пакета linux-firmware (нужный файл указан в журнале) | upstream PR #261, upstream #237 |
| Intel AX200 | Intel AX200 | 8087:0029 | Встроенный | ✅ | LHDC V5 1000 kbps / 192 kHz | upstream #237 |
| Intel Wireless-AC 9560 (9560NGW R) | Intel 9560 | 8087:0AAA | Встроенный | ✅ | – | upstream #602 |
| MediaTek MT7925 | MediaTek MT7925 | 0E8D:7925 | Встроенный | ✅ | Прошивка из драйвера MediaTek для Windows. LE Audio пока работает ненадёжно | upstream #86 |
| MediaTek MT7921 | MediaTek MT7921 | 13D3:3606 | Встроенный | ✅ | – | upstream PR #432 |
| Адаптер «MA530» | Не указан | – | USB-адаптер | ✅ | – | upstream #3, upstream #9 |
| Адаптеры UGREEN Bluetooth 5.4 и 6.0 | Не указан | – | USB-адаптер | ✅ | – | upstream #11 |

Пока KikuLink использует встроенный адаптер, Bluetooth в Windows недоступен. Об адаптерах Qualcomm сообщений пока нет. См. [Рекомендуемые адаптеры](setup#adapters).

## Наушники

| Наушники | Адаптер | Кодеки | Примечания | Версия | Источник |
|:--|:--|:--|:--|:--|:--|
| Sony WH-1000XM4 | TP-Link UB500 | ✅ LDAC 990 kbps (до 96 kHz) · ✅ AAC · ✅ SBC · ✅ SBC XQ 552 kbps | У этой модели нет aptX. Пока включён multipoint, LDAC недоступен | 1.0 – 2.0 | Сопровождающий |
| Sony WH-1000XM4 | ASUS BT400 | ✅ LDAC 990 kbps, 48 kHz / 24 бит | Windows 10 22H2 | 1.0.12, 1.0.15 | upstream #18, upstream #27 |
| Sony WH-1000XM6 | Встроенный RTL8852BU | ✅ LDAC 990 kbps, 48 kHz / 24 бит (5 минут без потерянных пакетов) | Выключите LE Audio на наушниках. Для первого подключения нужен режим сопряжения | 2.0.1, 2.0.2-beta.1 | upstream #81 |
| Sony ULT WEAR (WH-ULT900N) | Встроенный Intel 9560 | ✅ LDAC 990 kbps, 48 kHz / 24 бит | ABR выключен | 3.0.5-beta.10 | upstream #602 |
| EarFun Air Pro 4+ | RTL8761B (0BDA:A729) | ✅ LDAC · ✅ AAC · ✅ SBC · ✅ SBC XQ · ✅ aptX · ✅ aptX Adaptive | | 2.0.2-beta.1, 2.0.2-beta.6 | upstream #86 |
| Grado GW100x | «MA530» | ✅ aptX | aptX Adaptive пока не проверен | 1.0.9 | upstream #9 |
| Наушники с LHDC V5 (модель не указана) | RTL8761B | ✅ LHDC V5 1000 kbps / 192 kHz | Переключите приложение наушников в режим 192 kHz. В режиме 96 kHz доступно только 400 kbps | 1.1.1-beta.1 | upstream #50 |
| OPPO Enco Free4 | Intel AX200 | ✅ LHDC V5 1000 kbps / 192 kHz (10 минут без потерянных пакетов) | KikuLink включает Hi-Res и подключается заново. Без Hi-Res наушники допускают только 48 kHz и 400 kbps | 2.0.2-beta.17 | upstream #237 |
| OPPO Enco X4 | Intel AX211 | ⚠️ LHDC V5 1000 kbps | Включите Hi-Res в приложении наушников. На 1000 kbps терялись пакеты, вероятно, из-за Wi-Fi поблизости | 2.0.2-beta.18 | upstream #237 |
| JBL Tune 510BT | TP-Link UB500 | ✅ SBC · ⚠️ AAC (тишина) | Исправление AAC (upstream PR #89) на этой модели пока не подтверждено | 2.0.1 | upstream #43, upstream #84, upstream #87 |
| Huawei FreeBuds Pro 4 | ASUS BT400 | ✅ AAC 256 kbps · ❓ LDAC | Выберите LDAC в профиле (автовыбор выключен): тогда KikuLink включает на наушниках режим «приоритет качества звука». Пока не подтверждено. L2HC (закрытый кодек) не поддерживается | 1.0.16 | upstream #30 |
| Huawei FreeBuds 5i | RTL8761B (0BDA:A760) | ✅ LDAC 990 / 660 kbps · ✅ AAC 256 kbps · ✅ SBC | LDAC только при некоторых подключениях. Кодек Huawei (0x027D/0x4C36) не поддерживается | 2.0.1 | upstream #208 |
| Huawei FreeBuds Neo | RTL8761B (0BDA:A760) | ✅ LDAC 990 kbps · ✅ AAC 256 kbps · ✅ SBC | Выберите LDAC в профиле (автовыбор выключен). При загруженном Wi-Fi 2,4 GHz выберите для AFH «Вручную» с каналом роутера | 2.0.2-beta.13 | upstream #208, upstream #30 |
| EDIFIER W820NB (с двумя золотыми знаками) | CSR8510 A10 | ✅ SBC · ❓ LDAC | Исправление LDAC пока не подтверждено | 1.0.16 | upstream #32 |
| ROSESELSA Ceramics Ultra | UGREEN Bluetooth 5.4 / 6.0 | ✅ LDAC · ⚠️ LHDC V5 · ✅ AAC · ✅ SBC | LDAC работал стабильнее всего. LHDC V5 иногда прерывается без видимой причины | 2.0.1 | upstream #11 |

## Ещё не проверено

- **Кодеки на реальных наушниках**: aptX HD, aptX Low Latency, Opus, Opus 05, SSC, FastStream
- **LE Audio** (экспериментально, режим разработчика): на реальных адаптерах пока работает ненадёжно
- **Windows на ARM64** и **Windows 10 с v2 и новее**

См. также [Как тестируется KikuLink](advanced#test-equipment).
