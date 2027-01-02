---
title: Інтеграція (IPC)
layout: default
parent: Головна
nav_order: 2.7
---

# Інтеграція (IPC)
{: .no_toc }

Сторонній інструмент може обмінюватися даними з ядром BlueCaster, щоб:

- показувати стан потоку
- запускати й зупиняти профілі
- задавати гучність
- звертатися до власних служб навушників через Bluetooth-з'єднання BlueCaster

Інструменти, які це вміють, перелічено на сторінці [Сумісні програми](works-with).

{: .warning }
> Протокол ще може змінюватися між версіями. Джерелом істини є [`crates/platform/ipc/src/protocol.rs`](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/crates/platform/ipc/src/protocol.rs) і згенеровані з нього типи TypeScript у [`crates/platform/ipc/bindings`](https://github.com/SeiyaFunaokaJP/BlueCaster/tree/main/crates/platform/ipc/bindings).

## Зміст
{: .no_toc .text-delta }

1. TOC
{:toc}

## Підключення {#connecting}

Ядро (`bluecaster-core.exe`) працює щоразу, коли працює BlueCaster, з вікном або без нього. У Windows ядро очікує підключень на іменованому каналі того користувача, від імені якого запущене. У Linux і macOS ядро натомість очікує підключень на [доменному сокеті Unix](#socket).

Назва каналу:

```
\\.\pipe\bluecaster-<user SID>
```

- `<user SID>` — рядок SID користувача, що ввійшов у систему (`S-1-5-21-...`), наприклад із виводу `whoami /user`.
- Кожен користувач має власне ядро й канал. DACL каналу пускає лише цього користувача, а віддаленим клієнтам відмовлено.
- Канал працює в байтовому режимі.
- Одночасно можуть бути підключені кілька клієнтів (вікно BlueCaster — один із них).
- Щоб перевірити, чи працює ядро, шукайте канал, а не м'ютекс ядра. Якщо каналу немає, ядро не запущене.
- Збірки для розробки, запущені з `BLUECASTER_INSTANCE=<name>`, натомість очікують підключень на `\\.\pipe\bluecaster-<SID>-<name>`, щоб працювати поруч зі встановленою версією.

{: .note }
До 2.0.x включно канал називався `\\.\pipe\a2dpwb-<user SID>`. BlueCaster 3.0.0 обслуговує **обидві** назви і обслуговуватиме стару щонайменше 6 місяців після виходу 3.0.0. Клієнт має спершу пробувати `bluecaster-<user SID>`, а в разі невдачі — стару назву. Версія протоколу лишається 1.

### Сокет у Linux і macOS {#socket}

Підтримка Linux і macOS експериментальна. Запускайте ядро командою `bluecaster-core`, а зупиняйте командою `bluecaster-core --quit`. Ядро очікує підключень на потоковому доменному сокеті Unix:

| Система | Шлях |
|:--------|:-----|
| Linux | `$XDG_RUNTIME_DIR/bluecaster/core.sock` |
| Linux без `XDG_RUNTIME_DIR` | `<settings folder>/run/core.sock` |
| macOS | `<settings folder>/run/core.sock` |

- Папка параметрів (`<settings folder>`) у Linux — `~/.config/bluecaster` (або `$XDG_CONFIG_HOME/bluecaster`), а в macOS — `~/Library/Application Support/BlueCaster`. `BLUECASTER_CONFIG_DIR` має перевагу над обома.
- Кадри, рукостискання й запити такі самі, як у Windows. Запити до функцій, які є лише у Windows, повертають помилку.
- Підключитися можуть лише програми, запущені від імені того самого користувача. Папка має права доступу `0700`, а сокет — `0600`. Ядро також перевіряє ідентифікатор користувача кожного клієнта.
- Щоб перевірити, чи працює ядро, підключіться до сокета. Після аварійного завершення ядра файл сокета може залишитися, тому сама наявність файлу ще не означає, що ядро працює.
- Ядро, запущене з `BLUECASTER_INSTANCE=<name>`, очікує підключень на `core-<name>.sock` у тій самій папці.

### Канал служби {#the-service-pipe}

Служба BlueCaster — це прототип у режимі розробника. Вона дає змогу користуватися Bluetooth-клавіатурами й мишами на екрані входу. На ПК зі встановленою службою ядро працює як служба Windows. Тоді окремих каналів для кожного користувача немає. Натомість ядро обслуговує один спільний канал для всіх користувачів:

```
\\.\pipe\bluecaster-service
```

#### Пошук і відкриття каналу {#finding-and-opening-the-pipe}

- Спершу пробуйте `bluecaster-<user SID>`, потім `bluecaster-service`.
- Служба не обслуговує канал зі старою назвою.
- Кадри, рукостискання й запити на обох каналах однакові.
- Відкривайте канал лише з `GENERIC_READ | FILE_WRITE_DATA`. Щоб змінити режим каналу, додайте `FILE_WRITE_ATTRIBUTES`.

{: .warning }
Канал служби відхиляє клієнтів, які запитують `GENERIC_WRITE`, бо це право включає створення ще одного екземпляра каналу (`FILE_CREATE_PIPE_INSTANCE`). У Python `open(..., "r+b")` запитує `GENERIC_WRITE`, тому використовуйте `CreateFileW` (наприклад, через `ctypes`).

#### Перевірка сервера {#checking-the-server}

Щоб перевірити, що сервер справді BlueCaster, порівняйте ідентифікатор процесу сервера каналу (`GetNamedPipeServerProcessId`) з ідентифікатором процесу служби `BlueCaster` (`QueryServiceStatusEx`). Поки служба зупинена, інша програма може створити канал із такою назвою.

#### Запити, що поводяться інакше {#requests-that-behave-differently}

| Помилка | Коли | Що робити |
|:--|:--|:--|
| `ipc.needs_admin` | Запити, що змінюють увесь ПК: наприклад, режим розробника, драйвери адаптера або додавання клавіатур і мишей. Інструмент не може надати дозвіл адміністратора | Попросіть користувача внести зміну у вікні BlueCaster. Вікно саме запитає дозвіл у Windows |
| `ipc.not_in_service` | Деякі запити, коли ядро працює як служба. Один із них — `app.quit`, бо служба має працювати й далі для клавіатур і мишей | Натомість використовуйте `app.close`. Цей метод зупиняє трансляцію і закриває вікно BlueCaster та значок в області сповіщень |

### Кадри {#frames}

Кожне повідомлення в обох напрямках — це один кадр:

1. довжина JSON як **u32 little-endian**
2. сам JSON (UTF-8)

Кадри понад 4 MiB відхиляються.

### Рукостискання {#handshake}

1. Клієнт надсилає `hello` протягом 5 секунд після підключення:
   ```json
   {"type": "hello", "protocol": 1, "client": "mytool/1.2.0"}
   ```
   `client` — довільні назва й версія на ваш вибір. Назва з'являється в журналі ядра.
2. Ядро відповідає `welcome` або `reject`; у другому випадку воно закриває канал (неправильна версія протоколу або немає hello):
   ```json
   {"type": "welcome", "protocol": 1, "server": "bluecaster-core/3.1.9", "features": ["rfcomm", "media_button", "tool_controls", ...]}
   {"type": "reject", "reason": "protocol 2 not supported (core speaks 1)"}
   ```
3. Коли ядро готове, воно надсилає `snapshot` з усім своїм станом, а потім події `event`. Одразу після запуску ядра на це може знадобитися кілька секунд. Дочекайтеся `snapshot`, перш ніж надсилати запити.

Версія протоколу має збігатися точно. Зворотно сумісні доповнення натомість оголошуються в `features` (див. [Сумісність](#compatibility)).

```mermaid
sequenceDiagram
    participant C as Client
    participant B as bluecaster-core
    C->>B: hello (protocol 1)
    alt протокол збігається
        B-->>C: welcome (features)
        B-->>C: snapshot (увесь стан, rev)
        loop Поки є з'єднання, у довільному порядку
            B-->>C: event (rev + 1)
            C->>B: request (id)
            B-->>C: response (той самий id)
        end
        B-->>C: bye (ядро завершує роботу)
    else неправильний протокол<br>або немає hello протягом 5 s
        B-->>C: reject, канал закрито
    end
```

## Стан і події {#state-and-events}

```json
{"type": "snapshot", "rev": 41, "state": {"adapter": {...}, "devices": [...], "stream": {...}, "profiles": [...], "active_profile": "WH-1000XM5", "settings": {...}, ...}}
{"type": "event", "rev": 42, "event": {"kind": "stream", "value": {"state": "streaming", "profile": "WH-1000XM5", "info": {"codec": "ldac", "bitrate_kbps": 990, ...}, "volume": 80, ...}}}
```

Клієнтові не потрібен власний стан. Клієнт зберігає останній знімок і застосовує до нього кожну подію. Кожна подія стану **замінює одну частину знімка цілком**:

| Подія `kind` | Замінює |
|:--|:--|
| `adapter` | `adapter` |
| `devices` | `devices` |
| `scanning`, `le_scanning` | `scanning`, `le_scanning` |
| `stream` | `stream` (стан, повідомлення, профіль, відомості про кодек, гучність, заряд акумулятора) |
| `profiles` | `profiles` і `active_profile` |
| `settings` | `settings` |
| `update` | `update` |
| `capture` | `capture` |
| `hid_check` | `hid_checks` і `hid_rolled_back` |
| `v1_running`, `verbose`, `crashes`, `works_report`, `hotkeys_failed`, `tray`, `tray_menu`, `audio_endpoints`, `outputs`, `outputs_channel`, `sink`, `le_sink`, `pc_link`, `gaia`, `rate_test`, `hid_devices`, `hid_candidates`, `hid_passkey`, `hid_health` | поле з тією самою назвою |

- `stream.state` — одне зі значень `idle`, `connecting`, `streaming`, `reconnecting`, `error`.
- `stream.message` пояснює причину у вигляді [ключа повідомлення](#errors-and-messages).
- Кожен клієнт отримує події стану без підписки.
- Подія надходить, лише коли щось змінюється, тому з'єднання може довго мовчати.

### Активний адаптер {#the-active-adapter}

`adapter.active` — USB-адаптер, який зараз використовує BlueCaster. Поки жоден адаптер не відкрито (до першого пошуку чи підключення, а також під час перезапуску Bluetooth), значення дорівнює `null`.

```json
"active": {"display_name": "RTL8761BU (0x2357:0x0604)", "windows_name": "TP-Link UB500 Adapter", "vid": 9047, "pid": 1540, "vendor": "Realtek", "chip": "RTL8761BU", "bt_version": "5.1"}
```

- `vid` і `pid` — числа.
- `windows_name`, `chip` і `bt_version` можуть бути `null`.
- `chip` відомий лише для адаптерів Realtek.

### Каталог кодеків {#codec-catalogue}

`codec_catalogue` — список кодеків ядра: по одному запису на кожну картку кодека в BlueCaster. Поки ядро працює, список не змінюється, тому події для нього немає. Старіші версії ядра не надсилають це поле.

```json
{"id": "lhdcv5", "codec": "lhdcv5", "name": "LHDC V5", "built_in": true, "developer": false, "auto": true, "qualities": [{"id": "hq", "kbps": "1000", ...}, ...], "abr": true, "rates": [0, 44100, 48000, 96000, 192000], "depths": [0, 16, 24], "options": [{"key": "lhdcv5_low_latency", "kind": "bool"}], ...}
```

- `id` — ключ картки в полях `codec_settings` і `codec_order` профілю.
- `codec` — значення для поля `codec` профілю. Воно відрізняється від `id` лише для `aptxadll`, режиму низької затримки aptX Adaptive (`codec` — `aptxad`, а `quality` у профілі — `ll`).
- `built_in` має значення `false` для кодека, який ця збірка не може передавати. `developer` позначає кодеки, для яких потрібен режим розробника.
- У `rates` і `depths` значення `0` означає «Авто».
- `options` — список власних налаштувань кодека. Їхні ключі використовуються в профілі та в записах `codec_settings`.

### Ревізії {#revisions}

- Кожна подія стану несе наступну ревізію (`rev` + 1).
- Пропуск означає, що подію втрачено: надішліть `state.snapshot`, щоб отримати новий знімок.
- Якщо клієнт читає надто повільно, ядро саме надсилає клієнтові новий `snapshot`.
- Події, що не стосуються стану (`link`, `log`, `receiver`, `rfcomm_data`, `rfcomm_closed`, `gatt_notification`, `gatt_closed`, `media_button`, `notification`, `ui_close`), несуть поточну ревізію й не збільшують її.

Під час завершення роботи ядро надсилає подію `bye` і закриває канал.

Подія `ui_close` просить вікно BlueCaster закритися, тоді як ядро продовжує працювати як служба. Інструменти можуть ігнорувати цю подію.

Подія `notification` містить повідомлення, яке вікно BlueCaster показує як сповіщення macOS. Інструменти можуть ігнорувати цю подію.

## Запити {#requests}

```json
{"type": "request", "id": 7, "method": "stream.start", "params": {"profile": "WH-1000XM5"}}
{"type": "response", "id": 7, "result": null, "error": null}
```

- `id` — будь-яке число на вибір клієнта. Відповідь містить той самий `id`.
- Запити виконуються паралельно, тож відповіді можуть надходити в іншому порядку.
- Для методів без параметрів `params` не передається.
- На запит, який змінює стан, ядро відповідає, щойно зміну виконано. Ця зміна також надходить як подія.
- Клієнти мають показувати стан за подіями, а не за відповіддю.

### Помилки й повідомлення {#errors-and-messages}

```json
{"type": "response", "id": 8, "result": null, "error": {"code": "rfcomm.not_connected", "message": {"key": "ipc.error.rfcomm_not_connected", "args": []}}}
```

- `code` призначено для програм (`adapter.driver_missing`, `app.streaming`, ...).
- `message` — ключ перекладу з мовних файлів BlueCaster ([`app/lang`](https://github.com/SeiyaFunaokaJP/BlueCaster/tree/main/app/lang)) з аргументами у стилі printf, як і тексти стану.
- Інструмент може знайти там ключ або показати власний текст для коду.

### Методи {#methods}

Методи для інструментів:

| Метод | Параметри | Результат |
|:--|:--|:--|
| `state.snapshot` | -- | `Snapshot` |
| `stream.start` | `profile` | `null`; спершу зупиняє потік, якщо він уже передається |
| `stream.stop` | -- | `null` |
| `stream.set_volume` | `volume` (абсолютна гучність AVRCP 0-127) | `null` |
| `stream.volume_step` | `delta` (від -127 до 127) | нова гучність; див. [Швидке керування](#quick-controls) |
| `profile.set_active` | `name` | `null` |
| `profile.set_headset_mic` | `name` (необов'язково), `mode` (`off`, `auto`, `on`) | `null`; див. [Швидке керування](#quick-controls) |
| `profile.set_mic_muted` | `name` (необов'язково), `muted` (bool) | `null`; див. [Швидке керування](#quick-controls) |
| `profile.set_media_eq` | `name` (необов'язково), `enabled` (bool) | `null`; див. [Швидке керування](#quick-controls) |
| `device.scan` | `seconds` (3-600) | `Device[]`, а також подія `devices` |
| `device.scan_stop` | -- | `null`; після цього запущений `device.scan` повертає результат |
| `audio.devices` | -- | `AudioDevice[]` (джерела запису) |
| `diag.subscribe` | `logs` (рівень або `null`), `link` (bool), `receiver` (bool, необов'язковий) | `null`; вмикає або вимикає події `log` / `link` / `receiver` для цього підключення |
| `diag.info` | `{"mask": bool}` (необов'язковий) | `DiagInfo` (текст «Копіювати діагностику») |
| `rfcomm.open`, `rfcomm.send`, `rfcomm.close` | див. [Наскрізний канал RFCOMM](#rfcomm-passthrough) | |
| `gatt.devices`, `gatt.open`, `gatt.read`, `gatt.write`, `gatt.subscribe`, `gatt.close` | див. [Наскрізний доступ до GATT](#gatt-passthrough) | |

{: .note }
Передавайте і `logs`, і `link` під час кожного виклику `diag.subscribe`. Кожен виклик задає обидва значення, тому без `logs` події журналу вимикаються.

Щоб змінити одне налаштування, використовуйте [швидке керування](#quick-controls) замість `profile.save` або `settings.set`.

#### Обережно {#use-with-care}

Ці методи використовує вікно BlueCaster. Інструментам варто використовувати їх обережно:

- `profile.save` / `profile.delete`
- `settings.set`: замінює **всі** параметри. Надсилайте останні `settings` зі своєю зміною, ніколи не частковий об'єкт.
- `device.forget` / `device.rename`
- `adapter.*`:
  - `adapter.assign_winusb`, `adapter.assign`, `adapter.restore_driver` і `adapter.repair` показують запит UAC.
  - `adapter.probe` і `adapter.run_script`, інструменти для мікросхем у режимі розробника, зупиняють стек Bluetooth.
- `app.quit`

#### Методи лише для вікна {#window-only-methods}

Усі методи, не перелічені вище, обслуговують власні екрани вікна й можуть змінитися без попередження. Приклади:

- інші методи `stream.*` і `settings.*`
- інші методи `device.*` (`device.import_windows_pairings` показує запит UAC)
- інші методи `audio.*`, `diag.*` і `app.*`
- `auracast.*`, `outputs.*`, `measure.*`, `hid.*` і `receiver.*`

Повний список із параметрами й результатами див. у переліку `Method` у `protocol.rs`.

## Наскрізний канал RFCOMM {#rfcomm-passthrough}

Доступний, якщо `welcome.features` містить `"rfcomm"` (2.0.2-beta.10 і новіші). Наскрізний канал дає інструменту доступ до власних служб RFCOMM навушників (програми керування від виробників: заряд, шумоподавлення, еквалайзер) через уже наявне з'єднання BlueCaster. Сама Windows не бачить навушників, підключених через BlueCaster.

```mermaid
sequenceDiagram
    participant C as Клієнт
    participant B as bluecaster-core
    participant H as Навушники
    C->>B: rfcomm.open (address, uuid)
    B->>H: Відкрити канал RFCOMM
    B-->>C: channel_id, mtu
    loop Поки канал відкритий
        C->>B: rfcomm.send (channel_id, data)
        B->>H: Дані, щонайбільше mtu на кадр
        H-->>B: Дані
        B-->>C: rfcomm_data (channel_id, data)
    end
    C->>B: rfcomm.close (channel_id)
```

### Відкриття каналу {#opening-a-channel}

`rfcomm.open {address, uuid}` → `{channel_id, mtu}`

- `address` має бути пристроєм, на який зараз передається звук. Заради цього ядро ніколи не підключається й не виконує сполучення (`rfcomm.not_connected`).
- `uuid` — повний 128-бітний UUID або 16-бітний `"xxxx"` на основі базового UUID Bluetooth.
- Відповідь надходить протягом 20 s, навіть якщо запит стоїть у черзі за іншими відкриттями, тож чекайте щонайменше 25 s.
- Помилки: `rfcomm.not_connected`, `rfcomm.service_not_found`, `rfcomm.service_reserved`, `rfcomm.open_failed`, `rfcomm.busy`.
- Служби гарнітури та гучного зв'язку (`1108`, `1112`, `111E`, `111F`) відхиляються з помилкою `rfcomm.service_reserved` у будь-якій формі UUID. BlueCaster використовує їх для мікрофона гарнітури.
- Наскрізному каналу потрібне з'єднання Classic (A2DP). Для пристрою, підключеного через LE Audio, `rfcomm.open` завжди повертає `rfcomm.not_connected`. Для таких пристроїв використовуйте [наскрізний доступ до GATT](#gatt-passthrough).
- Багато навушників приймають на службі керування лише одного клієнта. Щойно клієнт відкриває канал до навушників, BlueCaster закриває свій канал керування. BlueCaster знову відкриває цей канал, коли клієнт відключається від ядра.
- Поки клієнт керує навушниками, BlueCaster показує налаштування керування шумом, еквалайзера й мультипоінт-підключення, які навушники повідомляють клієнту. Користувачі не можуть змінити їх у BlueCaster.

### Надсилання й отримання {#sending-and-receiving}

`rfcomm.send {channel_id, data}` → `null`

- `data` — base64 (стандартний, із доповненням), щонайбільше 64 KiB на запит.
- Ядро надсилає дані кадрами розміром не більше `mtu` у порядку запитів.
- Помилки: `rfcomm.no_channel`, `rfcomm.busy` (черга заповнена, нічого не надіслано), `rfcomm.timeout` (невідомо, чи надіслано: не повторюйте запит, а відкрийте канал знову).
- Отримані дані надходять як події `rfcomm_data` `{channel_id, data}` і лише до того підключення, яке відкрило канал.

{: .warning }
Надсилайте великі обсяги даних повільно, наприклад під час оновлення прошивки. Канал використовує той самий радіозв'язок, що й звук, тому швидке надсилання великого обсягу даних може спричинити переривання звуку.

### Закриття каналу {#closing-a-channel}

`rfcomm.close {channel_id}` → `null`, щойно дані, надіслані перед закриттям, пішли. Подія `rfcomm_closed` після цього не надходить.

Канал також закривається, коли завершується підключення до іменованого каналу, або з подією `rfcomm_closed` `{channel_id, reason}`:

| `reason` | Значення |
|:--|:--|
| `remote` | Пристрій закрив канал, або з'єднання розірвалося |
| `disconnected` | A2DP-підключення завершилося |
| `stopped` | Стек Bluetooth зупинився |
| `overflow` | Клієнт залишив непрочитаними понад 1 MiB отриманих даних |

## Наскрізний доступ до GATT {#gatt-passthrough}

Доступний, якщо `welcome.features` містить `"gatt"`. Наскрізний доступ до GATT дає для пристроїв LE те саме, що наскрізний канал RFCOMM — для пристроїв Classic. Інструмент звертається до власних служб GATT навушників (наприклад, Qualcomm GAIA, `00001100-d102-11e1-9b23-00025b00a5a5`) через уже наявне LE-з'єднання BlueCaster.

Доступні лише служби виробників: зі 128-бітними UUID і з UUID учасників Bluetooth SIG `FD00`-`FFFF` (наприклад, Fast Pair, `FE2C`). Стандартні служби Bluetooth SIG (16-бітні UUID, менші за `FD00`, як-от LE Audio, заряд акумулятора й відомості про пристрій) і служба слухових апаратів (`FDF0`) зарезервовані для BlueCaster. Для них `gatt.open` повертає помилку `gatt.service_reserved`. Та сама помилка повертається для служби виробника, яку в цей момент використовує один із власних інструментів BlueCaster, наприклад «Розробник > Інструменти > GAIA».

UUID можна вказувати в тих самих формах, що й для `rfcomm.open`. У відповідях ядра UUID завжди повні, 128-бітні, у нижньому регістрі.

### Пошук пристрою та його служб {#finding-the-device-and-its-services}

`gatt.devices` → `GattDevice[]`: пристрої LE, підключені до BlueCaster, кожен у вигляді `{address, name, services}`. `services` перелічує служби, які приймає `gatt.open`, і характеристики кожної з них `{uuid, properties}`. `properties` може містити `read`, `write`, `write_without_response`, `notify` та `indicate`.

Навушники-вкладиші, підключені через LE Audio, — це два пристрої, по одному на кожен вкладиш. Служба виробника може бути на одному з них або на обох.

### Відкриття сеансу {#opening-a-session}

`gatt.open {address, service}` → `{session_id, characteristics}`

- `address` має бути пристроєм LE, підключеним до BlueCaster (`gatt.devices`). Заради цього ядро ніколи не підключається й не виконує сполучення (`gatt.not_connected`).
- Помилки: `gatt.not_connected`, `gatt.service_not_found`, `gatt.service_reserved`.

### Читання, запис і сповіщення {#reading-writing-and-notifications}

`characteristic` — це UUID характеристики зі списку `characteristics` сеансу. Відповідь на запит надходить після того, як відповість пристрій. Запити одного підключення виконуються по черзі.

| Метод | Параметри | Результат |
|:--|:--|:--|
| `gatt.read` | `session_id`, `characteristic` | `{data}`, base64; довге значення зчитується повністю |
| `gatt.write` | `session_id`, `characteristic`, `data` (base64, щонайбільше 512 байтів), `without_response` (bool, необов'язково) | `null`. Надсилає Write Request, на який пристрій відповідає. З `without_response` надсилає Write Command (щонайбільше ATT MTU - 3 байти) |
| `gatt.subscribe` | `session_id`, `characteristic` | `null`. Вмикає сповіщення (notifications) або індикації (indications), якщо характеристика підтримує лише їх |
| `gatt.close` | `session_id` | `null`. Подія `gatt_closed` після цього не надходить |

- Сповіщення надходять як події `gatt_notification` `{session_id, characteristic, data}` і лише до того підключення, яке відкрило сеанс.
- Помилки: `gatt.no_session`, `gatt.no_characteristic`, `gatt.failed` (помилка ATT від пристрою, наприклад `0x03` — запис заборонено), `gatt.timeout` (пристрій не відповів вчасно: невідомо, чи виконано запит), `gatt.bad_request`.
- Після `gatt.close` сповіщення на пристрої лишаються ввімкненими. Ядро лише перестає їх передавати.
- Якщо ту саму службу відкрили два клієнти, обидва отримують усі її сповіщення.

{: .warning }
Як і у випадку з RFCOMM, LE-з'єднання передає також звук. Надсилайте великі обсяги даних повільно.

### Завершення сеансу {#end-of-a-session}

Сеанс також завершується, коли завершується підключення до іменованого каналу, або з подією `gatt_closed` `{session_id, reason}`:

| `reason` | Значення |
|:--|:--|
| `disconnected` | LE-з'єднання з пристроєм розірвалося |
| `stopped` | Стек Bluetooth зупинився |
| `overflow` | Клієнт залишив непрочитаними понад 1 MiB сповіщень |

## Кнопки навушників {#headphone-buttons}

Доступно, якщо `welcome.features` містить `"media_button"`. Коли на навушниках натискають або відпускають кнопку, кожен клієнт отримує подію `media_button`. Підписка не потрібна.

```json
{"type": "event", "rev": 42, "event": {"kind": "media_button", "value": {"button": "play", "pressed": true, "le_audio": false}}}
```

| Поле | Значення |
|:--|:--|
| `button` | Одне зі значень `play`, `pause`, `stop`, `next`, `previous`, `fast_forward`, `rewind`, `volume_up`, `volume_down`, `mute`. Про інші кнопки події не надходять |
| `pressed` | `true`, коли кнопку натиснуто, і `false`, коли її відпущено. Навушники LE Audio повідомляють лише про натискання |
| `le_audio` | `true`, якщо подія надійшла від навушників LE Audio |

- Навушники надсилають `play` або `pause` залежно від того, чи йде, на їхню думку, відтворення. Ці відомості можуть бути застарілими. Якщо потрібно лише перемикати відтворення, обробляйте обидва значення однаково.
- BlueCaster і далі передає у Windows відтворення/паузу, наступний і попередній трек та зупинку як мультимедійні клавіші. У Linux ці кнопки безпосередньо керують медіапрогравачем. У macOS BlueCaster поки не передає їхні натискання. Якщо ваш інструмент сам обробляє кнопки, попросіть користувача вимкнути **Аудіопристрої > Керувати відтворенням кнопками аудіопристрою**. Події надходять і тоді, коли цей параметр вимкнено.

## Швидке керування {#quick-controls}

Доступне, якщо `welcome.features` містить `"tool_controls"`. Кожен метод змінює лише одне налаштування, тож інструменту не потрібно надсилати профіль повністю.

У разі несумісної зміни цих методів `"tool_controls"` буде замінено новою назвою функції. Так інструмент зможе визначити, яку версію підтримує ядро.

### Для всіх методів швидкого керування {#for-every-quick-control}

- `name` — назва збереженого профілю. Якщо `name` не вказано, використовується профіль, з яким зараз передається звук, а коли звук не передається — активний профіль.
- На невідому назву повертається `profile.not_found`.
- Зміна зберігається в профілі й застосовується до потоку так само, як зміна у вікні BlueCaster. Усі клієнти отримують подію `profiles`.
- Якщо надіслати поточне значення, нічого не зміниться.

### Мікрофон {#microphone}

- `profile.set_headset_mic` працює як кнопки режиму мікрофона у вікні:
  - `off` вимикає мікрофон, але зберігає поточний режим.
  - `auto` і `on` перемикають на цей режим і знову вмикають мікрофон.
  - Якщо режим розробника вимкнено, `on` повертає `developer.off`.
- `profile.set_mic_muted` вимикає або знову вмикає мікрофон гарнітури, не змінюючи режим.
- Обидва методи мікрофона повертають `profile.no_mic_output`, доки мікрофон гарнітури не налаштовано для пристрою.
- Поки пристрій підключається, обидва методи мікрофона повертають `stream.busy`.

### Еквалайзер і гучність {#eq-and-volume}

- `profile.set_media_eq` вмикає або вимикає еквалайзер відтворення без повторного підключення. Точки еквалайзера зберігаються.
- `stream.volume_step` змінює гучність навушників на `delta` і повертає нову гучність (0-127).
  - Крок відраховується від гучності, яку навушники повідомили востаннє.
  - Якщо потік не запущено або навушники ще не повідомили гучність, метод повертає `stream.volume_unknown`.
  - На `delta` поза діапазоном від -127 до 127 повертається `stream.bad_volume_step`.

## Сумісність {#compatibility}

- **Можливості.** Перш ніж використовувати доповнення, перевірте `welcome.features`. Ядра до 2.0.2-beta.10 цього поля не надсилають.
- **Невідомі запити.** На запит, який ядро не може прочитати (невідомий метод, хибні параметри), ядро відповідає помилкою `ipc.bad_request`, а підключення лишається відкритим.
  - Ядра до 2.0.2-beta.10 натомість закривають підключення.
  - Будь-який інший нечитабельний кадр закриває підключення.
- **Запити під час запуску.** До отримання `snapshot` у кожного клієнта може бути до 16 запитів у черзі, загалом не більше 256 KiB. На запити понад цю межу ядро відповідає помилкою `ipc.busy`. Окремий запит розміром понад 256 KiB не спричиняє цієї помилки: ядро відповість на нього після завершення запуску.
- **Нові поля.** З часом ядро додає поля до стану й подій.
  - Ігноруйте невідомі поля й не відхиляйте через них повідомлення.
  - Нові типи подій додаються так само: пропускайте подію з невідомим `kind`.
- **Перейменування в 3.0.0** ([#193](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/193)):
  - Ядро й далі очікує підключень також на `\\.\pipe\a2dpwb-<SID>` з тим самим протоколом щонайменше 6 місяців після 3.0.0. Про припинення підтримки буде заздалегідь оголошено в примітках до випуску.
  - М'ютекс ядра стає `Local\BlueCaster_Core`. Протягом того самого періоду ядро утримує також `Local\A2DPWB_v2_Core`, і про вилучення обох буде оголошено разом.

## Приклад {#example}

Мінімальний клієнт на Python (лише стандартна бібліотека), який виводить стан потоку й стежить за його змінами:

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

У Linux і macOS замість відкриття каналу підключіться до сокета. Решта прикладу не змінюється:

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

Щоб випробувати інструмент, не зачіпаючи встановленого BlueCaster, запустіть збірку для розробки із заданими `BLUECASTER_INSTANCE` і `BLUECASTER_CONFIG_DIR` (див. [Збирання](building)) і підключіться до її каналу або сокета.
