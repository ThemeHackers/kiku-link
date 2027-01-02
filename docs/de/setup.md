---
title: Einrichtung
layout: default
parent: Startseite
nav_order: 1
---

# Einrichtung
{: .no_toc }

## Inhalt
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Voraussetzungen {#prerequisites}

- **Windows 10 / 11** (x64 oder ARM64)
- **Ein USB-Bluetooth-Adapter für BlueCaster.** Am besten ein separater Dongle. Ein eingebauter USB-Adapter funktioniert auch, dann hat Windows aber kein eigenes Bluetooth mehr (siehe [Schritt 2](#winusb)).

BlueCaster weist dem Adapter den WinUSB-Treiber selbst zu, Sie brauchen also kein [Zadig](#zadig).

Sie verwenden Linux oder einen Mac? Lesen Sie [Linux](#linux) oder [macOS](#macos). Beide werden bisher nur experimentell unterstützt.

## BlueCaster installieren {#installing-bluecaster}

Jedes [Release](https://github.com/SeiyaFunaokaJP/BlueCaster/releases) gibt es in zwei Varianten mit denselben Dateien.

| | Installationsprogramm | Portabel |
|:--|:--|:--|
| Datei (x64) | `BlueCaster-<version>-win64-setup.exe` | `BlueCaster-<version>-win64-portable.zip` |
| Datei (ARM64) | `BlueCaster-<version>-arm64-setup.exe` | `BlueCaster-<version>-arm64-portable.zip` |
| Starten | Startmenüeintrag **BlueCaster** | An beliebiger Stelle entpacken und `bluecaster.exe` starten |
| Updates | **Einstellungen > Updates > Jetzt aktualisieren** | Die App weist nur auf Updates hin |
| Speicherort der Programme | `%LOCALAPPDATA%\BlueCaster\` | Dort, wo Sie entpacken |

- Das Installationsprogramm braucht keine Administratorrechte und legt ein Deinstallationsprogramm an.
- Die portable Variante braucht `bluecaster.exe`, `bluecaster-core.exe` und `bluecaster-driver.exe` im selben Ordner.
- Beide Varianten speichern Einstellungen, Profile, Link Keys und Firmware in `%APPDATA%\BlueCaster`. Sie können also zwischen ihnen wechseln.

{: .warning }
Bei der Deinstallation wird `%APPDATA%\BlueCaster` gelöscht, es sei denn, Sie schalten **Benutzerdaten löschen** aus.

Umstieg von v1 oder 2.0.x (A2DP Windows Bridge)? Führen Sie das Installationsprogramm über der alten Version aus. Ihre Einstellungen und Kopplungen werden übernommen ([Details](upgrading#from-v1)).

## Schritt 1: Einrichtung beim ersten Start {#first-run}

Stecken Sie den USB-Bluetooth-Adapter ein und starten Sie BlueCaster. Der **Einrichtungsassistent** führt Sie in vier Schritten zur ersten Verbindung.

- Der Assistent öffnet sich, wenn es noch kein Audiogerät gibt oder keinen Adapter mit WinUSB.
- **Später einrichten** überspringt die restlichen Schritte. **Einstellungen > Erweitert > Einrichtung ausführen** öffnet den Assistenten erneut.

### 1. Adapter auswählen {#1-choose-the-adapter}

- Fehlt Ihr Adapter, stecken Sie ihn ein und klicken Sie auf **Aktualisieren**.
- Adapter mit der Markierung **Nicht unterstützt** lassen sich nicht auswählen.

### 2. Treiber und Firmware {#2-driver-and-firmware}

**Diesen Adapter einrichten** ersetzt den Treiber des Adapters durch WinUSB ([Schritt 2](#winusb)) und lädt die Realtek-Firmware herunter, die der Adapter braucht ([Firmware](#firmware)). Windows fragt nach Administratorrechten.

{: .warning }
Geräte, die Windows über diesen Adapter gekoppelt hat, etwa eine Tastatur oder Maus, funktionieren in Windows nicht mehr, solange BlueCaster den Adapter verwendet. **Diesen Adapter einrichten** nennt diese Geräte zuerst, und mit **Abbrechen** bleiben sie funktionsfähig. Geräte mit eigenem USB-Empfänger sind nicht betroffen.

### 3. Audiogeräte finden {#3-find-your-audio-devices}

1. Versetzen Sie das Audiogerät in den Kopplungsmodus. Die Suche startet automatisch.
2. Klicken Sie neben dem Gerät auf **Verbinden**, oder geben Sie seine Adresse ein und klicken Sie auf **Verwenden**.
3. BlueCaster speichert das Gerät mit dem Codec auf Automatisch (dem besten, den das Gerät unterstützt) und verbindet sich.

- **Gerät hinzufügen** trennt das aktuelle Gerät und sucht nach einem weiteren.
- **Kopplungen aus Windows übernehmen** übernimmt Geräte, die Windows über diesen Adapter gekoppelt hat ([Schritt 3](#headphones)).
- **Weiter** funktioniert auch ohne Gerät. Geräte können Sie später unter **Audiogeräte** hinzufügen.

#### Virtuelle Kabel {#virtual-cables}

BlueCaster wählt für ein neues Gerät die Ausgabequelle und das Kabel für das Mikrofon anhand der installierten Kabel ([Details](usage#microphone-cables)).

| Kabel | Empfohlen für | In der Einrichtung |
|:--|:--|:--|
| Hi-Fi Cable | Ton (geringste Verzögerung) | **Herunterladen** öffnet die Seite von VB-Audio |
| VB-CABLE | Das Mikrofon des Kopfhörers | **Installieren** lädt das Paket von VB-Audio herunter (1,3 MB) und installiert es |

- Erscheint die Abfrage nach Administratorrechten für VB-CABLE nicht, starten Sie Windows neu.
- Installieren Sie später ein Kabel, richtet BlueCaster die Geräte neu ein, die es automatisch eingerichtet hat.

{: .note }
Beide Kabel sind Donationware von VB-Audio ([vb-cable.com](https://vb-cable.com/)). BlueCaster enthält VB-CABLE nicht, und Spenden gehen an VB-Audio. Unternehmen und andere Organisationen benötigen eine Lizenz pro Installation ([Lizenzierung](https://vb-audio.com/Services/licensing.htm)).

### 4. Allgemeine Einstellungen {#4-general-settings}

Dieselben Optionen finden Sie in den Einstellungen. Die erste Einrichtung schaltet **Mit Windows starten** und **Im Infobereich starten** ein.

## Schritt 2: WinUSB dem Adapter zuweisen {#winusb}

BlueCaster steuert den Adapter über WinUSB, den in Windows enthaltenen generischen USB-Treiber, direkt an.

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 60
---
flowchart LR
    win["Windows-Treiber<br>Der Adapter funktioniert in Windows"] -->|"Diesen Adapter einrichten"| usb["WinUSB<br>Der Adapter funktioniert in BlueCaster"]
    usb -->|"Originaltreiber wiederherstellen"| win
```

**Diesen Adapter einrichten** im Assistenten erledigt das für Sie. Von Hand geht es auf der Seite **Adapter** mit **Durch WinUSB-Treiber ersetzen**.

Steht in der Treiberzeile **Neu einstecken oder Windows neu starten**, ziehen Sie den Adapter ab und stecken Sie ihn wieder ein (bei einem eingebauten Adapter starten Sie Windows neu). Bis dahin schlägt das Verbinden mit `failed to initialize WinUSB (error 50)` fehl.

{: .warning }
Solange der Adapter WinUSB hat, kann das Windows-Bluetooth ihn nicht verwenden. Überlassen Sie BlueCaster einen eingebauten Adapter, hat der PC **überhaupt kein Windows-Bluetooth mehr** (keine Mäuse, Tastaturen oder anderen Audiogeräte), bis Sie den Treiber wiederherstellen.

### Den Adapter an Windows zurückgeben {#giving-the-adapter-back-to-windows}

**Originaltreiber wiederherstellen** auf der Seite **Adapter** gibt den Adapter an das Windows-Bluetooth zurück.

- Windows verwendet immer nur einen Bluetooth-Adapter gleichzeitig. Ist ein anderer Adapter aktiv, deaktivieren Sie ihn im Geräte-Manager und stecken Sie diesen Adapter ab und wieder ein.
- Kopfhörer, die Windows über diesen Adapter gekoppelt hatte, verbinden sich in Windows ohne erneutes Koppeln. BlueCaster übergibt den neuen Schlüssel an Windows.
- LE-Geräte (LE Audio) müssen Sie in Windows erneut koppeln. Im Entwicklermodus können Sie versuchen, auch LE-Schlüssel zu übergeben ([Erweiterte Funktionen](advanced#developer-debug)).

### Bei der Deinstallation {#when-you-uninstall}

| Option | Wirkung | Standard |
|:--|:--|:--|
| **Den ursprünglichen Bluetooth-Treiber wiederherstellen** | Stellt jeden Adapter wieder her, den BlueCaster auf WinUSB umgestellt hat | Ein |
| **Benutzerdaten löschen** | Löscht Einstellungen, Codecs, Kopplungen und Firmware in `%APPDATA%\BlueCaster` | Ein |
| **VB-CABLE entfernen**, **Hi-Fi Cable entfernen** | Deinstalliert das virtuelle Kabel | Aus, da andere Apps es nutzen können |

- Für Adapter, die mit Zadig eingerichtet wurden, ist **Den ursprünglichen Bluetooth-Treiber wiederherstellen** standardmäßig ausgeschaltet. Schalten Sie die Option ein, wählt Windows den Treiber für diese Adapter.
- Updates und eine stille Deinstallation (`/S`) behalten WinUSB und Ihre Benutzerdaten.

### Stattdessen Zadig verwenden {#zadig}

Ein WinUSB-Treiber von [Zadig](https://zadig.akeo.ie/) funktioniert genauso gut:

1. Wählen Sie in Zadig **Options > List All Devices**.
2. Wählen Sie Ihren USB-Bluetooth-Adapter aus.
3. Wählen Sie **WinUSB** und klicken Sie auf **Replace Driver**.

### Von Hand im Geräte-Manager {#device-manager}

Verwenden Sie den Geräte-Manager (Rechtsklick auf **Start**), wenn der Adapter in der Liste von BlueCaster fehlt oder eine Schaltfläche auf der Seite **Adapter** fehlschlägt. Für beide Aufgaben brauchen Sie Administratorrechte.

**Durch WinUSB-Treiber ersetzen**

1. Suchen Sie den Adapter unter **Bluetooth**. Mit **Ansicht > Geräte nach Verbindung** können Sie ihn leichter vom eingebauten Bluetooth unterscheiden.
2. Rechtsklick auf den Adapter > **Treiber aktualisieren** > **Auf meinem Computer nach Treibern suchen** > **Aus einer Liste verfügbarer Treiber auf meinem Computer auswählen**.
3. Fragt Windows nach einem Gerätetyp, wählen Sie **USB-Geräte**.
4. Deaktivieren Sie **Kompatible Hardware anzeigen**, wählen Sie als Hersteller und als Modell **WinUsb-Gerät**, klicken Sie auf **Weiter** und bestätigen Sie.
5. Starten Sie BlueCaster neu oder öffnen Sie die Seite **Adapter** erneut.

**Den ursprünglichen Treiber wiederherstellen**

1. Rechtsklick auf den Adapter unter **USB-Geräte** > **Gerät deinstallieren**. Stammt der Treiber von Zadig, aktivieren Sie zusätzlich **Versuchen, den Treiber für dieses Gerät zu entfernen**.
2. Ziehen Sie den Adapter ab und stecken Sie ihn wieder ein. Windows installiert seinen eigenen Treiber.
3. Zeigt der Adapter danach ein gelbes Warnzeichen (zum Beispiel Code 31), wählen Sie **Treiber aktualisieren** > **Auf meinem Computer nach Treibern suchen** > **Aus einer Liste verfügbarer Treiber auf meinem Computer auswählen** > **Generischer Bluetooth-Adapter**.

## Schritt 3: Kopfhörer finden {#headphones}

Versetzen Sie die Kopfhörer in den Kopplungsmodus und klicken Sie unter **Audiogeräte** auf **Gerät hinzufügen > Geräte suchen**. Die Suche läuft 30 Sekunden lang. Im Assistenten läuft die Suche, bis ein Gerät verbunden ist.

### Die Adresse von Hand eingeben {#entering-the-address-by-hand}

Findet die Suche die Kopfhörer nicht, geben Sie ihre Bluetooth-Adresse unter **Manuell:** ein und klicken Sie auf **Verwenden**. Jedes übliche Format funktioniert, etwa `AA:BB:CC:DD:EE:FF` oder `AABBCCDDEEFF`.

Die Adresse von Kopfhörern, die mit Windows gekoppelt sind, finden Sie unter **Einstellungen > Bluetooth und Geräte**: Klicken Sie auf das Gerät und dann auf **Eigenschaften**.

### Kopplungen aus Windows übernehmen {#importing-pairings-from-windows}

Kopfhörer, die Windows über diesen Adapter gekoppelt hat, können diese Kopplung behalten.

- **Kopplungen aus Windows übernehmen** im Assistenten listet sie auf. Übernommene Geräte verbinden sich ohne Kopplungsmodus.
- **Trotzdem hinzufügen** koppelt ein solches Gerät erneut als neues Gerät.

Alles Weitere finden Sie unter [Verwendung](usage).

---

## Firmware (Realtek-Adapter) {#firmware}

Adapter mit Realtek-Chip (etwa der TP-Link UB500) brauchen die Firmware von Realtek. CSR-Adapter brauchen keine. Zu anderen Chips siehe [Empfohlene Adapter](#adapters).

{: .note }
Ohne Firmware lässt sich ein Realtek-Adapter trotzdem öffnen und wirkt in Ordnung, aber Verbinden oder Streamen schlägt fehl. Ein Adapter behält geladene Firmware, bis er keinen Strom mehr hat. Das Entfernen der Dateien wirkt daher erst nach einem Neustart oder erneuten Einstecken.

### In der App (geführter Download) {#in-the-app-guided-download}

Die Seite **Adapter** und der Assistent zeigen den Firmwarestatus an. Bei **Firmware nicht gefunden** stehen dort auch die Namen der fehlenden Dateien. **Keine Realtek-Dateien nötig** bedeutet, dass der Chip auf **Nicht Realtek** steht.

**Firmware herunterladen** lädt die Dateien von linux-firmware (kernel.org), prüft sie und speichert sie im Firmware-Ordner. Die Dateien sind nicht Teil von BlueCaster und werden nur heruntergeladen, wenn Sie es veranlassen.

### Manueller Download {#manual-download}

1. **Downloadseite öffnen** öffnet [linux-firmware/rtl_bt](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/rtl_bt). Laden Sie die Firmware- und Config-`.bin`-Dateien für Ihren Chip herunter (etwa `rtl8761bu_fw.bin` und `rtl8761bu_config.bin`).
2. **Firmware-Ordner öffnen** öffnet `%APPDATA%\BlueCaster\firmware`. Legen Sie beide Dateien dort ab.

{: .note }
Diese proprietären Realtek-Dateien stammen aus dem Projekt linux-firmware. Die Bedingungen für die Weitergabe finden Sie in [WHENCE](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/WHENCE).

### RTL8761B mit dem Windows-Treiber von Realtek {#rtl8761b-with-realteks-windows-driver}

Ist der Windows-Treiber von Realtek installiert, braucht ein RTL8761B-Adapter (etwa der TP-Link UB500) keinen Download. BlueCaster verwendet die Firmware des Treibers.

Um stattdessen die Dateien im Firmware-Ordner zu laden, wählen Sie im Firmware-Bereich des Adapters **Eigene Firmware verwenden**. Mit **Firmware des Treibers verwenden** wechseln Sie zurück.

### Andere Hersteller {#other-vendors}

Bei anderen Herstellern zeigt ein Etikett, woher die Firmware kommt:

| Etikett | Hersteller | Hinweise |
|:--|:--|:--|
| **Aus dem Treiber von MediaTek** | MediaTek | Den Windows-Treiber des Herstellers installiert lassen |
| **Aus dem Treiber von Qualcomm** | Qualcomm | Den Windows-Treiber des Herstellers installiert lassen |
| **Aus dem WLAN-Treiber** | Marvell | WLAN eingeschaltet lassen |
| **Aus dem Firmware-Ordner** | Intel | Siehe [Details zu Intel](#intel-details) |
| **Optional** | Broadcom | Siehe [Details zu Broadcom](#broadcom-details) |
| **Nicht nötig** | CSR, Barrot, Actions, Realtek RTL8761C | |

Nach dem Laden steht auf dem Etikett **Geladen** oder **Nicht geladen**.

### Einstellung Bluetooth-Chip {#bluetooth-chip-setting}

Die Liste **Bluetooth-Chip** auf der Seite **Adapter** legt fest, ob BlueCaster Realtek-Firmware hochlädt:

| Auswahl | Bedeutung |
|:--------|:----------|
| **Automatisch** (Standard) | Wählt den Chip für bekannte Realtek-Adapter. Andere Adapter erhalten keine Realtek-Firmware |
| **Nicht Realtek** | Lädt nie Realtek-Firmware hoch |
| **RTL8761BU**, **RTL8822CU**, ... | Für einen Realtek-Adapter, den Automatisch nicht erkennt, etwa ein OEM-Produkt |
| **Custom** | Überträgt `custom_fw.bin` und `custom_config.bin` aus dem Firmware-Ordner statt der chipeigenen Dateien. Nur für Realtek-Adapter, die von Automatisch erkannt werden |

{: .warning }
Wählen Sie für einen Adapter ohne Realtek-Chip weder einen Realtek-Chip noch **Custom**. Der Adapter startet dann möglicherweise nicht.

---

## Empfohlene Adapter {#adapters}

USB-Bluetooth-Adapter ab Bluetooth 5.0 eignen sich am besten für hohe Bitraten wie bei LDAC. [Geprüfte Hardware](hardware) listet die Adapter und Kopfhörer, die Nutzer ausprobiert haben.

| Chipsatz | Beispielprodukte | Firmware | Hinweise |
|:---------|:-----------------|:---------|:---------|
| Realtek | TP-Link UB500, RTL8761BU | Aus dem Treiber von Realtek, oder [herunterladen](#firmware) | Am besten getestet |
| Realtek | RTL8852BD (`0BDA:B853`), RTL8852BT | Aus dem Windows-Treiber von Realtek, oder die im Protokoll genannte Datei | Noch nicht auf der Hardware getestet |
| Realtek | RTL8922A (`0BDA:D922`) | Aus dem Windows-Treiber von Realtek, oder die im Protokoll genannte Datei | Funktioniert, auch mit LE Audio |
| Realtek | RTL8761C-Dongles (ASUS USB-BT540, USB-BT600, Edimax `7392:F611`) | Keine nötig | Funktioniert sofort |
| Realtek | RTL8922D | – | Nicht unterstützt ([beim Hinzufügen helfen](chip-support)) |
| CSR | CSR8510-Dongles | Keine nötig | Funktioniert sofort |
| Barrot | Dongles mit Bluetooth 5.3 / 5.4 / 6.0 (`33FA:0001`, `33FA:0010`, `33FA:0012`) | Keine nötig | Bisher zwei Nutzerberichte |
| Barrot | Dongles mit Bluetooth 6.0 (`33FA:0013`, `33FA:0014`) | Keine nötig | Noch nicht auf der Hardware getestet |
| Marvell | Microsoft Surface Pro / Surface Book (88W8897) | Aus dem WLAN-Treiber: WLAN eingeschaltet lassen | Noch nicht auf der Hardware getestet |
| Actions | ATS2851-Dongles (`10D7:B012`) | Keine nötig | Noch nicht auf der Hardware getestet |
| Broadcom | ASUS BT400 (BCM20702), andere BCM20702 / BCM20703 / BCM43142 | Optionaler Patch ([Details](#broadcom-details)) | Funktioniert ohne den Patch |
| Intel | 7260 / 3160 / 7265 / 3165 / 3168 / 8260 / 8265 / 9260 / 9560 / AX200 / AX201 / AX210 / AX211 | `ibt-*.sfi` + `ibt-*.ddc` ([Details](#intel-details)) | Das Auslesen der Dateien aus dem Intel-Treiber ist noch nicht auf der Hardware getestet |
| MediaTek | MT7925, MT7927, MT7922, MT7921, MT7920, MT7902 (AMD RZ717, RZ738, RZ616, RZ608) | `BT_RAM_CODE_MT*_hdr.bin` aus dem Treiber von MediaTek, oder aus linux-firmware `mediatek/` | MT7927, MT7920 und MT7902 sind noch nicht auf der Hardware getestet |
| MediaTek | MT7663 | Patch-Datei aus dem Treiber von MediaTek, oder die im Protokoll genannte Datei | Noch nicht auf der Hardware getestet |
| Qualcomm | WCN785x (FastConnect 7800) | Aus dem Treiber von Qualcomm, oder aus linux-firmware `qca/` | Funktioniert, auch mit Mikrofon. Bisher ein Bericht |
| Qualcomm | QCA61x4, QCA9377, WCN6855 (FastConnect 6900) | Aus dem Treiber von Qualcomm, oder aus linux-firmware `qca/` | Noch nicht auf der Hardware getestet |
| Qualcomm Atheros | AR3012 und andere AR30xx (ältere Laptops) | Aus dem Treiber von Qualcomm Atheros, oder die im Protokoll genannten Dateien | Noch nicht auf der Hardware getestet |
| MediaTek, Qualcomm | MT7935, MT7630, MT7650, QCA6290 | – | Nicht unterstützt ([beim Hinzufügen helfen](chip-support)) |

Dateien aus linux-firmware oder aus dem Protokoll gehören in den Firmware-Ordner.

### Zwischen mehreren Adaptern wählen {#choosing-between-several-adapters}

Haben Sie im **Einrichtungsassistenten** einen von mehreren Adaptern ausgewählt, verwendet BlueCaster diesen. Andernfalls verwendet BlueCaster den ersten Adapter mit WinUSB, den es findet. Um einen anderen zu verwenden, klicken Sie auf der Seite **Adapter** auf seiner Karte auf **Diesen Adapter verwenden**.

### Details zu Broadcom {#broadcom-details}

- Ist der Windows-Treiber von Broadcom installiert, lädt BlueCaster den Patch aus diesem Treiber hoch. Eine PatchRAM-Datei `.hcd` im Firmware-Ordner hat Vorrang.
- Schlägt der Patch fehl, fordert BlueCaster Sie auf, den Adapter neu einzustecken, und lässt den Patch danach weg.
- Der Treiber-Patch ist noch nicht auf der Hardware getestet.

### Details zu Intel {#intel-details}

- Nach einem Kaltstart braucht der Adapter die Dateien `ibt-*.sfi` und `ibt-*.ddc`, die das Protokoll nennt.
- BlueCaster liest sie aus dem Windows-Treiber von Intel, wenn er installiert ist. Andernfalls legen Sie die Dateien aus linux-firmware `intel/` in den Firmware-Ordner.
- 7260 / 3160 / 7265 / 3165 / 3168 brauchen keine Dateien.

---

## Linux (experimentell) {#linux}

Für Linux gibt es noch kein Release, aber Sie können BlueCaster [aus dem Quellcode bauen](building#linux). BlueCaster wurde unter Linux noch nicht mit echten USB-Adaptern getestet und das Fenster noch nicht auf einem echten Linux-Desktop. Diese Anleitung verwendet `bluecaster-core`, das Befehlszeilenprogramm von BlueCaster.

Unter Linux müssen Sie keinen Treiber installieren. BlueCaster kann einen Adapter auf zwei Arten verwenden und wählt automatisch eine davon:

| | Über den Treiber des Systems | Direkt |
|:--|:--|:--|
| Adapter | Jeder Bluetooth-Adapter, den Linux unterstützt, auch eingebaute | Nur einige USB-Adapter |
| Headset-Mikrofon | Nicht unterstützt | Unterstützt, noch nicht mit Hardware getestet |
| Einrichtung | Ein kleines Hilfsprogramm installieren | Eine udev-Regel installieren |
| Option, um diese Art immer zu verwenden | `--adapter-way system` | `--adapter-way direct` |

Beginnen Sie mit dem Treiber des Systems, denn er funktioniert mit den meisten Adaptern. Haben Sie beides eingerichtet, richtet sich die Wahl nach dem Chip des Adapters:

- **Der Chip braucht keine Firmware:** BlueCaster verwendet den Adapter direkt.
- **Der Chip braucht Firmware:** BlueCaster verwendet den Treiber des Systems, der die Firmware bereits geladen hat. Um mit einem solchen Adapter das Headset-Mikrofon zu nutzen, stellen Sie **Adapter > Adapterzugriff** auf **Direkt** oder fügen Sie `--adapter-way direct` hinzu.

LE Audio wurde bisher mit keiner der beiden Arten an echten Adaptern getestet.

{: .warning }
Solange BlueCaster einen Adapter verwendet, kann das Bluetooth des Systems diesen Adapter nicht nutzen. Tastaturen, Mäuse und andere Geräte, die über diesen Adapter verbunden sind, werden getrennt.

### Debian-Pakete installieren {#linux-package}

Unter Debian und Ubuntu wird BlueCaster mit zwei Paketen installiert, die auch beide Arten auf einmal einrichten. Die manuellen Schritte weiter unten entfallen dann.

- **`bluecaster`:** Das Fenster von BlueCaster.
- **`bluecaster-core`:** Das Programm, das den Ton wiedergibt, und die Einrichtung des Adapters. Das Fenster benötigt dieses Paket.

Fertige Pakete zum Herunterladen gibt es noch nicht, Sie können sie aber selbst bauen:

1. Installieren Sie die [Voraussetzungen zum Bauen](building#linux) und cargo-about:

   ```bash
   cargo install cargo-about --locked
   ```

2. Bauen Sie BlueCaster und danach die Pakete:

   ```bash
   cargo build --release --locked -p bluecaster-core-exe -p bluecaster-hci-open
   cargo build --release --locked -p bluecaster-ui
   sh packaging/linux/build-deb.sh
   ```

3. Installieren Sie die Pakete:

   ```bash
   sudo apt install ./target/dist/bluecaster_*.deb ./target/dist/bluecaster-core_*.deb
   ```

4. War Ihr Adapter bereits angeschlossen, ziehen Sie ihn ab und stecken Sie ihn wieder ein.

Sie können BlueCaster jetzt über das App-Menü öffnen. Für die Befehlszeile starten Sie `bluecaster-core` aus einem beliebigen Ordner.

- **Ohne Desktop:** Installieren Sie nur das Paket `bluecaster-core`. BlueCaster läuft dann im Hintergrund oder über die Befehlszeile.
- **Updates:** Bauen und installieren Sie die neuen Pakete. Ein Skript müssen Sie danach nicht ausführen.
- **Deinstallation:** Führen Sie `sudo apt remove bluecaster bluecaster-core` aus. Ihre Einstellungen und Kopplungen bleiben erhalten.
- **Frühere manuelle Einrichtung:** Entfernen Sie die alten Dateien mit `sudo rm -rf /usr/local/libexec/bluecaster /etc/udev/rules.d/60-bluecaster.rules`.

### BlueCaster bei der Anmeldung starten {#linux-autostart}

Haben Sie die Pakete installiert, kann BlueCaster ab der Anmeldung im Hintergrund laufen. Wählen Sie eine dieser Methoden:

- **Im BlueCaster-Fenster:** Schalten Sie **Einstellungen > Allgemein > Bei der Anmeldung starten** ein. Ist auch **Im Infobereich starten** eingeschaltet, erscheint nur das Symbol im Infobereich. Auf einem Desktop ohne Infobereich öffnet sich stattdessen das Fenster.

- **Mit systemd:** BlueCaster startet auch nach einem Absturz automatisch neu.

  ```bash
  systemctl --user enable --now bluecaster.service
  ```

  Zum Ausschalten führen Sie `systemctl --user disable --now bluecaster.service` aus.

- **Mit dem Autostart Ihres Desktops:** Verwenden Sie diese Methode, wenn Sie das Fenster nicht installiert haben und Ihr System kein systemd hat.

  ```bash
  mkdir -p ~/.config/autostart
  cp /usr/share/doc/bluecaster-core/examples/BlueCaster.desktop ~/.config/autostart/
  ```

  Zum Ausschalten löschen Sie `BlueCaster.desktop` aus diesem Ordner.

Während BlueCaster im Hintergrund läuft, können andere Programme es über seinen [Socket](integration#socket) steuern. Zum Beenden führen Sie `bluecaster-core --quit` aus.

### Den Treiber des Systems verwenden {#linux-system-driver}

1. Bauen Sie BlueCaster und das Hilfsprogramm:

   ```bash
   cargo build --release -p bluecaster-core-exe -p bluecaster-hci-open
   ```

2. Installieren Sie das Hilfsprogramm. Das Skript braucht `setcap` (Paket `libcap2-bin` unter Debian und Ubuntu, `libcap` unter Fedora).

   ```bash
   sudo sh packaging/linux/install-helper.sh
   ```

3. Starten Sie BlueCaster mit der Bluetooth-Adresse Ihrer Kopfhörer:

   ```bash
   target/release/bluecaster-core --cli -d XX:XX:XX:XX:XX:XX
   ```

   Haben Sie auch die udev-Regel installiert und braucht der Chip Ihres Adapters keine Firmware, fügen Sie `--adapter-way system` hinzu.

   Sind Ihre Kopfhörer bereits in den Bluetooth-Einstellungen des Systems gekoppelt, können Sie `-d` weglassen: BlueCaster verbindet sich dann mit dem ersten gekoppelten Audiogerät. `target/release/bluecaster-core -l` listet die gekoppelten Geräte mit ihren Adressen auf. Mit BlueCaster müssen Sie die Kopfhörer trotzdem koppeln. Versetzen Sie sie dafür beim ersten Mal in den Kopplungsmodus.

- **Berechtigung:** Das Hilfsprogramm öffnet den Adapter für BlueCaster. Sie können BlueCaster daher ohne `sudo` ausführen. Jeder Benutzer dieses Computers kann das Hilfsprogramm verwenden.
- **Updates:** Führen Sie das Installationsskript erneut aus, nachdem Sie BlueCaster aktualisiert haben.
- **Adapter in Verwendung:** Meldet BlueCaster, dass der Adapter verwendet wird, schalten Sie Bluetooth in den Systemeinstellungen aus und versuchen Sie es erneut.
- **Bluetooth ausgeschaltet:** Meldet BlueCaster, dass Bluetooth ausgeschaltet ist, schalten Sie den Flugmodus aus oder Bluetooth in den Systemeinstellungen ein, und versuchen Sie es erneut.
- **Den Adapter an das System zurückgeben:** Beenden Sie BlueCaster. Bleibt Bluetooth ausgeschaltet, schalten Sie Bluetooth in den Systemeinstellungen ein.

### Den Adapter direkt verwenden {#linux-direct}

1. Installieren Sie die udev-Regel aus dem Quellcode-Ordner:

   ```bash
   sudo cp packaging/linux/60-bluecaster.rules /etc/udev/rules.d/
   sudo udevadm control --reload
   ```

2. Ziehen Sie den Adapter ab und stecken Sie ihn wieder ein.

- **Den Adapter an das System zurückgeben:** Beenden Sie BlueCaster. Kann das Bluetooth des Systems den Adapter danach immer noch nicht verwenden, ziehen Sie den Adapter ab und stecken Sie ihn wieder ein.
- **Firmware:** BlueCaster sucht zuerst im eigenen Firmware-Ordner, dann in `/lib/firmware`. Komprimierte Dateien (`.zst`, `.xz`) in `/lib/firmware` funktionieren ebenfalls.
- **Realtek-Adapter:** Der Firmware-Loader für Adapter wie den TP-Link UB500 ist neu und noch nicht auf echter Hardware getestet. Siehe [Realtek-Chips unter Linux](chip-support#realtek-chips-on-linux).

### Den Adapter auswählen {#linux-choose-adapter}

Hat Ihr Computer mehrere Adapter, wählen Sie mit `-u` einen aus. Mit `--adapter-way` oder im Fenster unter **Adapter > Adapterzugriff** legen Sie fest, wie BlueCaster den Adapter verwendet. Beide Befehlszeilenoptionen funktionieren mit `--cli` und auch, wenn BlueCaster [im Hintergrund läuft](integration#socket).

| Option | Wirkung |
|:--|:--|
| `-u 0bda:8771` | Verwendet den USB-Adapter mit dieser Hersteller- und Produkt-ID |
| `-u hci0` | Verwendet den Adapter, den das System `hci0` nennt. `ls /sys/class/bluetooth` listet die Namen auf |
| `--adapter-way auto` | Wählt automatisch, wie der Adapter verwendet wird (Standard) |
| `--adapter-way direct` | Verwendet den Adapter immer direkt |
| `--adapter-way system` | Verwendet immer den Treiber des Systems |

Wenn Sie den Adapter abziehen, stecken Sie ihn wieder in denselben USB-Anschluss. BlueCaster findet den Adapter dann wieder, auch wenn sich sein `hci`-Name geändert hat.

### Auswählen, was gesendet wird {#linux-sound}

Um Ton aufzunehmen, braucht BlueCaster [PipeWire](https://pipewire.org) mit dem Sitzungsmanager WirePlumber. Die aktuellen Desktop-Ausgaben von Ubuntu, Fedora und Debian (mit GNOME) verwenden PipeWire standardmäßig. Auf einem System mit PulseAudio wechseln Sie zuerst zu PipeWire.

| Option | Sendet | Ihre Lautsprecher |
|:-------|:-------|:------------------|
| Keine | Den Ton des Standardausgabegeräts | Spielen weiter |
| `-m virtual` | Alles, was Apps auf dem Ausgabegerät **BlueCaster** wiedergeben | Stumm |
| `-m virtual --audio-device <name>` | Den Ton des Ausgabegeräts mit diesem PipeWire-Knotennamen | Stumm, außer Sie wählen das eigene Gerät der Lautsprecher |
| `-m app --app <name>` | Den Ton einer einzelnen App, zum Beispiel `firefox` | Spielen weiter |

- **Um den Ton nur über die Kopfhörer zu hören**, verwenden Sie `-m virtual`. BlueCaster fügt ein Ausgabegerät namens **BlueCaster** hinzu und macht dieses Gerät während des Streamens zum Standard. Endet das Streamen, stellt BlueCaster Ihr vorheriges Standardausgabegerät wieder her.
- **Ohne Option** spielen auch Ihre Lautsprecher weiter. Wenn Sie die Lautsprecher stummschalten, spielen die Kopfhörer weiter.
- Wenn Sie während des Streamens das Standardausgabegerät ändern, wechselt BlueCaster zum neuen Gerät.
- **Lautstärke:** Wenn BlueCaster [im Hintergrund läuft](integration#socket), regelt der Lautstärkeregler Ihrer Lautsprecher auch die Lautstärke der Kopfhörer, und die Lautstärketasten der Kopfhörer bewegen den Regler. Endet das Streamen, erhalten Ihre Lautsprecher ihre vorherige Lautstärke zurück. Mit `--cli` sind die beiden Lautstärken voneinander unabhängig.
- **Lautstärke mit `-m virtual`:** Der Lautstärkeregler des Ausgabegeräts **BlueCaster** ändert den Pegel des Tons, der an die Kopfhörer gesendet wird. Die Lautstärke der Kopfhörer selbst bleibt gleich.
- **Eine App:** `<name>` ist der Name der Programmdatei, zum Beispiel `firefox`. Läuft die App noch nicht, wartet BlueCaster, bis sie startet.
- **Wenn der Ton aussetzt, während Ihr Computer ausgelastet ist**, suchen Sie im Protokoll von BlueCaster nach `normal priority`. Wenn Sie diesen Text finden, installieren Sie das Paket `rtkit` und starten Sie BlueCaster neu.

### Das Mikrofon der Kopfhörer verwenden {#linux-microphone}

Für das Mikrofon der Kopfhörer braucht BlueCaster [direkten Zugriff auf den Adapter](#linux-direct).

Solange Ihre Kopfhörer verbunden sind, hat Ihr System ein Eingabegerät namens **BlueCaster Microphone**. Wählen Sie dieses Gerät in Ihrer App oder in den Soundeinstellungen des Systems als Mikrofon aus. Das Mikrofon der Kopfhörer schaltet sich ein, sobald eine App aufnimmt, und danach wieder aus. Ein virtuelles Kabel brauchen Sie nicht.

Im BlueCaster-Fenster ist das für neue Kopfhörer bereits so eingestellt. Fügen Sie in der Befehlszeile `--headset-mic auto` hinzu:

```bash
target/release/bluecaster-core --cli -d XX:XX:XX:XX:XX:XX --headset-mic auto
```

| Option | Wohin der Ton des Mikrofons geht |
|:-------|:------|
| Keine | An das Eingabegerät **BlueCaster Microphone** |
| `--mic-output <name>` | An das Ausgabegerät mit diesem Namen |
| `--mic-output <file>.wav` | In eine WAV-Datei |

- Soll das Mikrofon während der gesamten Verbindung eingeschaltet bleiben, verwenden Sie `--headset-mic` ohne `auto`.
- Das Mikrofon wurde mit BlueCaster unter Linux noch nicht mit echten Kopfhörern getestet.

### Den Schlüsselbund entsperren {#linux-keyring}

BlueCaster verschlüsselt Ihre gespeicherten Kopplungen. Der Schlüssel dafür liegt im Schlüsselbund Ihres Desktops, zum Beispiel im GNOME-Schlüsselbund oder in KWallet.

- **Wenn Ihr Desktop Sie auffordert, den Schlüsselbund zu entsperren**, geben Sie dessen Passwort ein. Oft ist es das Passwort, mit dem Sie sich anmelden.
- **Wenn Sie den Schlüsselbund nicht innerhalb einer Minute entsperren**, kann BlueCaster gespeicherte Kopplungen nicht lesen und neue nicht speichern. Starten Sie BlueCaster neu, damit die Abfrage wieder erscheint.
- **Wenn Ihr System keinen Schlüsselbund hat**, speichert BlueCaster die Kopplungen unverschlüsselt in `~/.config/bluecaster/pairing`. Nur Ihr Benutzerkonto kann diese Dateien lesen.

### Medientasten, Benachrichtigungen und Ruhezustand {#linux-desktop}

- **Medientasten:** Die Tasten für Wiedergabe, Pause, Stopp und Titelwechsel an Ihren Kopfhörern steuern den Mediaplayer, der gerade spielt, oder den zuletzt verwendeten. Der Player muss die Mediensteuerung Ihres Desktops unterstützen.
- **Titelinformationen:** Kopfhörer mit LE Audio können außerdem Titel, Länge und Position des aktuellen Stücks abrufen.
- **Benachrichtigungen:** Während BlueCaster [im Hintergrund läuft](integration#socket), zeigt Ihr Desktop eine Benachrichtigung an, wenn sich Ihre Kopfhörer verbinden oder ihr Akku schwach ist.
- **Ruhezustand:** Wenn Ihr Computer aus dem Ruhezustand aufwacht, verbindet sich BlueCaster wieder mit Ihren Kopfhörern. Dafür ist systemd oder elogind erforderlich.
- **Infobereich:** Hat Ihr Desktop einen Infobereich, zeigt BlueCaster dort ein Symbol an. Über das Menü des Symbols können Sie ein Gerät verbinden oder trennen und BlueCaster beenden. Unter GNOME ist für solche Symbole eine Erweiterung nötig.

Diese Funktionen wurden noch nicht mit echten Kopfhörern oder auf einem echten Desktop getestet.

## macOS (experimentell) {#macos}

BlueCaster für macOS ist neu und wurde noch nicht mit echten Bluetooth-Adaptern oder Kopfhörern getestet. Für macOS gibt es noch kein Release, Sie können die App aber [aus dem Quellcode bauen](building#macos).

Sie brauchen:

- **macOS 14.6 oder neuer**
- **Einen USB-Bluetooth-Adapter für BlueCaster**

Unter macOS müssen Sie keinen Treiber installieren.

### BlueCaster zum ersten Mal öffnen {#macos-first-start}

macOS blockiert heruntergeladene Kopien von BlueCaster, zum Beispiel Testversionen, weil die App nicht mit einem Apple-Zertifikat signiert ist. So lassen Sie die App zu:

1. Öffnen Sie die `.dmg`-Datei, und ziehen Sie BlueCaster in den Ordner **Programme**.
2. Öffnen Sie BlueCaster, und schließen Sie die Meldung von macOS.
3. Öffnen Sie **Systemeinstellungen > Datenschutz & Sicherheit**, und klicken Sie auf **Dennoch öffnen**.

Unter macOS 14 können Sie auch bei gedrückter Ctrl-Taste auf die App klicken und **Öffnen** wählen.

### Berechtigungen {#macos-permissions}

macOS fragt Sie gegebenenfalls nach folgenden Berechtigungen:

| Berechtigung | Wofür BlueCaster sie braucht |
|:--|:--|
| Aufnahme von Systemaudio | Den Ton Ihres Mac an die Kopfhörer senden |
| Mikrofon | Ton von einem Mikrofon oder einem anderen Audioeingang senden |
| Lokales Netzwerk | Ton mit anderen Computern in Ihrem Netzwerk teilen |
| Schlüsselbund | Ihre gespeicherten Kopplungen schützen |
| Mitteilungen | Melden, wenn ein Gerät verbunden wird oder sein Akku schwach ist |

- **Wenn Sie in den Kopfhörern nichts hören**, prüfen Sie unter **Systemeinstellungen > Datenschutz & Sicherheit**, ob BlueCaster Systemaudio aufnehmen darf.
- **Nach einem Update** fragt macOS erneut nach dem Zugriff auf den Schlüsselbund. Klicken Sie auf **Immer erlauben**. Auch nach Systemaudio und Mikrofon kann macOS erneut fragen.

### Das Mikrofon der Kopfhörer verwenden {#macos-microphone}

BlueCaster kann unter macOS kein eigenes Mikrofon hinzufügen. Damit Ihre Apps das Mikrofon der Kopfhörer verwenden können, brauchen Sie ein virtuelles Audiogerät, das sowohl einen Ausgang als auch einen Eingang hat, zum Beispiel VB-CABLE.

1. Installieren Sie das virtuelle Audiogerät.
2. Öffnen Sie in BlueCaster **Audiogeräte**, und wählen Sie Ihre Kopfhörer aus.
3. Wählen Sie unter **Eingangsquelle** zuerst **Auto** und dann in der Liste das virtuelle Audiogerät.
4. Wählen Sie in Ihrer App dasselbe virtuelle Audiogerät als Mikrofon aus.

- Das Mikrofon der Kopfhörer schaltet sich ein, sobald eine App aufnimmt, und danach wieder aus.
- Solange Ihre Kopfhörer verbunden sind, ist das virtuelle Audiogerät der Standardeingang Ihres Mac. Wenn die Verbindung getrennt wird, stellt BlueCaster den vorherigen Standardeingang wieder her.
- Wählen Sie dasselbe virtuelle Audiogerät weder als Tonausgabe Ihres Mac noch als **Ausgabequelle** in BlueCaster aus. Sonst nehmen Apps möglicherweise auch den wiedergegebenen Ton auf.
- Um den Ton Ihres Mac über die Kopfhörer zu hören, brauchen Sie kein virtuelles Audiogerät.
- Das Mikrofon der Kopfhörer wurde noch nicht auf einem Mac getestet.

### Wenn der Adapter bereits verwendet wird {#macos-adapter}

macOS kann einen USB-Bluetooth-Adapter beim Einstecken für das eigene Bluetooth übernehmen. BlueCaster meldet dann, dass der Adapter bereits verwendet wird. Schalten Sie Bluetooth unter **Systemeinstellungen > Bluetooth** aus, und versuchen Sie es erneut.

{: .warning }
Wenn Sie Bluetooth ausschalten, werden alle Bluetooth-Geräte von Ihrem Mac getrennt, auch Tastaturen und Mäuse.

### Unterschiede zu Windows {#macos-differences}

- **Menüleiste:** Statt eines Symbols im Infobereich hat BlueCaster ein Symbol in der Menüleiste. Das Menü zeigt den Verbindungsstatus und den Akkustand. Über das Menü können Sie außerdem ein Gerät verbinden oder trennen, die Geräuschkontrolle ändern sowie BlueCaster öffnen und beenden.
- **Fenster schließen:** Der Ton läuft weiter, und BlueCaster bleibt im Dock. Um BlueCaster zu beenden, wählen Sie **BlueCaster beenden** oder drücken Sie Cmd+Q.
- **Updates:** BlueCaster weist auf eine neue Version hin, kann sie aber nicht installieren. Laden Sie die neue Version von der Release-Seite herunter. Gibt es dort keine für macOS, [bauen Sie die App selbst](building#macos). Ersetzen Sie anschließend die vorhandene App.
- **Kopfhörertasten:** Um die Wiedergabe mit den Wiedergabe- und Titeltasten der Kopfhörer zu steuern, schalten Sie im Entwicklermodus **Entwickler > Funktionen > Wiedergabe über die Tasten des Audiogeräts steuern** ein. Das wurde noch nicht auf einem Mac getestet.
