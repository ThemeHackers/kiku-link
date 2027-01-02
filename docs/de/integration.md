---
title: Integration (IPC)
layout: default
parent: Startseite
nav_order: 2.7
---

# Integration (IPC)
{: .no_toc }

Ein Werkzeug eines anderen Anbieters kann mit dem Kern von BlueCaster kommunizieren, um:

- den Streamstatus anzuzeigen
- Profile zu starten und zu stoppen
- die Lautstärke einzustellen
- über die Bluetooth-Verbindung von BlueCaster die Dienste der Kopfhörer selbst anzusprechen

Werkzeuge, die das nutzen, stehen unter [Funktioniert mit](works-with).

{: .warning }
> Das Protokoll kann sich zwischen Versionen noch ändern. Maßgeblich sind [`crates/platform/ipc/src/protocol.rs`](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/crates/platform/ipc/src/protocol.rs) und die daraus erzeugten TypeScript-Typen in [`crates/platform/ipc/bindings`](https://github.com/SeiyaFunaokaJP/BlueCaster/tree/main/crates/platform/ipc/bindings).

## Inhalt
{: .no_toc .text-delta }

1. TOC
{:toc}

## Verbinden {#connecting}

Der Kern (`bluecaster-core.exe`) läuft, solange BlueCaster läuft, mit oder ohne Fenster. Unter Windows wartet der Kern auf einer Named Pipe für den Benutzer, unter dem er ausgeführt wird. Unter Linux und macOS wartet der Kern stattdessen auf einem [Unix-Domain-Socket](#socket).

Der Name der Pipe lautet:

```
\\.\pipe\bluecaster-<user SID>
```

- `<user SID>` ist die SID-Zeichenfolge des angemeldeten Benutzers (`S-1-5-21-...`), zum Beispiel aus `whoami /user`.
- Jeder Benutzer hat einen eigenen Kern und eine eigene Pipe. Die DACL der Pipe lässt nur diesen Benutzer zu, und Remote-Clients werden abgewiesen.
- Die Pipe arbeitet im Byte-Modus.
- Mehrere Clients können gleichzeitig verbunden sein (das BlueCaster-Fenster ist einer davon).
- Ob der Kern läuft, prüfen Sie anhand der Pipe, nicht anhand des Mutex des Kerns. Existiert die Pipe nicht, läuft der Kern nicht.
- Mit `BLUECASTER_INSTANCE=<name>` gestartete Entwicklungsbuilds warten stattdessen auf `\\.\pipe\bluecaster-<SID>-<name>`. So können sie neben der installierten Version laufen.

{: .note }
Bis 2.0.x hieß die Pipe `\\.\pipe\a2dpwb-<user SID>`. BlueCaster 3.0.0 bedient **beide** Namen, den alten noch mindestens 6 Monate nach 3.0.0. Ein Client sollte zuerst `bluecaster-<user SID>` versuchen und auf den alten Namen ausweichen. Die Protokollversion bleibt 1.

### Der Socket unter Linux und macOS {#socket}

Die Unterstützung für Linux und macOS ist experimentell. Starten Sie den Kern mit `bluecaster-core` und beenden Sie ihn mit `bluecaster-core --quit`. Der Kern wartet auf einem Unix-Domain-Stream-Socket:

| System | Pfad |
|:-------|:-----|
| Linux | `$XDG_RUNTIME_DIR/bluecaster/core.sock` |
| Linux ohne `XDG_RUNTIME_DIR` | `<settings folder>/run/core.sock` |
| macOS | `<settings folder>/run/core.sock` |

- Der Einstellungsordner (`<settings folder>`) ist unter Linux `~/.config/bluecaster` (oder `$XDG_CONFIG_HOME/bluecaster`) und unter macOS `~/Library/Application Support/BlueCaster`. `BLUECASTER_CONFIG_DIR` hat Vorrang vor beiden.
- Frames, Handshake und Anfragen sind dieselben wie unter Windows. Anfragen für Funktionen, die es nur unter Windows gibt, liefern einen Fehler.
- Nur Programme desselben Benutzers können sich verbinden. Der Ordner hat den Modus `0700`, der Socket den Modus `0600`. Zusätzlich prüft der Kern die Benutzer-ID jedes Clients.
- Ob der Kern läuft, prüfen Sie, indem Sie sich mit dem Socket verbinden. Nach einem Absturz des Kerns kann die Socket-Datei zurückbleiben. Die Datei allein bedeutet also nicht, dass der Kern läuft.
- Ein mit `BLUECASTER_INSTANCE=<name>` gestarteter Kern wartet im selben Ordner auf `core-<name>.sock`.

### Die Dienst-Pipe {#the-service-pipe}

Der BlueCaster-Dienst ist ein Prototyp im Entwicklermodus. Mit ihm funktionieren Bluetooth-Tastaturen und -Mäuse auch auf dem Anmeldebildschirm. Auf einem PC mit installiertem Dienst läuft der Kern als Windows-Dienst. Die benutzerspezifische Pipe gibt es dann nicht. Stattdessen stellt der Kern eine gemeinsame Pipe für alle Benutzer bereit:

```
\\.\pipe\bluecaster-service
```

#### Die Pipe finden und öffnen {#finding-and-opening-the-pipe}

- Versuchen Sie zuerst `bluecaster-<user SID>` und dann `bluecaster-service`.
- Unter dem alten Namen stellt der Dienst keine Pipe bereit.
- Frames, Handshake und Anfragen sind auf beiden Pipes gleich.
- Öffnen Sie die Pipe nur mit `GENERIC_READ | FILE_WRITE_DATA`. Um den Modus der Pipe zu ändern, fügen Sie `FILE_WRITE_ATTRIBUTES` hinzu.

{: .warning }
Die Dienst-Pipe weist Clients ab, die `GENERIC_WRITE` anfordern, weil dieses Zugriffsrecht auch das Erstellen einer weiteren Instanz der Pipe einschließt (`FILE_CREATE_PIPE_INSTANCE`). Pythons `open(..., "r+b")` fordert `GENERIC_WRITE` an. Verwenden Sie stattdessen `CreateFileW` (zum Beispiel über `ctypes`).

#### Den Server prüfen {#checking-the-server}

Um zu prüfen, ob der Server wirklich BlueCaster ist, vergleichen Sie die Prozess-ID des Pipe-Servers (`GetNamedPipeServerProcessId`) mit der Prozess-ID des Dienstes `BlueCaster` (`QueryServiceStatusEx`). Solange der Dienst beendet ist, könnte ein anderes Programm eine Pipe mit diesem Namen erstellen.

#### Anfragen, die sich anders verhalten {#requests-that-behave-differently}

| Fehler | Wann | Was Sie tun können |
|:--|:--|:--|
| `ipc.needs_admin` | Anfragen, die den ganzen PC betreffen, etwa Entwicklermodus, Adaptertreiber oder das Hinzufügen von Tastaturen und Mäusen. Ein Werkzeug kann keine Administratorberechtigung erteilen | Bitten Sie den Benutzer, die Änderung im BlueCaster-Fenster vorzunehmen. Das Fenster fordert die Berechtigung bei Windows an |
| `ipc.not_in_service` | Einige Anfragen, wenn der Kern als Dienst läuft. Dazu gehört `app.quit`, denn der Dienst muss für Tastaturen und Mäuse weiterlaufen | Verwenden Sie stattdessen `app.close`. `app.close` beendet das Streaming und schließt das BlueCaster-Fenster und das Symbol im Infobereich |

### Frames {#frames}

Jede Nachricht ist in beiden Richtungen ein Frame:

1. die Länge des JSON als **u32 little-endian**
2. das JSON (UTF-8)

Frames über 4 MiB werden abgewiesen.

### Handshake {#handshake}

1. Der Client sendet `hello` innerhalb von 5 Sekunden nach dem Verbinden:
   ```json
   {"type": "hello", "protocol": 1, "client": "mytool/1.2.0"}
   ```
   `client` ist ein frei wählbarer Name mit Version. Der Name erscheint im Protokoll des Kerns.
2. Der Kern antwortet mit `welcome` oder mit `reject` und schließt die Pipe (falsche Protokollversion oder kein hello):
   ```json
   {"type": "welcome", "protocol": 1, "server": "bluecaster-core/3.1.9", "features": ["rfcomm", "media_button", "tool_controls", ...]}
   {"type": "reject", "reason": "protocol 2 not supported (core speaks 1)"}
   ```
3. Sobald der Kern bereit ist, sendet er einen `snapshot` mit seinem gesamten Zustand, danach `event`s. Direkt nach dem Start des Kerns kann das einige Sekunden dauern. Warten Sie auf den `snapshot`, bevor Sie Anfragen senden.

Die Protokollversion muss genau übereinstimmen. Abwärtskompatible Ergänzungen werden stattdessen in `features` angekündigt (siehe [Kompatibilität](#compatibility)).

```mermaid
sequenceDiagram
    participant C as Client
    participant B as bluecaster-core
    C->>B: hello (protocol 1)
    alt Protokoll passt
        B-->>C: welcome (features)
        B-->>C: snapshot (ganzer Zustand, rev)
        loop Solange verbunden, in beliebiger Reihenfolge
            B-->>C: event (rev + 1)
            C->>B: request (id)
            B-->>C: response (dieselbe id)
        end
        B-->>C: bye (Kern wird beendet)
    else falsches Protokoll oder kein hello binnen 5 s
        B-->>C: reject, Pipe wird geschlossen
    end
```

## Zustand und Events {#state-and-events}

```json
{"type": "snapshot", "rev": 41, "state": {"adapter": {...}, "devices": [...], "stream": {...}, "profiles": [...], "active_profile": "WH-1000XM5", "settings": {...}, ...}}
{"type": "event", "rev": 42, "event": {"kind": "stream", "value": {"state": "streaming", "profile": "WH-1000XM5", "info": {"codec": "ldac", "bitrate_kbps": 990, ...}, "volume": 80, ...}}}
```

Ein Client braucht keinen eigenen Zustand. Der Client behält den letzten Snapshot und wendet jedes Event darauf an. Jedes Zustands-Event **ersetzt einen ganzen Teil** des Snapshots:

| Event `kind` | Ersetzt |
|:--|:--|
| `adapter` | `adapter` |
| `devices` | `devices` |
| `scanning`, `le_scanning` | `scanning`, `le_scanning` |
| `stream` | `stream` (Zustand, Meldung, Profil, Codec-Informationen, Lautstärke, Akku) |
| `profiles` | `profiles` und `active_profile` |
| `settings` | `settings` |
| `update` | `update` |
| `capture` | `capture` |
| `hid_check` | `hid_checks` und `hid_rolled_back` |
| `v1_running`, `verbose`, `crashes`, `works_report`, `hotkeys_failed`, `tray`, `tray_menu`, `audio_endpoints`, `outputs`, `outputs_channel`, `sink`, `le_sink`, `pc_link`, `gaia`, `rate_test`, `hid_devices`, `hid_candidates`, `hid_passkey`, `hid_health` | das gleichnamige Feld |

- `stream.state` ist eines von `idle`, `connecting`, `streaming`, `reconnecting`, `error`.
- `stream.message` nennt den Grund als [Meldungsschlüssel](#errors-and-messages).
- Jeder Client erhält die Zustands-Events, ohne sie abonnieren zu müssen.
- Ein Event kommt nur, wenn sich etwas ändert. Eine Verbindung kann daher lange still bleiben.

### Der aktive Adapter {#the-active-adapter}

`adapter.active` ist der USB-Adapter, den BlueCaster gerade verwendet. Das Feld ist `null`, solange kein Adapter geöffnet ist: vor der ersten Gerätesuche oder Verbindung und während Bluetooth neu startet.

```json
"active": {"display_name": "RTL8761BU (0x2357:0x0604)", "windows_name": "TP-Link UB500 Adapter", "vid": 9047, "pid": 1540, "vendor": "Realtek", "chip": "RTL8761BU", "bt_version": "5.1"}
```

- `vid` und `pid` sind Zahlen.
- `windows_name`, `chip` und `bt_version` können `null` sein.
- `chip` ist nur bei Realtek-Adaptern bekannt.

### Der Codec-Katalog {#codec-catalogue}

`codec_catalogue` listet die Codecs des Kerns auf, mit einem Eintrag für jede Codec-Karte in BlueCaster. Die Liste bleibt gleich, solange der Kern läuft, daher gibt es dafür kein Event. Ältere Kerne senden dieses Feld nicht.

```json
{"id": "lhdcv5", "codec": "lhdcv5", "name": "LHDC V5", "built_in": true, "developer": false, "auto": true, "qualities": [{"id": "hq", "kbps": "1000", ...}, ...], "abr": true, "rates": [0, 44100, 48000, 96000, 192000], "depths": [0, 16, 24], "options": [{"key": "lhdcv5_low_latency", "kind": "bool"}], ...}
```

- `id` ist der Schlüssel der Karte in `codec_settings` und `codec_order` eines Profils.
- `codec` ist der Wert für das Feld `codec` eines Profils. Er weicht nur bei `aptxadll` von `id` ab, dem Modus mit niedriger Latenz von aptX Adaptive (`codec` ist `aptxad`, und `quality` im Profil ist `ll`).
- `built_in` ist `false` bei einem Codec, den dieser Build nicht streamen kann. `developer` kennzeichnet Codecs, die den Entwicklermodus erfordern.
- In `rates` und `depths` steht `0` für Automatisch.
- `options` listet die eigenen Einstellungen des Codecs auf. Ihre Schlüssel stehen im Profil und in den Einträgen von `codec_settings`.

### Revisionen {#revisions}

- Jedes Zustands-Event trägt die nächste Revision (`rev` + 1).
- Eine Lücke bedeutet, dass ein Event verloren gegangen ist: Fordern Sie mit `state.snapshot` einen neuen Snapshot an.
- Liest ein Client zu langsam, sendet ihm der Kern auch unaufgefordert einen neuen `snapshot`.
- Events, die keinen Zustand betreffen (`link`, `log`, `receiver`, `rfcomm_data`, `rfcomm_closed`, `gatt_notification`, `gatt_closed`, `media_button`, `notification`, `ui_close`), tragen die aktuelle Revision und erhöhen sie nicht.

Wenn der Kern beendet wird, sendet er das Event `bye` und schließt die Pipe.

`ui_close` fordert das BlueCaster-Fenster auf, sich zu schließen, während der Kern als Dienst weiterläuft. Werkzeuge können dieses Event ignorieren.

`notification` enthält eine Nachricht, die das BlueCaster-Fenster als macOS-Mitteilung anzeigt. Werkzeuge können dieses Event ignorieren.

## Anfragen {#requests}

```json
{"type": "request", "id": 7, "method": "stream.start", "params": {"profile": "WH-1000XM5"}}
{"type": "response", "id": 7, "result": null, "error": null}
```

- `id` ist eine beliebige Zahl, die der Client wählt. Die Antwort enthält dieselbe `id`.
- Anfragen laufen parallel, daher können Antworten in anderer Reihenfolge eintreffen.
- `params` entfällt bei Methoden ohne Parameter.
- Eine Anfrage, die den Zustand ändert, wird beantwortet, sobald die Änderung abgeschlossen ist. Die Änderung kommt außerdem als Event an.
- Clients sollten den Zustand anhand der Events anzeigen, nicht anhand der Antwort.

### Fehler und Meldungen {#errors-and-messages}

```json
{"type": "response", "id": 8, "result": null, "error": {"code": "rfcomm.not_connected", "message": {"key": "ipc.error.rfcomm_not_connected", "args": []}}}
```

- `code` ist für Programme gedacht (`adapter.driver_missing`, `app.streaming`, ...).
- `message` ist ein Übersetzungsschlüssel aus den Sprachdateien von BlueCaster ([`app/lang`](https://github.com/SeiyaFunaokaJP/BlueCaster/tree/main/app/lang)) mit Argumenten im printf-Stil, wie die Statustexte im Zustand.
- Ein Werkzeug kann den Schlüssel dort nachschlagen oder zum Code einen eigenen Text anzeigen.

### Methoden {#methods}

Methoden für Werkzeuge:

| Methode | Parameter | Ergebnis |
|:--|:--|:--|
| `state.snapshot` | -- | `Snapshot` |
| `stream.start` | `profile` | `null`; stoppt zuerst einen laufenden Stream |
| `stream.stop` | -- | `null` |
| `stream.set_volume` | `volume` (absolute AVRCP-Lautstärke 0-127) | `null` |
| `stream.volume_step` | `delta` (-127 bis 127) | die neue Lautstärke; siehe [Schnellsteuerung](#quick-controls) |
| `profile.set_active` | `name` | `null` |
| `profile.set_headset_mic` | `name` (optional), `mode` (`off`, `auto`, `on`) | `null`; siehe [Schnellsteuerung](#quick-controls) |
| `profile.set_mic_muted` | `name` (optional), `muted` (bool) | `null`; siehe [Schnellsteuerung](#quick-controls) |
| `profile.set_media_eq` | `name` (optional), `enabled` (bool) | `null`; siehe [Schnellsteuerung](#quick-controls) |
| `device.scan` | `seconds` (3-600) | `Device[]`, auch als Event `devices` |
| `device.scan_stop` | -- | `null`; das laufende `device.scan` gibt dann sein Ergebnis zurück |
| `audio.devices` | -- | `AudioDevice[]` (Aufnahmequellen) |
| `diag.subscribe` | `logs` (Stufe oder `null`), `link` (bool), `receiver` (bool, optional) | `null`; startet oder stoppt die Events `log` / `link` / `receiver` für diese Verbindung |
| `diag.info` | `{"mask": bool}` (optional) | `DiagInfo` (der Text von „Diagnose kopieren“) |
| `rfcomm.open`, `rfcomm.send`, `rfcomm.close` | siehe [RFCOMM-Passthrough](#rfcomm-passthrough) | |
| `gatt.devices`, `gatt.open`, `gatt.read`, `gatt.write`, `gatt.subscribe`, `gatt.close` | siehe [GATT-Passthrough](#gatt-passthrough) | |

{: .note }
Senden Sie bei jedem `diag.subscribe` sowohl `logs` als auch `link`. Jeder Aufruf setzt beide Werte. Fehlt `logs`, werden die Protokoll-Events ausgeschaltet.

Um eine einzelne Einstellung zu ändern, verwenden Sie die [Schnellsteuerung](#quick-controls) statt `profile.save` oder `settings.set`.

#### Mit Vorsicht verwenden {#use-with-care}

Das BlueCaster-Fenster verwendet diese Methoden. Ein Werkzeug sollte sie nur mit Vorsicht einsetzen:

- `profile.save` / `profile.delete`
- `settings.set`: ersetzt **alle** Einstellungen. Senden Sie die neuesten `settings` mit Ihrer Änderung, nie ein unvollständiges Objekt.
- `device.forget` / `device.rename`
- `adapter.*`:
  - `adapter.assign_winusb`, `adapter.assign`, `adapter.restore_driver` und `adapter.repair` zeigen eine UAC-Abfrage.
  - `adapter.probe` und `adapter.run_script`, die Chip-Werkzeuge des Entwicklermodus, halten den Bluetooth-Stack an.
- `app.quit`

#### Methoden nur für das Fenster {#window-only-methods}

Alle oben nicht aufgeführten Methoden dienen den Seiten des Fensters und können sich ohne Ankündigung ändern. Beispiele:

- die anderen `stream.*`- und `settings.*`-Methoden
- die anderen `device.*`-Methoden (`device.import_windows_pairings` zeigt eine UAC-Abfrage)
- die anderen `audio.*`-, `diag.*`- und `app.*`-Methoden
- `auracast.*`, `outputs.*`, `measure.*`, `hid.*` und `receiver.*`

Die vollständige Liste mit Parametern und Ergebnissen ist das Enum `Method` in `protocol.rs`.

## RFCOMM-Passthrough {#rfcomm-passthrough}

Verfügbar, wenn `welcome.features` `"rfcomm"` enthält (2.0.2-beta.10 und neuer). Mit dem Passthrough erreicht ein Werkzeug die RFCOMM-Dienste der Kopfhörer (Steuer-Apps der Hersteller: Akku, Geräuschkontrolle, EQ) über die bestehende Verbindung von BlueCaster. Windows selbst sieht Kopfhörer, die über BlueCaster verbunden sind, nicht.

```mermaid
sequenceDiagram
    participant C as Client
    participant B as bluecaster-core
    participant H as Kopfhörer
    C->>B: rfcomm.open (address, uuid)
    B->>H: RFCOMM-Kanal öffnen
    B-->>C: channel_id, mtu
    loop Solange der Kanal offen ist
        C->>B: rfcomm.send (channel_id, data)
        B->>H: Daten, höchstens mtu pro Frame
        H-->>B: Daten
        B-->>C: rfcomm_data (channel_id, data)
    end
    C->>B: rfcomm.close (channel_id)
```

### Einen Kanal öffnen {#opening-a-channel}

`rfcomm.open {address, uuid}` → `{channel_id, mtu}`

- `address` muss das Gerät sein, an das gerade gestreamt wird. Der Kern baut dafür nie selbst eine Verbindung oder Kopplung auf (`rfcomm.not_connected`).
- `uuid` ist eine vollständige 128-Bit-UUID oder eine 16-Bit-`"xxxx"` auf der Bluetooth-Basis-UUID.
- Die Antwort kommt innerhalb von 20 s, auch wenn andere Öffnungsanfragen davor warten. Warten Sie daher mindestens 25 s.
- Fehler: `rfcomm.not_connected`, `rfcomm.service_not_found`, `rfcomm.service_reserved`, `rfcomm.open_failed`, `rfcomm.busy`.
- Die Headset- und Freisprechdienste (`1108`, `1112`, `111E`, `111F`) werden in beiden UUID-Formen mit `rfcomm.service_reserved` abgelehnt. BlueCaster verwendet sie für das Headset-Mikrofon.
- Der Passthrough braucht eine klassische (A2DP-)Verbindung. Bei einem Gerät, das über LE Audio verbunden ist, liefert `rfcomm.open` immer `rfcomm.not_connected`. Verwenden Sie für solche Geräte den [GATT-Passthrough](#gatt-passthrough).
- Viele Kopfhörer lassen an ihrem Steuerungsdienst nur einen Client zu. Sobald ein Client einen Kanal zu den Kopfhörern öffnet, schließt BlueCaster seinen eigenen Steuerungskanal. BlueCaster öffnet diesen Kanal wieder, wenn die Pipe-Verbindung des Clients endet.
- Solange der Client die Kopfhörer steuert, zeigt BlueCaster die Einstellungen für Geräuschkontrolle, Equalizer und Multipoint, die die Kopfhörer an den Client melden. Benutzer können diese Einstellungen in BlueCaster nicht ändern.

### Senden und empfangen {#sending-and-receiving}

`rfcomm.send {channel_id, data}` → `null`

- `data` ist Base64 (Standard, mit Padding), höchstens 64 KiB pro Anfrage.
- Der Kern sendet die Daten in Frames von höchstens `mtu` Bytes, in der Reihenfolge der Anfragen.
- Fehler: `rfcomm.no_channel`, `rfcomm.busy` (Warteschlange voll, nicht gesendet), `rfcomm.timeout` (unklar, ob gesendet wurde: nicht wiederholen, sondern den Kanal neu öffnen).
- Empfangene Daten kommen als Events `rfcomm_data` `{channel_id, data}` an, und zwar nur bei der Verbindung, die den Kanal geöffnet hat.

{: .warning }
Senden Sie große Datenmengen langsam, zum Beispiel bei einem Firmware-Update. Der Kanal teilt sich die Funkverbindung mit der Audioübertragung, und schnelles Senden großer Mengen kann zu Aussetzern führen.

### Einen Kanal schließen {#closing-a-channel}

`rfcomm.close {channel_id}` → `null`, sobald die vorher gesendeten Daten übertragen sind. Es folgt kein `rfcomm_closed`.

Ein Kanal wird auch geschlossen, wenn die Pipe-Verbindung endet, oder mit einem Event `rfcomm_closed` `{channel_id, reason}`:

| `reason` | Bedeutung |
|:--|:--|
| `remote` | Das Gerät hat den Kanal geschlossen, oder die Verbindung ist abgebrochen |
| `disconnected` | Die A2DP-Verbindung wurde beendet |
| `stopped` | Der Bluetooth-Stack wurde angehalten |
| `overflow` | Der Client hat mehr als 1 MiB empfangener Daten ungelesen gelassen |

## GATT-Passthrough {#gatt-passthrough}

Verfügbar, wenn `welcome.features` `"gatt"` enthält. Der GATT-Passthrough leistet für LE-Geräte, was der RFCOMM-Passthrough für klassische Geräte leistet. Ein Werkzeug erreicht die GATT-Dienste der Kopfhörer (zum Beispiel Qualcomm GAIA, `00001100-d102-11e1-9b23-00025b00a5a5`) über die bestehende LE-Verbindung von BlueCaster.

Zugänglich sind nur Herstellerdienste: 128-Bit-UUIDs und die Mitglieder-UUIDs `FD00`-`FFFF` (zum Beispiel Fast Pair, `FE2C`). Standarddienste der Bluetooth SIG (16-Bit-UUIDs unter `FD00`, etwa LE Audio, Akku und Geräteinformationen) und der Hörgerätedienst (`FDF0`) sind BlueCaster vorbehalten. `gatt.open` lehnt sie mit `gatt.service_reserved` ab. Dasselbe gilt für einen Herstellerdienst, den gerade ein Werkzeug von BlueCaster selbst verwendet, etwa Entwickler > Tools > GAIA.

Für UUIDs gelten dieselben Formen wie bei `rfcomm.open`. Der Kern antwortet mit vollständigen 128-Bit-UUIDs in Kleinbuchstaben.

### Das Gerät und seine Dienste finden {#finding-the-device-and-its-services}

`gatt.devices` → `GattDevice[]`: die mit BlueCaster verbundenen LE-Geräte, jeweils als `{address, name, services}`. `services` führt die Dienste auf, die `gatt.open` annimmt, jeweils mit ihren Characteristics `{uuid, properties}`. `properties` enthält einen oder mehrere der Werte `read`, `write`, `write_without_response`, `notify`, `indicate`.

Über LE Audio verbundene Ohrhörer sind zwei Geräte, eines pro Ohrhörer. Ein Herstellerdienst kann auf einem der beiden oder auf beiden vorhanden sein.

### Eine Sitzung öffnen {#opening-a-session}

`gatt.open {address, service}` → `{session_id, characteristics}`

- `address` muss ein mit BlueCaster verbundenes LE-Gerät sein (`gatt.devices`). Der Kern baut dafür nie selbst eine Verbindung oder Kopplung auf (`gatt.not_connected`).
- Fehler: `gatt.not_connected`, `gatt.service_not_found`, `gatt.service_reserved`.

### Lesen, Schreiben und Benachrichtigungen {#reading-writing-and-notifications}

`characteristic` ist die UUID einer Characteristic aus den `characteristics` der Sitzung. Jede Anfrage wird beantwortet, sobald das Gerät geantwortet hat. Die Anfragen einer Verbindung laufen nacheinander ab.

| Methode | Parameter | Ergebnis |
|:--|:--|:--|
| `gatt.read` | `session_id`, `characteristic` | `{data}`, Base64; ein langer Wert wird vollständig gelesen |
| `gatt.write` | `session_id`, `characteristic`, `data` (Base64, höchstens 512 Byte), `without_response` (bool, optional) | `null`. Ein Write Request, den das Gerät beantwortet. Mit `without_response` ein Write Command (höchstens ATT-MTU - 3 Byte) |
| `gatt.subscribe` | `session_id`, `characteristic` | `null`. Schaltet Notifications ein, oder Indications bei einer Characteristic, die nur diese unterstützt |
| `gatt.close` | `session_id` | `null`. Es folgt kein `gatt_closed` |

- Benachrichtigungen kommen als Events `gatt_notification` `{session_id, characteristic, data}` an, und zwar nur bei der Verbindung, die die Sitzung geöffnet hat.
- Fehler: `gatt.no_session`, `gatt.no_characteristic`, `gatt.failed` (der ATT-Fehler des Geräts, zum Beispiel `0x03`, Schreiben nicht erlaubt), `gatt.timeout` (keine rechtzeitige Antwort: unklar, ob die Anfrage ausgeführt wurde), `gatt.bad_request`.
- Nach `gatt.close` bleiben die Benachrichtigungen im Gerät eingeschaltet. Der Kern leitet sie nicht mehr weiter.
- Öffnen zwei Clients denselben Dienst, erhalten beide alle Benachrichtigungen dieses Dienstes.

{: .warning }
Wie bei RFCOMM überträgt auch die LE-Verbindung gleichzeitig den Ton. Senden Sie große Datenmengen langsam.

### Ende einer Sitzung {#end-of-a-session}

Eine Sitzung endet auch, wenn die Pipe-Verbindung endet, oder mit einem Event `gatt_closed` `{session_id, reason}`:

| `reason` | Bedeutung |
|:--|:--|
| `disconnected` | Die LE-Verbindung zum Gerät ist abgebrochen |
| `stopped` | Der Bluetooth-Stack wurde angehalten |
| `overflow` | Der Client hat mehr als 1 MiB an Benachrichtigungen ungelesen gelassen |

## Kopfhörertasten {#headphone-buttons}

Verfügbar, wenn `welcome.features` `"media_button"` enthält. Wird eine Taste am Kopfhörer gedrückt oder losgelassen, erhält jeder Client ein `media_button`-Event. Ein Abonnement ist nicht nötig.

```json
{"type": "event", "rev": 42, "event": {"kind": "media_button", "value": {"button": "play", "pressed": true, "le_audio": false}}}
```

| Feld | Wert |
|:--|:--|
| `button` | Eines von `play`, `pause`, `stop`, `next`, `previous`, `fast_forward`, `rewind`, `volume_up`, `volume_down`, `mute`. Andere Tasten werden nicht gemeldet |
| `pressed` | `true`, wenn die Taste gedrückt wird, `false`, wenn sie losgelassen wird. LE-Audio-Kopfhörer melden nur das Drücken |
| `le_audio` | `true`, wenn das Event von LE-Audio-Kopfhörern kam |

- Kopfhörer senden `play` oder `pause`, je nachdem, ob ihrer Ansicht nach gerade etwas läuft. Diese Annahme kann veraltet sein. Behandeln Sie beide gleich, wenn Sie die Wiedergabe umschalten.
- BlueCaster gibt Wiedergabe/Pause, nächsten und vorherigen Titel sowie Stopp weiterhin als Medientasten an Windows weiter. Unter Linux steuern diese Tasten den Mediaplayer direkt. Unter macOS gibt BlueCaster sie noch nicht weiter. Wenn Ihr Werkzeug die Tasten selbst verarbeitet, bitten Sie den Benutzer, **Audiogeräte > Wiedergabe über die Tasten des Audiogeräts steuern** auszuschalten. Die Events kommen auch an, wenn diese Einstellung ausgeschaltet ist.

## Schnellsteuerung {#quick-controls}

Verfügbar, wenn `welcome.features` den Eintrag `"tool_controls"` enthält. Jede Methode ändert genau eine Einstellung. Ein Werkzeug muss also nie ein ganzes Profil senden.

Bei einer inkompatiblen Änderung an diesen Methoden wird `"tool_controls"` durch einen neuen Feature-Namen ersetzt. So erkennt ein Werkzeug, welche Version der Kern unterstützt.

### Für jede Schnellsteuerung {#for-every-quick-control}

- `name` ist der Name eines gespeicherten Profils. Ohne `name` gilt das Profil des laufenden Streams, oder das aktive Profil, wenn kein Stream läuft.
- Ein unbekannter Name liefert `profile.not_found`.
- Die Änderung wird im Profil gespeichert und auf den Stream angewendet, genau wie eine Änderung im BlueCaster-Fenster. Jeder Client erhält ein `profiles`-Event.
- Das Senden des aktuellen Werts ändert nichts.

### Mikrofon {#microphone}

- `profile.set_headset_mic` funktioniert wie die Modus-Schaltflächen des Mikrofons im Fenster:
  - `off` schaltet das Mikrofon stumm, der aktuelle Modus bleibt erhalten.
  - `auto` und `on` wechseln in diesen Modus und heben die Stummschaltung auf.
  - Ohne Entwicklermodus liefert `on` den Fehler `developer.off`.
- `profile.set_mic_muted` schaltet das Headset-Mikrofon stumm oder wieder ein, ohne den Modus zu ändern.
- Beide Mikrofon-Methoden liefern `profile.no_mic_output`, solange das Headset-Mikrofon für das Gerät nicht eingerichtet ist.
- Während das Gerät verbunden wird, liefern beide Mikrofon-Methoden `stream.busy`.

### EQ und Lautstärke {#eq-and-volume}

- `profile.set_media_eq` schaltet den Equalizer der Wiedergabe ein oder aus, ohne den Stream neu zu verbinden. Die EQ-Punkte bleiben erhalten.
- `stream.volume_step` ändert die Kopfhörerlautstärke um `delta` und gibt die neue Lautstärke zurück (0-127).
  - Der Schritt geht von der Lautstärke aus, die der Kopfhörer zuletzt gemeldet hat.
  - Läuft kein Stream oder hat der Kopfhörer noch keine Lautstärke gemeldet, liefert die Methode `stream.volume_unknown`.
  - Ein `delta` außerhalb von -127 bis 127 liefert `stream.bad_volume_step`.

## Kompatibilität {#compatibility}

- **Features.** Prüfen Sie `welcome.features`, bevor Sie eine Ergänzung verwenden. Kerne vor 2.0.2-beta.10 lassen das Feld weg.
- **Unbekannte Anfragen.** Eine Anfrage, die der Kern nicht lesen kann (eine unbekannte Methode, fehlerhafte Parameter), wird mit dem Fehler `ipc.bad_request` beantwortet, und die Verbindung bleibt offen.
  - Kerne vor 2.0.2-beta.10 schließen stattdessen die Verbindung.
  - Jeder andere unlesbare Frame beendet die Verbindung.
- **Anfragen während des Starts.** Vor dem `snapshot` können pro Client bis zu 16 Anfragen mit insgesamt höchstens 256 KiB warten. Weitere Anfragen beantwortet der Kern mit dem Fehler `ipc.busy`. Eine einzelne Anfrage mit mehr als 256 KiB erhält diesen Fehler nicht: Der Kern beantwortet sie, sobald er gestartet ist.
- **Neue Felder.** Der Kern ergänzt mit der Zeit Felder im Zustand und in Events.
  - Ignorieren Sie unbekannte Felder und weisen Sie eine Nachricht nicht deswegen zurück.
  - Ebenso kommen neue Event-Arten hinzu: Überspringen Sie ein Event, dessen `kind` Sie nicht kennen.
- **Umbenennung in 3.0.0** ([#193](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/193)):
  - Der Kern wartet mit demselben Protokoll mindestens 6 Monate nach 3.0.0 weiterhin auch auf `\\.\pipe\a2dpwb-<SID>`. Bevor dieser Name entfernt wird, kündigen die Release Notes das an.
  - Der Mutex des Kerns heißt dann `Local\BlueCaster_Core`. Für denselben Zeitraum hält der Kern zusätzlich `Local\A2DPWB_v2_Core`, und beide Entfernungen werden gemeinsam angekündigt.

## Beispiel {#example}

Ein minimaler Python-Client (nur Standardbibliothek), der den Streamstatus ausgibt und dessen Änderungen verfolgt:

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

Unter Linux und macOS verbinden Sie sich mit dem Socket, statt die Pipe zu öffnen. Der Rest des Beispiels bleibt gleich:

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

Um ein Werkzeug auszuprobieren, ohne das installierte BlueCaster zu beeinflussen, starten Sie einen Entwicklungsbuild mit gesetztem `BLUECASTER_INSTANCE` und `BLUECASTER_CONFIG_DIR` (siehe [Bauen](building)) und verbinden Sie sich mit dessen Pipe oder Socket.
