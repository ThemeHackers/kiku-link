---
title: Architektur
layout: default
parent: Startseite
nav_order: 4
---

# Architektur
{: .no_toc }

## Inhalt
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Überblick {#overview}

BlueCaster bringt hochwertige Bluetooth-Codecs auf Windows. Standardmäßig verwendet BlueCaster den WinUSB-Treiber, der in Windows enthalten ist. Sie müssen daher keinen zusätzlichen Kerneltreiber installieren.

- **Codecs**: LHDC V5, LDAC, aptX Adaptive, aptX HD, aptX Low Latency, aptX, Opus, AAC, SBC XQ und SBC, dazu LC3 über LE Audio.
- **Bluetooth-Stack von Windows**: unterstützt für A2DP nur SBC, klassisches aptX und AAC (nur unter Windows 11). BlueCaster ergänzt die übrigen Codecs.
- **Transport**: standardmäßig **BTstack + WinUSB**. Der gesamte Code von BlueCaster läuft dann im Benutzermodus, daher ist keine Treibersignatur nötig.
  - Ein eigener Kerneltreiber von BlueCaster für den Adapter entsteht als experimentelle Option im Entwicklermodus. Dieser Treiber ersetzt WinUSB. Mehr dazu in der [Entwicklernotiz](../driver-method-dev).
- **Sprache**: BlueCaster ist seit Version 2.0 in Rust geschrieben.
  - Die C-Bibliotheken, die sich nicht ersetzen lassen (BTstack und die Codec-Encoder), werden aus dem Quellcode kompiliert und über kleine FFI-Crates aufgerufen.
  - Alles andere ist Rust, auch der SBC-Encoder.

## Prozesse {#processes}

BlueCaster läuft als bis zu drei Programme:

| Programm | Läuft | Aufgabe |
|:---------|:------|:--------|
| `bluecaster-core.exe` | Solange BlueCaster läuft (gestartet vom Fenster, vom Startmenü oder über **Mit Windows starten**) | Bluetooth, Audioaufnahme und Kodierung, Profile und Einstellungen, das Symbol im Infobereich und sein Menü, der IPC-Server. `--cli` führt denselben Kern stattdessen in einer Konsole aus |
| `bluecaster.exe` | Nur solange ein Fenster offen ist (beendet sich 3 Minuten nach dem Schließen des letzten Fensters) | Das Hauptfenster und das Flyout im Infobereich (Rust, GPUI). Hat keinen eigenen Zustand |
| `bluecaster-driver.exe` | Kurz, mit Administratorrechten (UAC), für eine Treiberänderung oder einen Schlüsselimport | Weist einem Adapter WinUSB (oder den experimentellen eigenen Treiber von BlueCaster) zu, stellt den vorherigen Treiber des Adapters wieder her oder liest die Link Keys, die das Windows-Bluetooth für einen Adapter gespeichert hat (`windows-keys`). Beendet sich danach. Verwaltet außerdem die Kabel des eigenen virtuellen Audiotreibers von BlueCaster ([`audio-cable`](../virtual-audio-driver-dev#commands-of-bluecasters-helper), experimentell) |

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
    ui["bluecaster.exe:<br>Fenster und Flyout<br>im Infobereich<br>(GPUI)"]
    src["Windows-Audio:<br>System-Loopback /<br>virtuelles Gerät / eine App"]
    subgraph core["bluecaster-core.exe"]
        ctl["Menü im Infobereich /<br>IPC-Server / CLI (--cli)"] --> svc["Kerndienst:<br>Verbindungszustandsautomat,<br>Codec-Auswahl, Profile,<br>Neuverbindung"]
        svc --> cap["WASAPI-Aufnahme"]
        cap -- PCM --> enc["Encoder-Pipeline"]
        enc --> bt["BTstack"]
    end
    ui <-->|"Named Pipe pro Benutzer"| ctl
    src --> cap
    bt -->|"WinUSB (nusb)"| usb["USB-Bluetooth-Adapter<br>(WinUSB-Treiber)"]
    usb -. Bluetooth .-> hp["Kopfhörer / Lautsprecher"]
    svc -->|UAC| drv["bluecaster-driver.exe<br>(mit Administratorrechten):<br>Adaptertreiber zuweisen / wiederherstellen,<br>Link Keys von Windows lesen"]
    drv -->|SetupAPI| usb
```

- **Der Kern ist kein Windows-Dienst.**
  - Der Kern ist ein gewöhnlicher Prozess des angemeldeten Benutzers, weil der WASAPI-Loopback den Ton aus der Sitzung dieses Benutzers aufnimmt.
  - Ein Mutex pro Sitzung lässt nur eine Instanz zu. Ein erneuter Start des Kerns öffnet das Fenster.
  - Eine Ausnahme ist der [BlueCaster-Dienst](integration#the-service-pipe), ein Prototyp im Entwicklermodus für Bluetooth-Tastaturen und -Mäuse auf dem Anmeldebildschirm. Dann führt der Dienst den Kern aus, und ein Sitzungsagent in der Sitzung des Benutzers übernimmt Aufnahme und Wiedergabe.
- **Der Infobereich gehört zum Kern.**
  - Das Rechtsklickmenü des Symbols (Öffnen, Geräte, Aktionen für Stream und Adapter, Beenden) öffnet sich sofort, ohne das Fenster zu starten.
  - Ein Linksklick öffnet das Flyout oder das Hauptfenster, je nach Einstellungen.
- **Das Fenster zeigt nur an.**
  - Das Fenster erhält einen Snapshot des Kernzustands und danach jede Änderung.
  - Wird das Fenster geschlossen oder stürzt es ab, läuft der Ton weiter.
  - Beim Schließen wird das Fenster nur ausgeblendet, daher öffnet es sich über den Infobereich sofort wieder.
- **Unter Linux und macOS ist einiges anders als unter Windows.**
  - Unter Linux zeigt der Kern sein Symbol nur an, wenn der Desktop einen Infobereich hat. Ein Klick auf das Symbol öffnet das Fenster. Weder das Symbol noch das Fenster wurden bisher auf einem echten Linux-Desktop getestet.
  - Unter Wayland entscheidet der Desktop, ob ein Fenster in den Vordergrund kommen darf. Beim Klick auf das Symbol gibt der Kern die Erlaubnis des Desktops (ein Aktivierungstoken) an das Fenster weiter. Stellt der Desktop kein Token bereit, bleibt das Fenster möglicherweise hinter anderen Fenstern.
  - Unter macOS hat das Fenster ein Symbol in der Menüleiste statt im Infobereich. Wird BlueCaster dort beendet, endet auch der Kern.
  - Unter macOS zeigt der Fensterprozess die Mitteilungen des Kerns an und registriert die Tastenkombinationen, weil macOS beides nur Apps erlaubt. Der Start bei der Anmeldung, die Mitteilungen und die Tastenkombinationen wurden noch nicht auf einem Mac getestet.
  - `bluecaster-core` ohne `--cli` läuft dauerhaft, und andere Programme steuern den Kern über seinen Socket.
  - Nur ein Kern kann den Socket belegen. Wird ein zweiter Kern gestartet, meldet er, dass BlueCaster bereits läuft.
  - `bluecaster-core --quit`, Strg+C und `SIGTERM` stoppen den Stream, geben den Adapter frei und entfernen den Socket.
- **Die Befehlszeile verwendet denselben Kern.** `bluecaster-core.exe --cli` führt den Kern ohne Infobereich und IPC aus. Der Emulatortest läuft auf diese Weise.

## Transport: BTstack + WinUSB {#transport-btstack--winusb}

BlueCaster umgeht den Bluetooth-Stack von Windows vollständig und kommuniziert direkt mit einem USB-Bluetooth-Adapter.

- **WinUSB**: der von Microsoft signierte generische USB-Treiber.
- **BTstack**: ein Bluetooth-Stack mit offenem Quellcode (nicht kommerzielle Lizenz). BTstack implementiert HCI, L2CAP, AVDTP und A2DP im Benutzermodus.

**Vorteile**:
- Keine Kosten für eine Treibersignatur
- Kein Testsignaturmodus erforderlich
- Secure Boot muss nicht deaktiviert werden
- Der gesamte Code läuft im Benutzermodus (einfacheres Debugging)

**Nachteile**:
- Erfordert einen eigenen USB-Bluetooth-Adapter (getrennt vom integrierten Bluetooth von Windows)
- Solange der Adapter WinUSB verwendet, kann das Windows-Bluetooth ihn nicht nutzen, außer über die [gemeinsame Nutzung mit Windows](../shared-radio-dev) (experimentell, Entwicklermodus)
- Der USB-Adapter findet Geräte per Suche (GAP Inquiry), oder der Benutzer gibt die Adresse eines Geräts von Hand ein

**Funktionsweise**:
1. Der Benutzer weist einem USB-Bluetooth-Adapter WinUSB zu, in der App (**Adapter > Durch WinUSB-Treiber ersetzen**, siehe [Treiberzuweisung](#driver-assignment)) oder mit Zadig
2. Das Crate `hci-transport` öffnet den Adapter über WinUSB mit `nusb` und verbindet ihn als HCI-Transport mit BTstack

```mermaid
sequenceDiagram
    participant App as BlueCaster (BTstack)
    participant Ad as USB-Adapter
    participant Sink as Kopfhörer
    App->>Ad: Öffnen über WinUSB,<br>HCI Reset / Init
    opt Adapter benötigt Firmware
        App->>Ad: Firmware-Upload
    end
    App->>Sink: ACL-Verbindung
    Note over App,Sink: SSP Just Works bei der ersten Verbindung<br>(Link Key gespeichert)
    App->>Sink: L2CAP-Kanal, PSM 0x0019<br>(AVDTP-Signalisierung)
    App->>Sink: AVDTP DISCOVER / GET_CAPABILITIES
    Sink-->>App: Stream-Endpunkte und Codecs
    App->>Sink: SET_CONFIGURATION<br>(gewählter Codec), OPEN, START
    loop Während des Streamings
        App->>Sink: AVDTP-Medienpakete über L2CAP
    end
```

### Wiederherstellungsschritte für USB {#usb-recovery-steps}

Der USB-Transport übernimmt die Wiederherstellungsschritte, die echte Adapter schon in v1 brauchten. So findet die nächste Sitzung einen Controller im Ruhezustand vor:

- Setzt beim Öffnen des Adapters die Event- und ACL-Pipes zurück
- Wiederholt einen fehlgeschlagenen Event-Lesevorgang
- Versieht HCI-Befehle mit einer Zeitüberschreitung
- Sendet beim Schließen des Adapters HCI Reset, außer an einen Controller, der noch in seinem Bootloader ist

### BlueCasters eigener Stack über USB {#bluecasters-own-stack-on-usb}

BlueCasters eigener Stack (`bt-stack-host`) nutzt denselben USB-Transport. Außerhalb von Windows gibt es nur diesen Stack. Unter Windows wählt die Umgebungsvariable `BLUECASTER_STACK=rust` diesen Stack für die Entwicklung aus.

- **Linux**: Der Transport übernimmt den Adapter über usbfs vom Bluetooth-Treiber des Kernels und gibt den Adapter beim Schließen an diesen Treiber zurück. Das Headset-Mikrofon nutzt isochrone Übertragungen. Die in BlueCaster enthaltene Kopie von `nusb` ergänzt die Unterstützung dafür.
- **macOS**: Der Transport greift über IOKit auf den Adapter zu. Das Headset-Mikrofon nutzt wie unter Linux isochrone Übertragungen. Mit einem Adapter wurde das Mikrofon noch nicht getestet.
- **Firmware**: `bt-stack` führt die Chip-Loader aus `bt-chips` aus, bevor es den Controller einrichtet. `realtek_common` deckt die meisten Realtek-Chips ab (RTL8761B und andere). Realtek-Chips ohne Loader lehnt `bt-stack` ab.
- **Paketreihenfolge**: Ereignisse und ACL-Daten kommen über verschiedene USB-Endpunkte an und können sich daher überholen. `bt-engine` hält die Daten einer neuen Verbindung zurück, bis das Ereignis eintrifft, das die Verbindung ankündigt.
- **LE Audio**: `bt-stack-host` gibt auch LE Audio, Auracast-Übertragungen und den Ton für Hörgeräte (ASHA) aus. Auch das Werkzeug LE-Audio-Sink läuft darauf. Dieser Teil lief bisher nur mit dem Emulator. `bt-engine` erkennt empfangene ISO-Daten auf der Bulk-Pipe am Handle ihres Streams.

### BlueCasters eigener Stack über den Bluetooth-Treiber des Kernels (Linux) {#bluecasters-own-stack-over-the-kernels-bluetooth-driver-linux}

Auf diesem Weg behält der Bluetooth-Treiber des Kernels den Adapter und lädt dessen Firmware. BlueCaster tauscht HCI-Pakete mit dem Controller über einen rohen HCI-Socket im User-Channel-Modus aus. In diesem Modus nutzt ein einziges Programm den Controller exklusiv.

- **Hilfsprogramm**: Das Öffnen des Kanals erfordert `CAP_NET_ADMIN`. Nur `bluecaster-hci-open` hat diese Capability. Der Kern startet das Hilfsprogramm mit einem Ende eines Socket-Paars als Standardeingabe. Das Hilfsprogramm schaltet den Controller aus, öffnet den Kanal, legt die Capability ab, übergibt den Socket an den Kern und beendet sich. `hci-open-proto` definiert die Argumente des Hilfsprogramms und seine Antworten an den Kern.
- **Firmware**: `bt-stack` überspringt die Chip-Loader, daher funktionieren auch Realtek-Chips.
- **Pakete**: Jeder Lese- und Schreibvorgang überträgt genau ein ganzes Paket. Der Socket lehnt ACL-Pakete mit mehr als 1023 Byte Daten ab, daher hält `bt-engine` die Pakete innerhalb dieser Grenze.
- **Nicht unterstützt**: Sprachverbindungen. Der Kernel nimmt die Pakete an, sendet sie aber nicht an den Adapter.
- **Rückgabe**: Wenn der Socket geschlossen wird, auch nach einem Absturz, gibt der Kernel den Controller ausgeschaltet an das System zurück. Beim normalen Beenden setzt BlueCaster den Controller vorher zurück. Nach einem Absturz bleiben verbundene Kopfhörer verbunden, bis der Controller wieder eingeschaltet wird.

Die Testgruppe `hci-socket` von `bluecaster-emu-test` testet diesen Weg mit einem virtuellen USB-Adapter im Kernel. Die Testgruppe `usb` testet mit demselben virtuellen Adapter Sprachverbindungen über usbfs.

### Wahl zwischen den beiden Wegen (Linux) {#choosing-between-the-two-paths-linux}

`adapter_way` in `bluecaster-core` führt jeden physischen Adapter einmal auf und entscheidet, wie BlueCaster ihn öffnet. Einen Controller des Kernels ordnet das Modul anhand der Instanz-ID dem zugehörigen USB-Gerät zu. Ein eingebauter Controller, der nicht über USB angebunden ist, funktioniert nur mit dem Treiber des Kernels.

- **Automatisch**: BlueCaster öffnet den Adapter direkt, wenn der Zugriff auf das USB-Gerät erlaubt ist und der Chip keine Firmware braucht. Braucht der Chip Firmware, verwendet BlueCaster den Treiber des Kernels, der sie bereits geladen hat. Die eigenen Loader von BlueCaster wurden noch nicht mit echter Hardware getestet. Funktioniert nur ein Weg, verwendet BlueCaster diesen.
- **Erzwungen**: Die Einstellung `adapter_way` (`direct` oder `system`) oder die Option `--adapter-way` legt einen Weg fest. `--hci-socket hci0` überspringt diese Wahl und öffnet den angegebenen Controller über den Treiber des Kernels.
- **Kein Weg funktioniert**: Die Adapterliste nennt den Grund, und der Start eines Streams schlägt mit derselben Meldung fehl.
- **Erneutes Einstecken**: BlueCaster wählt bei jedem Start des Stacks neu. BlueCaster merkt sich den Adapter anhand der Instanz-ID, weil der Kernel dem Controller eine andere Nummer geben kann.
- **Fehlgeschlagener Firmware-Download**: Ob die Firmware-Dateien vorhanden sind, prüft BlueCaster vor der Wahl des Wegs. Schlägt der Download zum Chip danach fehl, wechselt BlueCaster nicht zum anderen Weg.

## Crate-Struktur {#crate-structure}

Der Code ist ein Cargo-Workspace (`Cargo.toml` im Wurzelverzeichnis des Repositorys).

- **Bibliotheken**: `crates/<layer>/<crate>`, ein Ordner pro Schicht.
- **Programme**: `app/src/core`, `app/src/ui`, `app/src/driver` und `app/src/hci-open`.
- Das übernommene Crate `aptx-adaptive` ist eine Pfadabhängigkeit von `codec-aptx-adaptive` und gehört nicht zum Workspace.
- Nur die `*-sys`-Crates (auch `win-sys`) und die Crates von Drittanbietern in `crates/vendored` dürfen `unsafe`-Code enthalten. Die CI prüft diese Regel.

Der Ton durchläuft die Schichten in dieser Reihenfolge: audio → codecs → processing → profiles → stack → transport. `cargo tree` bestätigt heute diese Regeln:

- Die Crates in transport hängen nicht vom Stack ab (`btstack-sys`, `bt-host`).
- Auch die Crates in processing hängen nicht vom Stack ab.
- Auch `vendor-control` hängt nicht vom Stack ab. Es spricht mit einem verbundenen Gerät nur über die Traits aus `link-api`, die beide Stacks implementieren.
- `bluecaster-core` ruft den laufenden Stack ebenfalls nur über `bt-api` auf. `bt-config` enthält die Konfiguration, mit der ein Stack startet. Nur `stack.rs` nennt einen Stack beim Namen: `bt-host` unter Windows oder BlueCasters eigenen `bt-stack-host`. Die Schlüsseldateien kommen aus `bt-store`, die HCI-Mitschnitte aus `bt-hci`.
- Der Stack hängt von keinem Encoder ab und kennt keinen Codec. Ein Stack erhält seine Stream-Endpunkte und jede Konfiguration über `bt-api` als rohe Codec-Informationen und gibt die Fähigkeiten eines Geräts genauso nach oben weiter.
- Der Stack hängt von keinem Crate ab, das das Betriebssystem aufruft, auch nicht indirekt. Der Kern übergibt dem Stack beim Start den Transport als Trait `TransportSource` aus `bt-hci`.

Durchgezogene Pfeile zeigen von einem Crate auf die Crates, die es verwendet.

```mermaid
flowchart LR
    core["bluecaster-core"] --> api["bt-api / link-api<br>(Traits)"]
    vendor["vendor-control"] --> api
    host["bt-host<br>(BTstack)"] -.->|"implementiert"| api
    own["bt-stack-host<br>(eigener Stack)"] -.->|"implementiert"| api
    own --> run["bt-stack"]
    run --> eng["bt-engine"] --> proto["bt-proto"]
    host --> mq["media-queue"]
    run --> mq
    pipe["pipeline"] --> mq
    host --> hci["bt-hci<br>(TransportSource)"]
    run --> hci
    usb["hci-transport"] -.->|"implementiert"| hci
```

Andere Abhängigkeiten folgen der Reihenfolge noch nicht. So nutzt `auracast` das Crate `bt-api` aus `stack`.

Code, der das Betriebssystem aufruft, bleibt in der Schicht, zu der er gehört:

- die Schicht platform
- die Geräte-Crates der Schicht audio (`audio-capture`, `audio-render`, `audio-devices`)
- `pcm-link`, der gemeinsame Audiospeicher zweier Prozesse
- `hci-transport`, die Verbindung zum Adapter
- `input-helper`, das Tastatur- und Mauseingaben an Windows weitergibt
- die Programme in `app/src` und `ui-host`, das zum Programm des Fensters gehört

Alle anderen Crates bekommen über einen Hook oder einen Trait, was sie vom Betriebssystem brauchen. Die Implementierung liefert ein Crate, dem dieser Teil des Systems gehört. Beim Start übergibt `bluecaster-core.exe` dem Kern eine Implementierung von `os-api`. Damit setzt der Kern die meisten Hooks (`os_hooks`).

`python tools/check_layers.py` prüft diese Regeln, auch in der CI. Das Skript führt jede Ausnahme mit ihrer Begründung auf.

| Ordner | Crate | Aufgabe |
|:--|:--|:--|
| `crates/audio` | `audio-capture` | WASAPI-Aufnahme (Crate `wasapi`): System-Loopback, virtuelles Gerät, eine Anwendung (Prozess-Loopback), BlueCasters eigenes virtuelles Kabel; unter Linux PipeWire-Aufnahme (Crate `pipewire`): Standardausgabegerät, BlueCasters eigenes Ausgabegerät, eine Anwendung; unter macOS Core-Audio-Aufnahme (Crate `cpal`): ein Ausgabe- oder Eingabegerät, eine Anwendung; App-Liste, Testton, erneutes Öffnen einer beendeten Quelle (`supervise`) |
| `crates/audio` | `audio-render` | Wiedergabe: das Headset-Mikrofon und die Musik des A2DP-Sink-Werkzeugs auf einem Ausgabegerät (WASAPI, Core Audio oder PipeWire), das eigene Mikrofongerät von BlueCaster unter Linux, WAV-Dateien, Testsignale auf einem zweiten Ausgang |
| `crates/audio` | `audio-devices` | Die Audiogeräte des Systems: Gerätelisten, Standardgerät, Ausgabelautstärke, Lautstärke pro App (Lautstärkemixer, nur Windows und Linux) |
| `crates/audio` | `audio-driver-proto` | Die Nachrichten zwischen der App und BlueCasters eigenem virtuellen Audiotreiber |
| `crates/audio` | `pcm-link` | PCM zwischen zwei Prozessen: ein sperrfreier Ringpuffer im gemeinsamen Speicher und ein Weck-Event |
| `crates/audio` | `resample` | Rechnet die Abtastrate von laufendem Ton auf Systemen um, deren Audio-API das nicht übernimmt. Bandbegrenzt und für den Einsatz in einem Audio-Callback geeignet |
| `crates/audio` | `test-signal` | Testsignale für Messungen (Ton, Sweep, Rauschen, Klicks) und WAV-Dateien davon |
| `crates/codecs` | `ldac-sys`, `openaptx-sys`, `fdkaac-sys`, `lhdcv5-sys`, `opus-sys`, `ssc-sys`, `lc3-sys` | Bauen die C-Encoder und stellen sie bereit. Ein Crate pro Bibliothek, damit die Lizenzen getrennt bleiben |
| `crates/codecs` | `ldacdec-sys`, `lhdcv5-dec-sys` | Bauen die LDAC- und LHDC-V5-Decoder des A2DP-Sink-Werkzeugs und stellen sie bereit |
| `crates/codecs` | `sbc-voice-sys` | Baut die Codecs, die BTstack mitbringt, getrennt vom Stack: den SBC-Decoder, den mSBC-Encoder und -Decoder, die Verschleierung verlorener CVSD-Pakete |
| `crates/codecs` | `a2dp-caps` | Die A2DP-Codecs und die Typen ihrer Aushandlung ohne Encoder: die Codec-Tabelle (`CodecKind`), der Aufbau der Codec Information von SBC und AAC, der Trait `Negotiate` mit dem `Offer`, das er liest, die Konfiguration, die Einstellungen des Entwicklermodus |
| `crates/codecs` | `codec-api` | Der Vertrag der Encoder: der Trait `Encoder` mit seinen Konfigurations- und Fehlertypen und der Deskriptor-Trait `Codec`; nichts Codec-Spezifisches |
| `crates/codecs` | `codec-sbc`, `codec-aac`, `codec-aptx`, `codec-aptx-adaptive`, `codec-ldac`, `codec-lhdcv5`, `codec-opus`, `codec-ssc`, `codec-lc3`, `codec-g722` | Ein Crate je Codec-Familie: ihr Encoder, bei einer A2DP-Familie auch der Code, der ihre Codec Information liest (immer enthalten), und die Deskriptoren ihrer Codecs (`Codec`). Der SBC-Encoder ist eine Rust-Portierung des Encoders aus Bluedroid, auch für SBC XQ und FastStream; G.722 ist in Rust geschrieben; die übrigen Encoder sind sichere Wrapper |
| `crates/codecs` | `codec` | Die Registry: gibt Aushandlung und Deskriptor jedes Codecs heraus (`codec::negotiation`, `codec::descriptor`), erstellt den passenden Encoder, hält fest, was ein Gerät anbietet (`codec::caps::RemoteCaps`), und wählt den Codec. Zu jeder Codec-Familie gehört ein Feature, das ihren Encoder einbaut. Ist das Feature ausgeschaltet, erkennt BlueCaster den Codec weiterhin in den Angeboten eines Geräts, verwendet ihn aber nie |
| `crates/codecs` | `aptx-adaptive` | Der aptX-Adaptive-Encoder in Rust (übernommen aus AKS-Logic/aptx-adaptive-linux, MIT) |
| `crates/codecs` | `le-game-codec` | Spielmodus: der Spiele-Codec der LE-Audio-Gaming-Dongles, ein Encoder und ein Decoder |
| `crates/codecs` | `a2dp-sink` | Die Empfangsseite des A2DP-Sink-Werkzeugs: entpackt und dekodiert, was eine Quelle sendet |
| `crates/processing` | `pipeline` | PCM-Ringpuffer, Formatumwandlung, Downmix, Kodierung, Mediennutzdaten, Taktung, ABR |
| `crates/processing` | `media-queue` | Bringt den kodierten Ton von den Encoder-Threads zum Stack: der Ringpuffer der Medienpakete, die SDU-Warteschlangen von LE Audio, die Verbindungsstatistik |
| `crates/processing` | `le-stream` | Gemeinsam genutzt von den Encoder-Threads und dem LE-Audio-Code: die Konfiguration eines Streams (Kanäle, Codec, Timing) und die Warteschlange mit dem kodierten Ton dazwischen |
| `crates/processing` | `multi-output` | Verteilt eine Aufnahme auf mehrere Ausgaben: die Verzögerungen, die alle Ausgaben synchron halten, ein Paar mit je einer Ausgabe pro Ohr, die Aufteilung der Bitrate |
| `crates/processing` | `chain-api` | Der Vertrag der Module zur Audioverarbeitung: ein Trait für die räumliche Verarbeitung vor der Aufteilung auf die Ausgaben, einer für die Verarbeitung einer einzelnen Ausgabe und ein Weg, Einstellungen während der Wiedergabe zu ändern |
| `crates/processing` | `spatial-matrix` | Der Matrix-Mixer (Entwicklermodus), das erste räumliche Modul: mischt die Kanäle der Quelle für jede Ausgabe und wendet deren Verzögerung, Polarität, EQ und Frequenzweiche an |
| `crates/processing` | `dsp`, `speaker-layout` | EQ, Noise Gate und Limiter; der Lautsprecher jedes Kanals und der Stereo-Downmix |
| `crates/profiles` | `le-audio` | LE Audio: die Logik ohne BTstack oder Windows (Assigned Numbers, LTV, PDUs von PACS / ASCS, Presets, die Modelle für CSIP / VCP / MCP / CCP) |
| `crates/profiles` | `auracast` | Auracast-Übertragungen: Konfiguration und Lautstärke einer Übertragung, 5.1 über zwei Adapter, der Assistent, der Empfänger zur Wiedergabe der Übertragung auffordert |
| `crates/profiles` | `voice-link` | Der Ton des Headset-Mikrofons: die heruntergemischte Aufnahme für die Gegenrichtung und die Sprachcodecs CVSD / mSBC / LC3-SWB über SCO-Nutzdaten. `audio-render` gibt das Mikrofon auf dem gewählten Ausgabegerät aus oder stellt es Apps unter Linux als Eingabegerät bereit |
| `crates/profiles` | `lan-audio` | PC-Audioverbindung: PCM von einem PC zu einem anderen über das lokale Netzwerk, gekoppelt und verschlüsselt |
| `crates/profiles` | `hid-types`, `hid-input`, `hid-bridge`, `input-helper` | Tastaturen und Mäuse: HID-Berichte werden zu Tasten- und Mausereignissen dekodiert. Ein Hilfsprozess in der Sitzung des Benutzers gibt sie an Windows weiter. `hid-types` enthält die Eingabetypen, die `bt-api` verwendet. `hid-bridge` zeigt Gamecontroller und Touchpads in Windows als USB-Geräte an. |
| `crates/profiles` | `link-api` | So spricht der Code über dem Stack mit einem verbundenen Gerät: je ein Trait für RFCOMM, L2CAP, GATT und SDP, dazu ihre Datentypen. `bt-api` enthält all das ebenfalls |
| `crates/profiles` | `vendor-control` | Die eigenen Steuerprotokolle der Kopfhörerhersteller (Geräuschkontrolle, EQ, Multipoint, Akku, Codec-Einstellungen) über RFCOMM, klassisches L2CAP und GATT |
| `crates/stack` | `btstack-sys` | Baut BTstack mit `cc` (MSVC), handgeschriebene FFI-Deklarationen und sichere Wrapper, `btstack_config.h`. BTstack darf nur auf dem Thread seiner Run Loop aufgerufen werden. Das `!Send`-Token `Stack` stellt das sicher |
| `crates/stack` | `bt-host` | Führt BTstack auf einem eigenen Thread aus, gesteuert durch Befehle und typisierte Ereignisse: GAP, A2DP Source, AVRCP, SDP, RFCOMM-Kanäle für das Passthrough (`rfcomm.*`), die SDP-Dienste eines Geräts, AFH, Ausführen der Chip-Loader, der Chip-Abfrage und der Chip-Skripte aus `bt-chips`, LE Audio (`le/`) |
| `crates/stack` | `bt-config` | Womit ein Stack gestartet wird, ohne den Stack selbst: `HostConfig`, der Name des Adapters, die AFH-Kanalrichtlinie, das Flush-Timeout für Medienpakete |
| `crates/stack` | `bt-api` | Die stackneutrale API für den Code über dem Stack: ein Trait pro Rolle (A2DP-Stream, Lautstärke und Tasten, Sprachverbindung, LE Audio, Broadcasts, Hörgeräte, Tastaturen und Mäuse, Kopplung, Gerätesuche, RFCOMM, L2CAP, GATT, SDP), die zugehörigen Datentypen und die A2DP-Stream-Endpunkte als rohe Codec-Informationen. `bt-host` (`BtHost`) und `bt-stack-host` (`StackHost`) implementieren die Traits |
| `crates/stack` | `bt-store` | Die Kopplungsdateien: Link Keys, LE-Bonds, aus Windows übernommene LE-Schlüssel, koordinierte Sets, der GATT-Cache und HID-Deskriptoren. Der Stack nutzt sie, während er läuft. Der Kern ändert sie, während der Stack gestoppt ist |
| `crates/stack` | `bt-stack-host` | BlueCasters eigener Stack hinter `bt-api`: die Verbindungsrichtlinie, Link Keys, Ereignisse und Protokollzeilen |
| `crates/stack` | `bt-stack` | Führt `bt-engine` auf einem eigenen Thread aus, zusammen mit dem Transport, der HCI-Aufzeichnung, den Timern und der Medienwarteschlange. Vorher laufen die Chip-Loader aus `bt-chips`. Führt auch die Chip-Abfrage und Chip-Skripte aus |
| `crates/stack` | `bt-engine` | Die Zustandsautomaten von BlueCasters eigenem Stack, ohne I/O, Threads oder Uhr: HCI, ACL-Verbindungen, L2CAP, SDP, AVDTP Source und Sink, AVRCP, RFCOMM, HFP, HID-Host sowie LE mit GATT-Client, Kopplung und ISO-Streams |
| `crates/stack` | `bt-proto` | Kodiert und dekodiert die Bluetooth-Pakete für `bt-engine`: HCI, L2CAP, SDP, AVDTP, AVRCP, RFCOMM, HFP, ATT, SMP, RTP. Speichert keinen Zustand |
| `crates/transport` | `bt-hci` | Der Vertrag zwischen dem Stack und seinen HCI-Transporten: Pakete, USB-Steuerungsanfragen, der Weg zurück in den Stack; die HCI-Aufzeichnung (`.pklg`) |
| `crates/transport` | `hci-transport` | HCI über USB („H2“) mit `nusb` (WinUSB, IOKit unter macOS, usbfs unter Linux) oder über BlueCasters eigenen Windows-Treiber, H4 über TCP zu einem virtuellen Controller (`tools/bluecaster-emu`) und unter Linux HCI über den rohen Socket, den `bluecaster-hci-open` öffnet. Teilt außerdem einen Adapter mit dem Bluetooth-Stack des Systems (`shared`, experimentell) |
| `crates/transport` | `bt-chips` | Inbetriebnahme des Controllers vor der HCI-Initialisierung: die Chip-Loader (`bringup`), die Suche nach Firmware, die Chip-Abfrage und Chip-Skripte, die Chip-Erkennung |
| `crates/transport` | `hci-socket-sys` | Die Linux-Systemaufrufe, die einen Controller vom Bluetooth-Treiber des Kernels übernehmen: den Socket öffnen, den Controller ausschalten, den Socket binden. Verwendet von `bluecaster-hci-open` und dem Testempfänger `bluecaster-sink` |
| `crates/transport` | `hci-open-proto` | Die Argumente, die der Kern an `bluecaster-hci-open` übergibt, und die Antworten des Hilfsprogramms |
| `crates/transport` | `driver-proto` | Die Nachrichten zwischen der App und BlueCasters eigenem USB-Treiber |
| `crates/transport` | `driver-logic` | Was BlueCasters eigener USB-Treiber entscheidet, ohne Windows aufzurufen. So lässt sich diese Logik ohne das Driver Kit testen. Nur der Treiber verwendet das Crate |
| `crates/transport` | `driver-info` | Was Windows über einen USB-Adapter und seinen Treiber weiß, als reine Daten: das Gerät mit seinen IDs und seinem Status, INF-Dateien von Treiberpaketen, von Werkzeugen wie Zadig erzeugte Pakete, der installierte Treiber. `win-sys` liest die Daten, `bt-chips` und der Kern werten sie aus |
| `crates/platform` | `win-sys` | Win32-APIs ohne Rust-Bibliothek: MMCSS, das Standard-Audiogerät (IPolicyConfig), die WLAN-API (AFH), Energiebenachrichtigungen, der Run-Schlüssel, Medientasten, die DACL der Pipe, Rechteerhöhung, die WinUSB-Treiberzuweisung (SetupAPI) und das Windows-Bluetooth (seine Funkmodule, gekoppelten Geräte und Link Keys) |
| `crates/platform` | `mac-sys` | macOS-APIs ohne sichere Rust-Bibliothek: das Scheduling der Audio-Threads, die Anschlussart eines Audiogeräts, seine Lautstärke, das Standardgerät, Benachrichtigungen bei Änderungen an den Geräten, die gemeinsame Uhr, Ruhezustand und Aufwachen, die Stromquelle, die macOS-Version, CPU-Zeit und Threads des Prozesses, das Abschalten von App Nap für den Prozess, die WLAN-Kanäle, das Symbol in der Menüleiste, die Akzentfarbe, die Apps, die gerade aufnehmen, Taps für den Ton einer App oder eines Geräts, die Mitteilungen der App, Tastenkombinationen, die in jeder App funktionieren, sowie das Drücken von Medientasten. Auf anderen Systemen leer |
| `crates/platform` | `linux-sys` | Linux-Dienste ohne sichere Rust-Bibliothek: erhöht die Priorität der Audio-Threads (mit RealtimeKit über D-Bus oder durch direkte Kernelaufrufe) und nutzt D-Bus für Ruhezustand und Aufwachen, die mit dem System gekoppelten Geräte, Mediaplayer, Desktop-Benachrichtigungen, das Symbol im Infobereich und die WLAN-Frequenzen (vom NetworkManager). Auf anderen Systemen leer |
| `crates/platform` | `os-api` | Was der Kern vom Betriebssystem braucht, mit einem Trait pro Aufgabe (verschlüsselte Dateien, USB-Adapter, das Windows-Bluetooth, WLAN, Energie, Systeminformationen, der Prozess, Eingabe, Namen), und die zugehörigen Datentypen |
| `crates/platform` | `os-host` | Implementiert die Traits von `os-api`: unter Windows mit `win-sys`, unter macOS mit `mac-sys` und unter Linux mit `linux-sys`, dem Kernel und D-Bus |
| `crates/platform` | `ipc` | Die Protokolltypen, die Kern und Fenster gemeinsam nutzen (serde; TypeScript-Typen mit `ts-rs` generiert), das Aufteilen der Nachrichten in Frames und der Unix-Domain-Socket für Linux und macOS |
| `crates/platform` | `service-trust` | Fragt Windows nach dem BlueCaster-Dienst und prüft, ob eine Pipe wirklich zum Dienst gehört |
| `crates/platform` | `session-host` | Führt die sitzungsgebundenen Aufgaben (Gerätelisten, Aufnahme, Wiedergabe) hinter einer Fassade aus, `SessionHost`: entweder im Prozess des Kerns oder im Sitzungsagenten (`--session-agent`) über eine Named Pipe |
| `crates/platform` | `extern-version` | Prüft beim Build, ob jede Bibliothek in `extern/` auf dem Commit aus `extern/versions.txt` steht |
| `crates/app` | `bluecaster-core` (Verzeichnis `core`) | Der Zustandsautomat, Neuverbindungen, Energiesparmodus / Fortsetzen, Profile, Einstellungen und die Migration von v1, Lautstärke-Sync, die Stummschaltung der Ausgabe, Updateprüfung, Download der Realtek-Firmware, der Client für den Empfängertest, Statistik |
| `crates/app` | `ui-model` | Die Logik des Fensters ohne das Fenster: der Zustand des Kerns aus Sicht des Fensters, Übersetzungen, Formatierung und die Regeln der Seiten. Ein einfaches `cargo test` deckt alles davon ab |
| `crates/app` | `ui-host` | Die Aufgaben des Fensterprozesses ohne Oberfläche: die Verbindung zum Kern, In-App-Updates (Signaturen mit `minisign-verify` geprüft), das Dienst-Add-on, die Einzelinstanz-Prüfung und das Protokoll. Außerhalb von Windows gibt es kein Dienst-Add-on, und Updates werden nur gemeldet, nicht installiert |
| `crates/vendored` | `nusb`, `gpui-pre-windows`, `accesskit-windows` | Crates von Drittanbietern mit Änderungen von BlueCaster, die ihre Versionen von crates.io ersetzen |
| `app/src` | `bluecaster-core-exe` (`app/src/core`) | `bluecaster-core.exe`: Kern, Infobereich (`tray-icon` auf einer `tao`-Ereignisschleife, unter Linux D-Bus), IPC-Server, `--cli` |
| `app/src` | `bluecaster-ui` (`app/src/ui`) | `bluecaster.exe`: die Seiten, Steuerelemente und das Design, gebaut auf GPUI (`gpui-kit`), sowie das Fenster des Flyouts im Infobereich. Unter macOS hat das Fenster ein Symbol in der Menüleiste (`os/macos`) und kein Flyout. Der abweichende Code liegt in `os/windows` und `os/portable` |
| `app/src` | `bluecaster-driver` (`app/src/driver`) | `bluecaster-driver.exe`: das Hilfsprogramm mit Administratorrechten. Seine `audio-cable`-Befehle verwenden das Crate `audio-cables` aus dem Workspace des Audiotreibers (`drivers/bluecaster-audio/cables`) |
| `app/src` | `bluecaster-hci-open` (`app/src/hci-open`) | Das Linux-Hilfsprogramm, das für den Kern einen Controller vom Bluetooth-Treiber des Kernels übernimmt. Bei einem gemeinsam genutzten Adapter öffnet es auch den Geräteknoten des Kernels für virtuelle Controller |

## Audiopfad und Threads {#audio-path-and-threads}

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    out["Systemaudio-Ausgabe<br>(Loopback / virtuelles Gerät / eine App)"]
    out --> cap["Thread capture:<br>WASAPI, ereignisgesteuert (meist float32, 44,1–96 kHz)"]
    cap -->|"sperrfreier<br>Ringpuffer (PCM)"| enc["Thread encode:<br>Umwandlung, Downmix, Encoder,<br>Mediennutzdaten + RTP-Header, ABR"]
    enc -->|"sperrfreier<br>Ringpuffer (Pakete)"| stack["Thread bt-runloop: BTstack → AVDTP → L2CAP → HCI"]
    stack --> usb["hci-transport → WinUSB → USB-Bluetooth-Adapter → Funk"]
    usb -.-> hp["Kopfhörer / Lautsprecher"]
```

| Thread | Priorität | Aufgabe |
|:-------|:----------|:--------|
| capture | MMCSS "Audio" | Liest WASAPI; füllt stille Abschnitte mit Stille auf |
| encode | MMCSS "Pro Audio" | Wandelt PCM in das Eingangsformat des Encoders um, kodiert ganze Encoder-Blöcke (der Rest wartet auf die nächste Runde) und packt Frames in Mediennutzdaten. Arbeitet in Runden von etwa 10 ms, damit die Pakete gleichmäßig gesendet werden |
| bt-runloop | -- | Die Run Loop von BTstack. Sendet ein wartendes Paket, sobald L2CAP senden kann. Bei jedem neu eingereihten Paket verwirft die Sendewarteschlange (64 Pakete) Pakete, die 100 ms (350 ms, wenn der Adapter keine Pakete verwirft) gewartet haben, die ältesten zuerst. Nur die Pakete des Medienkanals sind verwerfbar (flushable): Der Adapter verwirft eines, das er nicht innerhalb von 100 ms zustellen konnte |
| USB | -- | WinUSB-Übertragungen: drei laufende Lesevorgänge auf jeder IN-Pipe (Events, ACL-Daten), ein Schreiber für Befehle und einer für ACL-Daten (bis zu 8 laufende Übertragungen) |
| core | Normal | Zustandsautomat, IPC (tokio; die Warteschlangen des RFCOMM-Passthrough pro Verbindung), Einstellungen, Statistik (4 Hz), Updateprüfung |

- **Keine Speicherreservierung, keine Sperren**: Sobald ein Stream läuft, reserviert der Audiopfad keinen Speicher und setzt keine Sperren.
- **Statistik**: atomare Zähler, die der Kern viermal pro Sekunde liest.
- **Zugriff auf BTstack**: BTstack ist nicht threadsicher. Andere Threads schicken ihm daher Befehle, die auf dem Thread bt-runloop ausgeführt werden.

### Thread-Priorität unter Linux {#thread-priority-on-linux}

Die Tabelle oben zeigt die Prioritäten unter Windows. Unter Linux fordert jeder Audio-Thread beim Start eine höhere Priorität an. `linux-sys` probiert die folgenden Wege der Reihe nach und nutzt den ersten, der funktioniert:

1. Eine Echtzeitpriorität von RealtimeKit, einem Systemdienst, den die meisten Desktops mitbringen. RealtimeKit funktioniert nur für Benutzer, die direkt am Computer angemeldet sind, nicht über SSH.
2. Eine direkt gesetzte Echtzeitpriorität. Das funktioniert für root und für Benutzer, deren Limit (`ulimit -r`) es erlaubt.
3. Ein Nice-Wert von -11 von RealtimeKit.
4. Derselbe Nice-Wert, direkt gesetzt, wenn das Limit des Benutzers (`ulimit -e`) es erlaubt.

Wenn nichts davon gelingt, behält der Thread seine normale Priorität. Das Protokoll zeigt jedes Ergebnis einmal.

| Threads | Echtzeitpriorität |
|:--------|:-------------------|
| Encode, Bluetooth-Stack, USB-Übertragungen, HCI-Socket | 20 |
| Capture (füllt nur stille Abschnitte auf), Testton, von einem anderen PC empfangener Ton | 15 |
| Netzwerk-Threads der PC-Audioverbindung | Keine, nur ein Nice-Wert |

- **Aufgenommener Ton** kommt auf einem Thread von PipeWire an. PipeWire legt die Priorität dieses Threads fest.
- **Außer Kontrolle geratene Threads**: Wenn ein Echtzeit-Thread die CPU 150 ms lang ohne Pause belegt, setzt `linux-sys` alle Audio-Threads von BlueCaster auf normale Priorität zurück. Der Ton läuft weiter, und das übrige System reagiert weiterhin.

## Kern und IPC {#core-and-ipc}

Das Fenster kommuniziert mit dem Kern über die Named Pipe des Benutzers `\\.\pipe\bluecaster-<user SID>`. Die DACL der Pipe lässt nur diesen Benutzer zu. Nachrichten sind JSON-Frames mit vorangestellter Länge.

Unter Linux und macOS überträgt der Kern dieselben Nachrichten über einen Unix-Domain-Socket, den nur der Benutzer öffnen kann. Den Pfad nennt [Integration (IPC)](integration#socket).

### Verbindungsablauf {#connection-sequence}

Das Fenster verbindet sich wie jeder andere Client. Handshake, Events und Anfragen sind unter [Integration (IPC)](integration#handshake) beschrieben.

- Antwortet der Kern mit `reject`, meldet das Fenster, dass die beiden Programme aus verschiedenen Versionen stammen.
- Fehlt dem Fenster eine Revision, fordert das Fenster einen neuen Snapshot an.

### Fehler, Abonnements und andere Clients {#errors-subscriptions-and-other-clients}

- **Andere Programme** verwenden dieselbe Pipe oder denselben Socket; siehe [Integration (IPC)](integration).
- **Fehler** sind Codes mit Parametern (zum Beispiel `adapter.driver_missing`), keine Texte. Das Fenster übersetzt sie und zeigt die Lösung direkt neben der Meldung.
- **Häufig aktualisierte Daten** (Verbindungsqualität, Protokoll) werden nur gesendet, solange eine Seite sie abonniert hat.

### Zustandsautomat der Verbindung {#connection-state-machine}

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Connecting: Start
    Connecting --> Streaming: Stream gestartet
    Connecting --> Idle: gestoppt
    Connecting --> Error: Fehler bei Init /<br>Verbindung / Codec
    Streaming --> Reconnecting: Verbindung verloren
    Reconnecting --> Streaming: wieder verbunden
    Reconnecting --> Error: Neuverbindung<br>fehlgeschlagen
    Reconnecting --> Idle: Stopp
    Streaming --> Idle: Stopp
    Error --> Connecting: erneut starten
```

| Situation | Versuche |
|:----------|:---------|
| Fehlgeschlagener Verbindungsaufbau | Bis zu 3 |
| Abgebrochene Verbindung: Kopfhörer außer Reichweite | 3 sofort, danach 10 weitere über etwa 9 Minuten. Eine Einstellung im Entwicklermodus ändert die späteren Versuche |
| Abgebrochene Verbindung: Kopfhörer, die ausgeschaltet waren und sich wieder verbunden haben | Bis zu 3 |
| Abgebrochene Verbindung nach einem Neustart des Stacks (nach dem Energiesparmodus oder wenn ein Adapter nicht mehr reagierte) | Bis zu 10 |

Kopfhörer, die ausgeschaltet wurden oder zu einem anderen Gerät gewechselt haben, versucht BlueCaster nicht zu erreichen. Sonst könnte BlueCaster die Kopfhörer einem Smartphone wegnehmen. Stattdessen wartet BlueCaster, bis sich die Kopfhörer wieder verbinden.

Wechselt der PC in den Energiesparmodus, stoppt der Kern BTstack, ohne den Verbindungsverlust als Fehler zu zählen. Nach dem Aufwachen verbindet sich der Kern erneut.

## Treiberzuweisung {#driver-assignment}

Windows 8 und neuer enthalten den von Microsoft signierten WinUSB-Treiber (`winusb.inf`). `bluecaster-driver.exe` macht über SetupAPI dasselbe wie im Geräte-Manager „Treiber aktualisieren > Aus einer Liste auswählen > WinUsb Device“:

1. Den Adapter über seine Geräteinstanz-ID öffnen.
2. Einen Wert `DeviceInterfaceGUIDs` in seine `Device Parameters` schreiben, damit WinUSB eine Geräteschnittstelle für ihn registriert.
3. Das Modell „WinUsb Device“ aus `%SystemRoot%\INF\winusb.inf` auswählen und mit `DiInstallDevice` installieren.
   - Der mitgelieferte Treiber ist signiert, daher wird kein Zertifikat installiert.
   - Zadig / libwdi signieren dagegen eine erzeugte INF mit einem selbst signierten Zertifikat.
4. **Wiederherstellen**: das Gerät entfernen (`DiUninstallDevice`) und neu erkennen lassen.
   - Windows wählt dann wieder den am besten bewerteten Treiber (normalerweise `BthUSB` oder den Treiber des Herstellers).
   - Der vorherige Treiber des Adapters wird im Einstellungsordner (`adapters\driver\`) gespeichert und nach der Wiederherstellung mit dem Ergebnis verglichen.
   - `restore --records <folder>` stellt alle gespeicherten Adapter in einem einzigen Lauf mit Administratorrechten wieder her. Das Deinstallationsprogramm nutzt das nach einer Rückfrage.

**Rechteerhöhung**:
- Der Kern läuft nie als Administrator.
- Für eine Zuweisung oder Wiederherstellung startet der Kern das Hilfsprogramm mit einer UAC-Abfrage (`ShellExecuteEx` "runas") und liest dessen JSON-Ergebnis.
- Das Auflisten der Adapter und ihrer Treiber benötigt keine Administratorrechte.

**Der eigene Treiber von BlueCaster** (experimentell, Entwicklermodus):
- `assign --method driver` installiert auf dem Adapter den eigenen Treiber von BlueCaster statt WinUSB. Ohne `--method` weist das Hilfsprogramm WinUSB zu.
- Das Treiberpaket muss im Ordner `driver` neben `bluecaster-driver.exe` liegen. Bisher enthält keine Version dieses Paket, daher schlägt die Zuweisung mit `driver_package_missing` fehl.
- Das **Wiederherstellen** funktioniert bei beiden Treibern gleich.
- Die [Entwicklernotiz](../driver-method-dev) beschreibt den Treiber und seinen aktuellen Stand.

```mermaid
sequenceDiagram
    participant Core as bluecaster-core
    participant Drv as bluecaster-driver (mit Administratorrechten)
    participant Win as Windows (SetupAPI)
    Core->>Drv: Start mit UAC-Abfrage
    alt Zuweisen
        Drv->>Win: DeviceInterfaceGUIDs<br>in Device Parameters
        Drv->>Win: winusb.inf<br>(WinUsb Device) installieren
    else Wiederherstellen
        Drv->>Win: Gerät entfernen und neu aufzählen
        Win->>Win: wählt seinen besten Treiber wieder
    end
    Drv-->>Core: Ergebnis (JSON)
```

## Wichtige Module {#key-modules}

### Codec-Wahl (`codec::caps`) {#codec-choice-codeccaps}

`codec::caps` liest, was die Gegenseite anbietet, und entscheidet, mit welchem Codec, welcher Abtastrate und welcher Qualität gestreamt wird.

```mermaid
flowchart TD
    mode{"Codec im Profil"} -->|"Automatisch"| pick["Mit dem Codec streamen,<br>den Automatisch wählt"]
    mode -->|"Bestimmter Codec"| offers{"Bietet das Gerät<br>den Codec an?"}
    offers -->|"Ja"| use["Mit dem gewählten<br>Codec streamen"]
    offers -->|"Nein"| forced{"Trotzdem auf der Karte gewählt?<br>(codec_forced)"}
    forced -->|"Ja"| use
    forced -->|"Nein (Profil oder --fallback)"| pick
    forced -->|"Nein (Befehlszeile)"| err["Fehler melden"]
```

- **Fähigkeiten der Gegenseite**: wertet die standardisierten Elemente für SBC und AAC sowie die Hersteller-Codecs aus.
  - aptX LL wird unter beiden Vendor IDs erkannt.
  - aptX Adaptive wird für R1- und R2-Senken erkannt und ist nur mit 48 kHz Stereo nutzbar.
- **Codec-Wahl**: Automatisch nimmt den Codec mit der höchsten Klangqualität, den die Gegenseite anbietet.
  - Ein Codec, der auf seiner Karte gewählt wurde, obwohl die Gegenseite ihn nicht anbietet (`codec_forced` des Profils), wird trotzdem angefordert, ohne Ausweichen (`RemoteCaps::forcing`).
  - Ein Codec, dessen Karte mehr anbietet, als die Gegenseite aufführt (`unlisted_options`), wird aus `RemoteCaps::unlisted` konfiguriert.
- **Einstellung für die automatische Auswahl** (`auto_codec`, Codecs > Automatisch den unterstützten Codec mit der höchsten Qualität wählen): Solange die Einstellung eingeschaltet ist, streamt jedes A2DP-Profil wie Automatisch mit dessen Standardeinstellungen.
  - Seit Schema 5 eine Einstellung für alle Geräte.
  - Das Profil des Geräts behält seinen gewählten Codec für den Fall, dass die Einstellung ausgeschaltet wird.
- **Codec-Reihenfolge**: folgt der Reihenfolge, die der Benutzer durch Ziehen der Karten des Geräts festgelegt hat (`codec_order` des Profils; `codec::AutoOrder`, leer für höchste Klangqualität zuerst).
  - Die Reihenfolge gilt für die Wahl von Automatisch und für das Ausweichen eines gewählten Codecs, auch bei automatischer Auswahl.
  - FastStream, Opus 05 und SSC werden nie automatisch gewählt und sind nie Ausweichcodec.
- **Abtastrate der aptX-Familie**: 44,1 oder 48 kHz, aus den Raten, die die Gegenseite meldet. WASAPI rechnet die Aufnahme um.
  - aptX Adaptive verwendet 48 kHz. 96 kHz verwendet es, wenn 96 kHz gewählt ist, die Qualität Hoch ist und die Senke R2 ist und 96 kHz aufführt.
- **Abtastrate auf Automatisch** (auch bei automatischer Auswahl): fordert 48 kHz an. Führt die Senke 48 kHz nicht auf, nimmt die Auswahl jedes Codecs die beste aufgeführte Rate (Issue #86: nicht die höchste aufgeführte Rate und nicht die Mischrate von Windows).
- **Qualität**: Die Qualität des Profils wird den Stufen zugeordnet, die der Codec anbietet (`Quality::for_codec`, Issue #86):

  | Codec | Qualitäten |
  |:------|:----------|
  | LDAC | Hoch / Mittel (`sq`) / Niedrig (`mq`) |
  | LHDC V5 | Hoch / Mittel-hoch (`mhq`) / Mittel (`sq`) / Niedrig (`mq`) |
  | aptX Adaptive | Hoch / Niedrige Latenz |
  | Jeder andere Codec | Hoch (die höchste Bitrate, die das Gerät annimmt) |

  Eine Qualität, die der Codec nicht mehr hat (Standard / Mobil bei aptX Adaptive, die niedrigeren Stufen von AAC), läuft als Hoch.
- **Gespeicherte Fähigkeiten**: Für jeden Codec, den das Gerät angeboten hat, speichert `codec::caps`, was das Gerät aufführt (`KnownCodecs.caps`: Abtastraten, Bittiefen, maximale Bitrate; `RemoteCaps::listed_*`). Die Codec-Einstellungen bieten dann nur diese Werte an. Den Bitpool-Bereich von SBC hat BlueCaster schon vorher gespeichert.

<details markdown="1">
<summary>Umstieg von den 2.0.2-Betas</summary>

Die 2.0.2-Betas hatten eine Codec-Reihenfolge für alle Geräte, `auto_order` in settings.json. Diese Einstellung wird jetzt ignoriert.

</details>

### Bluetooth-Host (`bt-host`) {#bluetooth-host-bt-host}

**Aufgaben**:

- **Stack**
  - BTstack mit dem USB- (oder TCP-)HCI-Transport auf einem eigenen Thread ausführen
  - Stream-Endpunkte registrieren: Hersteller-Codecs (LDAC, aptX HD, aptX, aptX LL, LHDC V5, FastStream, Opus, Opus 05, aptX Adaptive, SSC) sowie SBC (auch von SBC XQ verwendet) und AAC: insgesamt 12. Das Limit von BTstack (`MAX_NR_AVDTP_STREAM_ENDPOINTS`) liegt höher, weil auch das A2DP-Sink-Werkzeug und weitere gleichzeitig verbundene Kopfhörer Endpunkte brauchen
  - SDP-Einträge registrieren: A2DP Source, AVRCP Controller, AVRCP Target und HFP Audio Gateway (nur für den Akkustand und nur, solange diese Einstellung eingeschaltet ist)
- **Verbindungen**
  - SSP-Kopplung verwalten (Just Works, General Bonding; Link Keys werden gespeichert)
  - Eine halboffene Verbindung nach einer Zeitüberschreitung beim Verbinden abbauen, damit erneute Versuche funktionieren
  - Einen fehlgeschlagenen Verbindungsaufbau wiederholen (bis zu 3 Versuche) und die Ursachen unterscheiden: keine Antwort, stumme Verbindung, Gegenseite hat die Verbindung beendet, Authentifizierung
  - Einen Link Key, den das Gerät nicht mehr kennt, verwerfen und erneut koppeln
  - GAP Inquiry für die Gerätesuche
- **Audiosteuerung und Verbindungsqualität**
  - AVRCP Absolute Volume und die Tasten der Kopfhörer
  - AFH-Host-Kanalklassifizierung sowie RSSI- / AFH-Werte für die Anzeige der Verbindungsqualität
- **Laden der Firmware**
  - Die Chipsatztreiber von BTstack laden die Firmware der meisten Realtek-Chips sowie eine `.hcd`-Datei von Broadcom aus dem Firmware-Ordner
  - Die Loader in `bt-chips` decken Intel, MediaTek, Qualcomm (einschließlich AR30xx), den Patch aus dem Windows-Treiber von Broadcom und die Realtek-Chips ab, deren Firmware nur im Windows-Treiber von Realtek enthalten ist (`realtek_btnic`). `bt-host` führt die Loader auf seinem eigenen Thread aus
  - Die Seite Adapter zeigt den Fortschritt an, während der Adapter startet
- **Entwicklermodus**
  - Die Chip-Abfrage: wie ein Adapter auf standardisierte Lesebefehle antwortet, als JSON-Bericht in `logs\probe\`
  - Chip-Skripte: als Text geschriebene Anfragen, die auf einem Adapter mit WinUSB laufen
  - Die SDP-Dienste, die ein verbundenes Gerät aufführt
- **HCI-Aufzeichnung** (`.pklg`), einschließlich des Verbindungsaufbaus, wenn die Aufzeichnung während einer Verbindung beginnt

**Wichtige verwendete BTstack-APIs**:
- `a2dp_source_create_stream_endpoint()` — Codec-Endpunkte registrieren
- `a2dp_source_establish_stream()` — Mit der A2DP-Senke verbinden
- `a2dp_source_set_config_other()` — Herstellerspezifischen Codec konfigurieren
- `a2dp_source_stream_send_media_payload_rtp()` — Kodiertes Audio mit einem RTP-Header senden (LDAC, aptX HD, AAC, SBC, SBC XQ, LHDC V5, Opus)
- `a2dp_source_stream_send_media_packet()` — Rohe Medienpakete ohne RTP-Header senden (aptX, aptX LL, FastStream) oder mit dem eigenen RTP-Header von BlueCaster (aptX Adaptive)

### Audioaufnahme (`audio-capture`) {#audio-capture-audio-capture}

Unter Windows verwendet `audio-capture` die Windows Audio Session API:

- **Quellen**: System-Loopback des Standardausgabegeräts, Loopback eines gewählten (virtuellen) Geräts oder Prozess-Loopback einer Anwendung und ihrer untergeordneten Prozesse (Windows 10 Build 19041 oder neuer)
- **Format**: liefert das Mixformat des Geräts im gemeinsamen Modus (meist float32). Die Pipeline wandelt es für den Encoder um.
- **Modus Anwendung**: wartet, bis die Anwendung läuft, und nimmt sie nach einem Neustart wieder auf
- **Unter macOS** (`src/macos/`): nimmt über Core Audio auf (Crate `cpal`). Die Aufnahme eines Ausgabegeräts oder einer App erfordert macOS 14.6 oder neuer.
  - Der Anwendungsmodus nimmt den Ton der App-Prozesse über einen Core-Audio-Tap auf und passt sich an, wenn Prozesse starten oder enden. Die Hilfsprogramme im Bundle der App gehören dazu.
  - Ein Ausgabegerät, das auch einen Eingang hat, wird über einen Tap aus `mac-sys` aufgenommen, weil `cpal` stattdessen das Mikrofon aufnehmen würde.
  - Keine der beiden Tap-Arten wurde bisher auf einem Mac getestet.
- **Unter Linux** (`src/linux/`): nimmt über PipeWire auf (Crate `pipewire`).
  - Der Anwendungsmodus verbindet alle PipeWire-Streams der App mit der Aufnahme. Die App ist weiterhin auf ihrem eigenen Ausgabegerät zu hören.
  - Der System-Loopback nimmt das Standardausgabegerät auf und wechselt mit, wenn sich das Standardgerät ändert.
  - Das virtuelle Gerät ist BlueCasters eigenes virtuelles Audiogerät (nur Lautsprecher). Das Gerät ist der Aufnahme-Stream selbst. Es existiert daher nur während einer Aufnahme und braucht keinen Treiber. Der [Windows-Treiber](../virtual-audio-driver-dev) für denselben Zweck ist in Entwicklung.
  - PipeWire wandelt den Ton in die angeforderte Abtastrate um und liefert float32 auf seinem Echtzeit-Thread.
- **Lautstärke pro App** (`audio-devices`): stellt Lautstärke und Stummschaltung einer App auf der Standardausgabe ein, wie der Lautstärkemixer von Windows. Unter Linux wird die Lautstärke der PipeWire-Streams der App auf allen Ausgängen eingestellt.
  - Die Lautstärke einer Sitzung wirkt sich auf die Loopback-Aufnahme aus.
  - Das gilt auch, wenn der Kern diese Ausgabe während eines Streams mit System-Loopback stummschaltet (`bluecaster-core::mute_output`).

### Audiowiedergabe (`audio-render`) {#audio-playback-audio-render}

- **Unter Windows**: Wiedergabe über WASAPI im gemeinsamen Modus. Windows wandelt die Abtastrate um.
- **Unter macOS** (`src/macos/`): Wiedergabe über Core Audio (Crate `cpal`) mit der aktuellen Abtastrate des Geräts. BlueCaster wandelt die Abtastrate um.
- **Unter Linux** (`src/linux/`): Wiedergabe über PipeWire (Crate `pipewire`). PipeWire wandelt die Abtastrate um.
  - Ist kein Gerät ausgewählt, folgt die Wiedergabe dem Standardausgabegerät.
  - Das Headset-Mikrofon erhält ein eigenes Eingabegerät, **BlueCaster Microphone**. Das Gerät ist der Wiedergabe-Stream selbst. Es existiert daher nur, solange das Mikrofon eingeschaltet ist, und braucht keinen Treiber.
  - Solange keine App von diesem Gerät aufnimmt, liest BlueCaster den Ton des Mikrofons weiter und verwirft ihn. Eine App, die eine Aufnahme startet, erhält daher immer aktuellen Ton.
  - Die Wiedergabe wurde bisher nur in einer PipeWire-Sitzung mit stummen Geräten getestet, noch nicht auf einem Desktop mit Soundkarte.

### Herstellerprotokolle (`vendor-control`) {#vendor-protocols-bluecaster-corevendor}

Manche Ohrhörer bieten einen Codec oder eine Bitrate erst an, nachdem die App des Herstellers über den RFCOMM-Dienst der Ohrhörer einen Modus eingeschaltet hat. Ein Modul pro Hersteller erledigt das über die Verbindung von BlueCaster.

Die Module liegen im Crate `vendor-control`, das `bluecaster-core` als `vendor` reexportiert. Das Crate enthält auch Module, die keinen Codec umschalten. Diese Module sind für Geräuschkontrolle, EQ, Multipoint oder Akkustand zuständig, und zwar bei AirPods, Samsung, Bose, Sennheiser, Pixel Buds, realme, Xiaomi, 1MORE, TOZO, Jabra, Jieli, Baseus, Haylou, Shokz, JBL und Bowers & Wilkins.

So erkennt ein Modul seine Ohrhörer:

- **Device-ID-Eintrag**: Die Hersteller-ID im Eintrag entscheidet.
- **Kein Eintrag**: Ohrhörer gelten als Gerät des Herstellers, wenn sie einen Dienst aufführen, den nur Ohrhörer dieses Herstellers anbieten.
- **ID des Chipherstellers im Eintrag**: Bei vivo, Sony, Nothing, Soundcore, Edifier, Sennheiser, realme und Xiaomi zählt der eigene Dienst des Herstellers, egal welchen Hersteller die Device ID nennt (`Vendor::service_over_device_id`, `Vendor::claim`). Bei OPPO entscheidet immer die Device ID, sofern vorhanden.
- **Keine bekannte ID**: Bei SoundPEATS, QCY und Moondrop schaltet nur **Immer** unter Entwickler > Stream > Hersteller die Codec-Umschaltung ein. Ihre Module prüfen dann die Antworten des Geräts, bevor sie etwas schreiben.
- **Abfrage**: Nennen weder die Device ID noch ein Dienst einen Hersteller, fragt die Geräuschkontrolle nacheinander die Module einiger Hersteller ab (`probe.rs`). Jedes Modul sendet eine Leseanfrage, die nichts verändert, und macht nur weiter, wenn die Antwort das Format seines Herstellers hat.
- **Nie der Gerätename**, weil der Benutzer ihn ändern kann.

Der Kern protokolliert bei jeder Verbindung die Device ID (`vendor::device_id_text` kennzeichnet die ID eines Chipherstellers) und die Hersteller, deren eigene Dienste das Gerät aufführt (`vendor::makers_by_service`). Im Entwicklermodus steht die Device ID auf der Gerätekarte der Registerkarte Funk (`RemoteChip.device_id`). So können Benutzer noch unbekannte IDs melden.

Für alle Module ab Sony in der Tabelle gilt:

- Das Modul läuft nur im Entwicklermodus und wurde noch nicht mit echten Kopfhörern getestet.
- Das Modul verwendet die allgemeine Codec-Umschaltung, die unter der Tabelle beschrieben ist.

Diese Module und das von Huawei laufen nur bei einem Codec, der im Profil gewählt ist, nie bei Automatisch.

| Hersteller | Läuft, wenn | Was das Modul tut |
|:-------|:----------|:---------------------|
| **Huawei / Honor** | Ein Profil LDAC verlangt und die Ohrhörer LDAC nicht aufführen | Schaltet den Modus „Klangqualität zuerst“ der Ohrhörer ein und verbindet sich neu. Erscheint LDAC danach immer noch nicht, schaltet das Modul den Modus bei Ohrhörern, bei denen er vorher aus war, wieder aus |
| **OPPO** | LHDC V5 streamt (gewählt oder durch Automatisch) | Fordert einmal Hi-Res an und verbindet sich einmal neu, um zu lesen, was die Ohrhörer danach aufführen. Das Ergebnis wird bei den Codecs des Geräts (`device_codecs.json`) gespeichert, bis `device.forget_codecs` es löscht. Bringt Hi-Res nichts, schaltet das Modul es bei Ohrhörern, bei denen es vorher aus war, wieder aus |
| **vivo / iQOO** | Vor der [Prüfung auf LE Audio](#le-audio-check), wenn der Adapter LE Audio streamen kann. Der eigene Dienst von vivo zählt auch dann, wenn die Device ID einen anderen Hersteller nennt (beim TWS 5 Pro den Chiphersteller Bestechnic) | Schaltet den Spielmodus ein, weil die Ohrhörer LE Audio nur damit anbieten. Findet die Prüfung kein LE Audio, schaltet das Modul den Spielmodus bei Ohrhörern, bei denen er vorher aus war, wieder aus. Verwenden die Ohrhörer in BlueCaster LE Audio, lässt das Modul den Spielmodus eingeschaltet |
| **Sony** | Ein Profil LDAC verlangt und die Kopfhörer LDAC nicht aufführen | Stellt den Verbindungsmodus auf Vorrang für Klangqualität und versucht bis zu 15 s lang, sich neu zu verbinden, da Kopfhörer für die Änderung neu starten können. Erscheint LDAC danach immer noch nicht, stellt das Modul den vorherigen Modus wieder ein |
| **Nothing / CMF** | Ein Profil LDAC oder LHDC V5 verlangt und die Ohrhörer den Codec nicht aufführen | Stellt die Hi-Res-Codec-Einstellung auf diesen Codec und versucht bis zu 15 s lang, sich neu zu verbinden, da die Ohrhörer für die Änderung neu starten können. Modelle, denen der Codec bekanntermaßen fehlt, bleiben unverändert. Erscheint der Codec danach immer noch nicht, stellt das Modul den vorherigen Wert wieder ein |
| **Soundcore** | Ein Profil LDAC verlangt und die Ohrhörer LDAC nicht aufführen | Schaltet die LDAC-Einstellung der Ohrhörer ein und verbindet sich neu, wie das Sony-Modul. Erscheint LDAC danach immer noch nicht, schaltet das Modul die Einstellung wieder aus. Die letzten Stellen der Dienst-UUID unterscheiden sich je nach Modell. Das Modul vergleicht daher nur den Anfang der UUID und öffnet die UUID, die in den SDP-Einträgen der Ohrhörer steht |
| **EarFun** | Ein Profil LDAC, aptX, aptX HD oder aptX Adaptive verlangt und die Ohrhörer den Codec nicht aufführen | Liest die Codec-Einstellung der Ohrhörer über deren Serial-Port-Dienst und schreibt den Wert, mit dem sie diesen Codec anbieten (LDAC oder die aptX-Familie). Die Ohrhörer starten für die Änderung neu. Wie bei Sony verbindet sich der Stream neu, und das Modul stellt den vorherigen Wert wieder ein, wenn der Codec immer noch nicht erscheint. Viele Geräte haben einen Serial-Port-Dienst. Antwortet ein Gerät auf die Leseanfrage nicht im Format von EarFun, schreibt das Modul daher nichts |
| **Technics** | Ein Profil LDAC verlangt und die Ohrhörer LDAC nicht aufführen | Liest das Modell, das die Ohrhörer melden, und macht nur bei bekannten Technics-Modellen weiter. Der Steuerungsdienst stammt vom Chiphersteller, und Ohrhörer anderer Hersteller verwenden dieselben Befehle für andere Zwecke. Danach stellt das Modul einen Verbindungsmodus mit LDAC ein. Die Multipoint-Einstellung liest das Modul nur: Sind drei Geräte erlaubt, schreibt es nichts |
| **Edifier** | Ein Profil LDAC verlangt und die Kopfhörer LDAC nicht aufführen | Schaltet die LDAC-Einstellung über den eigenen Dienst von Edifier (oder den Serial-Port-Dienst) ein, in einem der beiden Paketformate von Edifier. Danach nehmen die Kopfhörer möglicherweise nur noch LDAC an. Das Modul schaltet die Einstellung daher wieder aus, wenn LDAC nicht erscheint |
| **Audio-Technica** | Ein Profil LDAC verlangt und die Kopfhörer LDAC nicht aufführen | Stellt bei Modellen mit Realtek-Chip den bevorzugten Codec auf LDAC. Erscheint LDAC danach immer noch nicht, stellt das Modul die vorherige Auswahl wieder ein. Bei Modellen mit anderen Chips liest das Modul nur |
| **UGREEN** | Ein Profil LDAC verlangt und die Kopfhörer LDAC nicht aufführen | Schaltet die Hi-Res-Einstellung über den Serial-Port-Dienst ein, aber erst, nachdem es den Zustand mit gültiger Prüfsumme gelesen hat. Wenn das Modul die Einstellung zurücksetzt, schaltet es auch die Verbindung mit zwei Geräten und den Spielmodus wieder ein, falls die Kopfhörer sie ausgeschaltet haben |
| **Cambridge Audio** | Ein Profil LDAC verlangt und die Ohrhörer LDAC nicht aufführen | Liest die Liste der aktivierten Codecs und ergänzt sie um LDAC, unter der eigenen GAIA-Vendor-ID von Cambridge Audio. Entfernt dabei nie einen Codec. Mit LDAC schalten diese Ohrhörer Multipoint aus; das Modul selbst schreibt die Multipoint-Einstellung nicht. Erscheint LDAC nicht, entfernt das Modul nur LDAC wieder |
| **FiiO** | Ein Profil LDAC, aptX, aptX HD oder AAC verlangt und der Empfänger den Codec nicht aufführt | FiiO Control schaltet jeden Codec aus, der nicht angehakt ist. Das Modul ergänzt den Codec daher in der Codec-Liste des Empfängers. Das Modul entfernt nie einen Codec und stellt die vorherige Liste wieder her, wenn der Codec immer noch nicht erscheint. Geändert werden nur Empfänger, deren Gerätetyp das Modul kennt; andere liest es nur |
| **SoundPEATS** | Ein Profil LDAC verlangt und die Ohrhörer LDAC nicht aufführen. Keine bekannte ID: nur mit **Immer** | Schaltet die LDAC-Einstellung über den Serial-Port-Dienst ein, aber nur, wenn die gemeldete Firmware-Zeichenfolge der Ohrhörer die Form von SoundPEATS hat. Bei eingeschaltetem Multipoint schreibt das Modul nichts |
| **QCY** | Ein Profil LDAC verlangt und die Ohrhörer LDAC nicht aufführen. Keine bekannte ID: nur mit **Immer**. Benötigt die LE-Seite des Adapters (LE Audio oder Hörgeräte eingeschaltet) | Findet die Ohrhörer über ihr LE-Advertisement, das ihre klassische Adresse enthält, und schaltet die LDAC-Einstellung über GATT ein |
| **Moondrop** | Ein Profil LDAC verlangt und die Ohrhörer LDAC nicht aufführen. Keine bekannte ID: nur mit **Immer** | Schaltet LDAC über die Codec-Einstellung der App ein, aber nur, wenn die Funktionsliste der Ohrhörer die Codec-Funktion von Moondrop enthält |

Unter Entwickler > Stream > Hersteller legen Sie fest, wann jedes Modul läuft (Automatisch, Immer, Nie). Dort finden Sie auch die eigenen Optionen des Herstellers.

Neuere Module haben keinen eigenen Code im Stream, sondern nutzen einen gemeinsamen Schritt: einen `Vendor`-Eintrag mit einem `CodecSwitch` (die Codecs, die seine Einstellung freischaltet, `ask`, `set_back`). Der Stream fragt den ersten Hersteller, dessen Umschaltung den im Profil gewählten Codec abdeckt. Hat die Einstellung einen Codec nicht freigeschaltet oder war sie dafür schon gesetzt, wird das gespeichert (`switch_asked` in `device_codecs.json`). So werden die Kopfhörer nicht bei jeder Verbindung gefragt. Ein als `untested` markiertes Modul läuft nur im Entwicklermodus.

#### Prüfung klassischer Geräte auf LE Audio (`le_gatt_check`) {#le-audio-check}

Manche Ohrhörer unterstützen LE Audio, melden das aber nicht in ihren Advertising-Daten. Hat BlueCaster bei der Kopplung eines klassischen Geräts auch LE-Schlüssel erhalten, sucht BlueCaster vor dem Start des ersten Streams nach LE Audio:

- BlueCaster verbindet sich über LE und liest die GATT-Dienste. Ein Gerät, das PACS und ASCS aufführt, erhält eine LE-Audio-Seite. Beide Seiten werden zusammen als ein Gerät gespeichert.
- Das Ergebnis steht in `device_codecs.json`, daher läuft die Prüfung nur einmal pro Kopplung. Eine fehlgeschlagene Prüfung wird bei späteren Verbindungen wiederholt, insgesamt bis zu 3 Mal.

Manchmal weicht BlueCaster vom gewählten Codec aus, und die Device ID oder der eigene Dienst nennt einen Hersteller, dessen App diesen Codec möglicherweise verbirgt (`vendor::APP_HINTS`). Dann zeigt die Seite Start während dieses Streams, in welcher App Sie nachsehen sollten. Auf anderen Seiten nennt das Warnsymbol des Codecs die App. Der Hinweis braucht kein Herstellerprotokoll und erscheint bei allen Benutzern.

### Kopplungen (`link_keys`, `win-sys::bt_keys`) {#pairings-link_keys-win-sysbt_keys}

- **Link Keys** werden in `link_keys.txt` gespeichert.
- **Aus Windows übernehmen**: Beim Hinzufügen von Geräten kann der Kern die Schlüssel übernehmen, die das Windows-Bluetooth für den Adapter gespeichert hat, den BlueCaster jetzt verwendet.
  - `bluecaster-driver.exe windows-keys` liest sie (eine UAC-Abfrage).
  - Schlüssel, die BlueCaster schon hat, bleiben erhalten.
  - Übernommene Audiogeräte werden unter ihrem Namen in Windows gespeichert.
- **Der Entwicklermodus** zeigt den Link Key eines Geräts und die SDP-Dienste, die das Gerät aufführt.

#### Verschlüsselung der Schlüsseldateien {#key-file-encryption}

- Die Schlüsseldateien in `pairing\` (Link Keys, LE-Bonds, koordinierte Sets, von Windows übernommene LE-Schlüssel, ersetzte Schlüssel von Windows) sind mit DPAPI für den Windows-Benutzer verschlüsselt (`win-sys::dpapi`).
- Andere Benutzer können sie nicht lesen, und auf einen anderen PC kopiert sind sie ebenfalls unlesbar.
- Klartextdateien früherer Versionen werden gelesen und verschlüsselt neu geschrieben.
- Unter Linux und macOS verschlüsselt BlueCaster diese Dateien mit einem Schlüssel, der im Schlüsselbund des Desktops oder von macOS liegt (`os-host::secret_store`). Hat ein Linux-System keinen Schlüsselbund, bleiben die Dateien im Klartext, aber nur der Benutzer kann sie lesen.
- Eine Datei, die sich nicht entschlüsseln lässt, bleibt als `<name>.undecryptable` erhalten, und ihre Geräte werden neu gekoppelt.
- Den LE-TLV von BTstack verwaltet BlueCaster selbst (der `TlvFile` von `bt-store`, mit dem Inhalt, den `btstack_tlv_windows` geschrieben hat).
- `keys_for_windows.json`, das der Helfer mit Administratorrechten beim Wiederherstellen liest, bleibt Klartext, weil der Helfer als anderer Administrator laufen kann. Die Datei wird gelöscht, sobald der Helfer beendet ist.

### Audio-Encoder {#audio-encoders}

| Encoder | Bibliothek | Bitrate | Merkmale |
|---------|------------|---------|----------|
| LHDC V5 | lhdcv5-enc (C-Portierung des AOSP-Encoders) | 400/500/900/1000 kbps (Niedrig/Mittel/Mittel-hoch/Hoch), höchstens das von der Senke aufgeführte Maximum, ABR 160–400 kbps | 16/24 Bit, 5-ms-Frames, 2 Byte Header der Mediennutzdaten, RTP-Header; niedrige Latenz, wo die Senke sie aufführt (kodiert alle 10 ms statt alle 20; bei ausgeschaltetem ABR kommt der Warteschlangenschutz unten hinzu) |
| LDAC | libldac (AOSP) | 330/660/990 kbps | Modi Hoch/Mittel/Niedrig (HQ/SQ/MQ), ABR |
| aptX Adaptive | aptx-adaptive (reiner Rust-Encoder von AKS-Logic/aptx-adaptive-linux, MIT) | 427 kbps Hoch, 265 kbps Niedrige Latenz (R2-Senken: 270); ABR stuft auf 364/318 herunter (R2: 270/204) | 48 kHz Stereo (96 kHz in Hoch, wenn gewählt, an eine R2-Senke, die es aufführt: 646/340/255 kbps), 24 Bit; ein Codec-Paket pro Medienpaket hinter dem eigenen RTP-Header von BlueCaster; ABR in Hoch; Automatisch nimmt es nach LHDC V5 und LDAC |
| Opus | libopus 1.6.1 | 256 kbps (Stereo; Mono die Hälfte) | A2DP Opus von Android: 48 kHz, 20-ms-Frames (10 ms, falls die Senke nur diese hat), Constrained VBR, begrenzt auf die Mediennutzdaten, ein Frame pro Paket, 1 Byte Header der Mediennutzdaten, RTP-Header |
| SSC | ssc-enc (Open-Source-SSC-Encoder auf Basis von CELT aus libopus 1.1) | 192 kbps (96 kHz: 584); ABR stuft auf 128/88 herunter (96 kHz: 291/152); höchstens 128 an eine Senke ohne das Flag für unbegrenzte Bitrate | Samsung Scalable / Seamless Codec: 44,1/48 kHz 16 Bit, 48 kHz 24 Bit, 96 kHz 24 Bit, Stereo; Frames mit 864 Samples und einem 4-Byte-Header, der die Bitrate angibt; ein Frame pro Paket (zwei bei 291 und 152 kbps), kein Header der Mediennutzdaten, RTP-Header, dessen Zeitstempel Pakete zählt |
| aptX HD | libopenaptx | 529/576 kbps | 24-Bit-Eingang, feste Rate, RTP-Header |
| aptX | libopenaptx | 352/384 kbps (44,1/48 kHz) | 16 Bit Stereo, kein RTP-Header |
| aptX LL | libopenaptx | 352/384 kbps | ca. 32 ms Latenz, kein RTP-Header, Pakete ≤ ca. 7,5 ms |
| AAC | fdk-aac | bis 256 kbps (höchstens die von der Senke aufgeführte Bitrate) | AAC-LC, LATM-Transport |
| SBC XQ | derselbe SBC-Encoder | ca. 385/505/552 kbps | Dual Channel, Bitpool 47 / 43 bei 44,1 / 48 kHz (Hoch); nur wenn das SBC der Senke Dual Channel und einen Bitpool von mindestens 29 erlaubt (der Bitpool wird dann wie bei PipeWire auf das Maximum der Senke begrenzt); teilt sich mit SBC den Stream-Endpunkt, den Header der Mediennutzdaten und den RTP-Header |
| SBC | Rust-Portierung des Bluedroid-Encoders | bis ca. 345 kbps | Verpflichtende A2DP-Grundlage; bitgenau zum C-Encoder (über alle Konfigurationen getestet) |
| FastStream | derselbe SBC-Encoder | 198/216 kbps (44,1/48 kHz) | CSR-Hersteller-Codec, nur Musikrichtung (kein Sprachrückkanal): SBC Joint Stereo Bitpool 29, Frames auf 72 Byte aufgefüllt, 3 pro Paket, kein Header der Mediennutzdaten und kein RTP-Header (wie bei PipeWire); wird von Automatisch nie gewählt |
| LC3 | liblc3 | 32–124 kbps pro Kanal | LE Audio: 16/24/32/48 kHz, 16 Bit, Frames von 7,5 oder 10 ms, ein Frame pro Kanal, über isochrone Kanäle ohne RTP-Header gesendet |
| LC3 LL | derselbe LC3-Encoder | 64–124 kbps pro Kanal | Die Voreinstellungen mit geringer Latenz bei 32/48 kHz: die von GMAP, wenn das Headset GMAP unterstützt, sonst die von BAP |
| Spielmodus | le-game-codec | 328 kbps Stereo oder 138 kbps pro Ohrhörer | LE Audio, 48 kHz: Stereo-Frames von 5 ms oder Frames von 6,25 ms für jeden Ohrhörer; nur im Entwicklermodus, wird von Automatisch nie gewählt |

#### LHDC-V5-Warteschlangenschutz {#lhdc-v5-queue-guard}

Gilt, wenn niedrige Latenz eingeschaltet und ABR ausgeschaltet ist.

- **Start**: Der Encoder beginnt bei 500 kbps und steigt nach jeweils 10 ruhigen Sekunden um eine Stufe, bis er zum ersten Mal herunterstuft.
- **Herunterstufen**: Solange die Sendewarteschlange im Mittel über eine Sekunde 12 oder mehr Pakete enthält, senkt der Encoder die Bitrate um eine Stufe (1000, 900, dann 500 kbps), mit mindestens 2 s Abstand.
- **Hochstufen**: Nach dem Herunterstufen wartet der Encoder 20 ruhige Sekunden und steigt dann wieder um eine Stufe.
- **Zurückhalten**: Hält eine höhere Stufe keine 30 s, verdoppelt sich die Wartezeit (höchstens 10 Minuten). Sobald eine höhere Stufe hält, beträgt die Wartezeit wieder 20 s.

#### LHDC-V5-ABR {#lhdc-v5-abr}

- **Stufen**: die Stufen von Android, 160 bis 400 kbps (256 bis 400 bei 96 und 192 kHz).
- **Absenken**: wie bei Android. Alle 4 gesendeten Pakete fällt die Bitrate auf die niedrigste Stufe, wenn die Sendewarteschlange im Mittel über 0 liegt.
- **Streambeginn**: In den ersten 3 s eines Streams fällt die Bitrate nur, wenn die Warteschlange im Mittel 4 oder mehr Pakete enthält.
- **Anheben**: eine eigene Regel von BlueCaster. Android wartet 3000 Pakete pro Stufe (etwa eine Minute). BlueCaster steigt pro 5 s mit leerer Warteschlange um eine Stufe.
- **Erneuter Versuch**: Eine Stufe, bei der sich die Warteschlange gestaut hat, wird nach derselben Wartezeit wie bei SBC erneut versucht: 10 s, verdoppelt bei jedem weiteren Stau dort, bis zu 2 Minuten.

#### Erweitertes ABR {#extended-abr}

Entwicklermodus, `abr_extended`.

- **LHDC V5**:
  - Erhält weitere Stufen über 400 kbps mit den Raten des Encoders (480 / 500, 900, 1000 kbps), begrenzt durch das Maximum der Senke und die MTU.
  - ABR beginnt weiterhin bei 400 kbps.
  - Über 400 kbps senkt eine Warteschlange, die im Mittel über eine Sekunde 12 oder mehr Pakete enthält, die Bitrate um eine Stufe, und die nächste Absenkung wartet 1 s.
  - Über 400 kbps duldet ein Anheben bis zu 3 wartende Pakete.
  - Kürzere Spitzen sind bei diesen Raten normal und gelten nicht als Stau.
  - Bei 400 kbps und darunter gilt weiterhin das Absenken auf die niedrigste Stufe wie bei Android.
- **LDAC**: behält das ABR von libldac und ergänzt ein eigenes Anheben.
  - Eine Stufe höher auf der Leiter (MQ, 396, 492 kbps, SQ, HQ) für jede Sekunde, in der die Warteschlange leer bleibt.
  - Merkt sich Staus auf dieselbe Weise wie SBC.

#### Encoder-Schnittstelle {#encoder-interface}

- Alle Encoder implementieren den Trait `codec::Encoder`. Ein Encoder gibt das PCM-Format und die Anzahl der Frames an, die ein Aufruf verbraucht, und liefert Codec-Frames zurück. Wie Sie einen Codec hinzufügen, steht in der [Entwicklernotiz](../codec-dev).
- libopenaptx erwartet Gruppen von 4 Stereo-Samples als gepacktes 24-Bit-Little-Endian-PCM.
  - Die aptX-Wrapper wandeln die 16-Bit- oder 32-Bit-Samples in dieses Format um.
  - Ein Mono-Eingang wird auf beide Kanäle kopiert.

## Codec Information Elements der Hersteller-Codecs {#vendor-codec-information-elements}

Nicht standardisierte Codecs werden in AVDTP als Vendor Specific registriert:

| Codec | Vendor ID | Codec ID |
|-------|-----------|----------|
| LHDC V5 | Savitech (0x0000053A) | 0x4C35 |
| LDAC | Sony (0x0000012D) | 0x00AA |
| aptX Adaptive | Qualcomm (0x000000D7) | 0x00AD |
| Opus | Google (0x000000E0) | 0x0001 |
| aptX HD | Qualcomm (0x000000D7) | 0x0024 |
| aptX | APT (0x0000004F) | 0x0001 |
| aptX Low Latency | CSR (0x0000000A) oder Qualcomm (0x000000D7) | 0x0002 |
| FastStream | CSR (0x0000000A) | 0x0001 |
| Opus 05 | The Linux Foundation (0x000005F1, PipeWire) | 0x1005 |
| SSC | Samsung (0x00000075) | 0x0103 |

AAC und SBC verwenden die in der A2DP-Spezifikation definierten Standard-Codec-IDs.

### Größe und Aufbau der Elemente {#element-sizes-and-layout}

Größen der Codec Information Elements (einschließlich der 6 Byte für Vendor ID / Codec ID):

- **aptX**: 7 Byte (Byte 6 = Abtastrate / Kanalmodus)
- **aptX HD**: 11 Byte (Byte 6 wie bei aptX, dazu 4 reservierte Byte); Stereo ist erforderlich
- **aptX LL**: 8 Byte, oder 17 Byte, wenn die Senke das erweiterte Flag („new caps“) setzt.
  - BlueCaster registriert einen aptX-LL-Endpunkt und konfiguriert den Stream mit der Vendor ID, die die Senke verwendet hat.
- **LHDC V5**: 11 Byte (Android `a2dp_vendor_lhdcv5_constants.h`). Nur Stereo.
  - Byte 6: Abtastraten (0x20 44,1k, 0x10 48k, 0x04 96k, 0x01 192k)
  - Byte 7: Bittiefe (0x04 16 Bit, 0x02 24 Bit) und die minimale/maximale Bitrate der Senke
  - Byte 8: Codec-Unterversion (0x01 = V5 ver.1) und 0x10 = 5-ms-Frames
  - Byte 9-10: optionale Funktionen (Low Latency, Lossless, JAS, AR, META)
  - BlueCaster fordert Low Latency an (Byte 9, 0x40), wenn in den LHDC-V5-Einstellungen Niedrige Latenz eingeschaltet ist und die Senke sie aufführt. Die anderen Funktionen bietet BlueCaster nicht an.
  - Die Bitratengrenzen der Senke werden in der Konfiguration zurückgegeben und auf den Encoder angewendet, wie bei Android.
  - Medienpakete tragen einen 2 Byte langen Nutzdaten-Header: Frame-Anzahl << 2 (Latenz-Bits 0) und eine Sequenznummer.
- **FastStream**: 8 Byte (PipeWire `a2dp_faststream_t`).
  - Byte 6: Richtung (0x01 Sink = Musik, 0x02 Source = Sprache)
  - Byte 7: im unteren Nibble die Raten der Senke (0x2 44,1k, 0x1 48k), im oberen Nibble die Rate der Quelle (0x2 16k)
  - BlueCaster bietet und konfiguriert nur die Musikrichtung.
- **Opus**: 7 Byte (Android `a2dp_vendor_opus_constants.h`).
  - Byte 6: Bits 2..0 Kanalmodus (0x01 Mono, 0x02 Stereo, 0x04 Dual Mono), Bits 4..3 Frame-Dauer (0x08 10 ms, 0x10 20 ms), Bit 7 48 kHz
  - BlueCaster bietet Mono und Stereo, 10 und 20 ms an und konfiguriert 20 ms Stereo (Mono nur bei einem Mono-Eingang an eine Senke, die Mono unterstützt).
  - Medienpakete tragen ein Opus-Paket hinter einem 1 Byte langen Nutzdaten-Header (Frame-Anzahl 1 in den unteren 4 Bits).
- **aptX Adaptive**: 40 Byte.
  - Das Capability-Ereignis von BTstack kürzt die Codec Information der Senke auf 30 Byte. Diese enthalten trotzdem alles, was BlueCaster verwendet.
  - SET_CONFIGURATION: 48 kHz mit Source-Typ 2 (Host-Encoder: Die Senke steuert das Timing der Wiedergabe selbst), Stereo.
  - Eine R1-Senke erhält ihre eigenen Bytes für die Ziellatenz zurück, wobei LL0 auf mindestens 80 ms angehoben und eine HQ-Latenz von 0 durch 200 ms ersetzt wird.
  - Eine R2-Senke erhält den eigenen R2-Block der Quelle.

### RTP-Header {#rtp-header}

**RTP oder kein RTP**:

| RTP-Header | Codecs |
|:-----------|:-------|
| 12 Byte langer RTP-Header | LDAC, aptX HD, AAC, SBC, SBC XQ, LHDC V5, Opus |
| **Ohne** RTP-Header (wie bei Android und PipeWire), sodass die gesamte L2CAP-MTU für aptX-Frames zur Verfügung steht | aptX, aptX LL, FastStream |
| Eigener 12 Byte langer RTP-Header von BlueCaster (BTstack fügt keinen hinzu) | aptX Adaptive |

**aptX Adaptive** sendet ein Codec-Paket pro Medienpaket hinter dem eigenen RTP-Header von BlueCaster:

- Payload-Typ 96
- Sequenznummer +1 pro Paket
- Zeitstempel = Samples pro Kanal im Paket (keine Uhr)
- SSRC = Latenzmodus der Senke (0x000000A3 HQ, 0x000000A1 LL)
- Die Nutzdaten werden in 16-Bit-Wörtern byteweise vertauscht.
- HQ-Pakete sind 656 Byte (12 ms), LL-Pakete 348 Byte (10 ms) groß.

## Einstellungen und Dateien {#settings-and-files}

Alles liegt im Einstellungsordner: `%APPDATA%\BlueCaster` unter Windows, `~/.config/bluecaster` unter Linux (oder `$XDG_CONFIG_HOME/bluecaster`) und `~/Library/Application Support/BlueCaster` unter macOS. Mit der Umgebungsvariable `BLUECASTER_CONFIG_DIR` lässt sich ein anderer Ordner angeben.

| Pfad | Inhalt |
|:-----|:-------|
| `settings.json` | App-Einstellungen, mit einer `schema_version`; unbekannte Schlüssel bleiben erhalten |
| `ui-state.json` | Fensterzustand, der zwischen Starts erhalten bleibt: das mit **Später** aufgeschobene Update, die Wahl bei **Nur unterstützte Codecs anzeigen** und ein ausgeblendeter Hinweis |
| `profiles.json` | Profile |
| `eq_presets.json` | Gespeicherte Voreinstellungen des Equalizers, gemeinsam für alle Geräte |
| `devices\devices.txt` | Bekannte Geräte |
| `devices\le_audio_devices.txt` | LE Audio: die LE-Audio-Einträge der Geräteliste |
| `devices\play_record.json` | Wie lange jedes Gerät mit welchem Codec und Adaptermodell störungsfrei abgespielt hat, für die Frage nach einem Gerätebericht; bleibt auf dem PC |
| `devices\le_audio_sets.txt` | LE Audio: die koordinierten Sets der gespeicherten Geräte (nur die Adressen der Mitglieder; beide Ohrhörer eines Paars sind ein Gerät) |
| `devices\device_codecs.json` | Was jedes klassische Gerät bei seiner letzten Verbindung angeboten hat (und ob OPPO-Ohrhörer nach Hi-Res gefragt wurden, ob das Gerät auf LE Audio geprüft wurde und welche Codecs die Einstellung eines Herstellers nicht freigeschaltet hat) |
| `pairing\link_keys.txt` | Link Keys: Mit v1 oder 2.0.x gekoppelte Kopfhörer verbinden sich ohne erneute Kopplung wieder |
| `pairing\le_audio_bonds.tlv`, `pairing\le_audio_csip.txt` | LE Audio: LE-Bonds (mit den dauerhaften CCC-Werten des GATT-Servers) und koordinierte Sets |
| `pairing\windows_le_keys.txt`, `pairing\replaced_windows_keys.json` | Von Windows übernommene LE-Schlüssel, bis ein Stack sie aufnimmt; die Schlüssel von Windows, die **Originaltreiber wiederherstellen** ersetzt hat |
| `adapters\adapter_caps.json` | Was der Stack über jeden Adapter erfahren hat (Unterstützung für LE Audio, Adresse, HCI-Version, sein Name in Windows; unter Linux und macOS auch seine USB-Seriennummer) |
| `adapters\driver\<instance id>.json` | Der vorherige Treiber jedes Adapters, dessen Treiber BlueCaster geändert hat |
| `firmware\` | Firmware-Dateien (`*.bin`, `*.hcd`, `ibt-*`; die von Intel auch in `firmware\intel\`, wie in linux-firmware). Dateien, die frühere Versionen direkt im Einstellungsordner abgelegt haben, werden hierher verschoben |
| `logs\<YYYY-MM-DD>\core.log`, `ui.log`, `driver.log` | Die Protokolle des Kerns, des Fensters und des Treiberhelfers, ein Ordner pro Tag (UTC); nicht maskiert |
| `hci_<date>_<time>.pklg` | HCI-Mitschnitte, die Sie selbst starten (Diagnose). In Diagnosepakete kommen nur maskierte Mitschnitte: ohne Audio, Adressen, Namen, Schlüssel sowie Tastatur- und Mauseingaben |
| `logs\hci\*.pklg` | HCI-Mitschnitte: die des Flugschreibers, die beim Fehlschlagen eines Streams oder beim Abbruch einer Verbindung geschrieben werden (die neuesten 10) |
| `logs\probe\` | Berichte der Chip-Abfrage und der Chip-Skripte (die neuesten 10) |
| `logs\crash\` | Absturzberichte: eine Textdatei pro Absturz, unter Windows zusätzlich ein Minidump (`*.dmp`) (die neuesten 5 pro Programm) |
| `logs\bundles\*.zip` | Diagnosepakete (die neuesten 3) |
| `backup\v1\` | Eine Kopie der Einstellungen von v1, einmalig beim ersten Start von v2 angelegt |
| `backup\v2\` | Eine Kopie der Einstellungen und Kopplungen von 2.0.x, einmalig beim ersten Start von 3.0.0 angelegt |
| `backup\profiles-before-codecs.json` | `profiles.json` im Zustand, bevor die Seite Codecs mehrere Profile eines Geräts zu einem zusammengeführt hat (einmalig geschrieben) |

### Weitere Ordner {#other-folders}

- **Programmordner**: `%LOCALAPPDATA%\BlueCaster\`. Enthält die drei Programme, das Deinstallationsprogramm und `licenses\` (`licenses\README.txt`, `licenses\bluecaster\LICENSE...`, `licenses\third-party\...`).
- **Cache für Firmware-Downloads**: `%TEMP%\bluecaster-cache`.

### Umstieg von früheren Versionen {#upgrading-from-earlier-versions}

- Dateien aus v1 und 2.0.x behalten ihr Format.
- 2.0.x verwendete `%APPDATA%\A2DPWB`. 3.0.0 benennt diesen Ordner beim ersten Start um und sortiert die Dateien in die oben genannten Ordner.

## Build-System {#build-system}

- **Cargo** baut die Programme, CMake ist dafür nicht nötig.
  - Jedes `-sys`-Crate kompiliert in `build.rs` seine C-Bibliothek aus dem Git-Submodul in `extern/` mit MSVC.
  - Nur das Entwicklerwerkzeug `tools/a2dp_decode` wird mit CMake gebaut.
- **TypeScript-Typen** für Werkzeuge von Drittanbietern: `cargo test -p ipc export_bindings` generiert TypeScript-Typen des IPC-Protokolls aus den Rust-Typen nach `crates/platform/ipc/bindings`.
- **Sprachdateien** (`app/lang/*.json`): Das Fenster und das Menü des Kerns im Infobereich verwenden sie beide.
- **Release**: `installer/build-release.ps1` erstellt das Installationsprogramm (Inno Setup, `installer/BlueCaster.iss`), das portable ZIP, das Symbol-ZIP und das Updater-Manifest. Unter macOS erstellt `packaging/macos/build-bundle.sh` das App-Bundle und die `.dmg`-Datei. Unter Linux erstellt `packaging/linux/build-deb.sh` zwei Debian-Pakete: `bluecaster-core` mit dem Kern und seinem Hilfsprogramm sowie `bluecaster` mit dem Fenster. Ein Computer ohne Desktop braucht nur `bluecaster-core`. Siehe [Bauen](building).

## Wichtige Hinweise {#important-considerations}

- **Adapter-Kompatibilität**: Realtek (am besten getestet), CSR, Intel, Broadcom, MediaTek und weitere ([Geprüfte Hardware](hardware)).
  - Realtek-Adapter und Intel-Adapter im Bootloader-Modus benötigen beim Start einen Firmware-Upload.
  - Die Firmware mancher Adapter begrenzt die erreichbare Bitrate.
  - USB-Adapter mit Bluetooth 5.0+ funktionieren mit LDAC im Allgemeinen gut.
- **Zweiter Adapter empfohlen**: Lassen Sie das integrierte Bluetooth bei Windows und verwenden Sie einen eigenen USB-Adapter für BlueCaster.
- **Priorität der automatischen Codec-Auswahl** (nach Klangqualität, Issue #86): LHDC V5 > LDAC > aptX Adaptive > Opus > aptX HD > aptX > aptX LL > AAC > SBC XQ > SBC.
  - FastStream, Opus 05 und SSC werden nur verwendet, wenn sie ausdrücklich gewählt sind.
