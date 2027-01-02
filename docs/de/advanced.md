---
title: Erweiterte Funktionen und Entwicklermodus
layout: default
parent: Startseite
nav_order: 2.3
---

# Erweiterte Funktionen und Entwicklermodus
{: .no_toc }

Werkzeuge, um Geräte zu testen, die Verbindung abzustimmen und zu prüfen, was BlueCaster sendet. Die meisten Nutzer brauchen sie nie.

- Die meisten dieser Werkzeuge erfordern **Einstellungen > Erweitert > Entwicklermodus**.
- Die übrigen sind Werkzeuge für Fortgeschrittene: die Befehlszeile, HCI-Aufzeichnungen und der Peer-Empfängertest.

## Inhalt
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Entwicklermodus {#developer-mode}

**Einstellungen > Erweitert > Entwicklermodus** gilt ohne Neustart. Der Entwicklermodus fügt hinzu:

- die Seiten [Entwickler](#developer) und **Tools**
- den SBC-**Frame-Aufbau** in den Codec-Einstellungen (siehe [Codec-Optionen](#developer-codec-options))
- mehr Details im Protokoll
- die Einstellung **Mikrofon** für LE-Audio-Ohrhörer (siehe [Mikrofon der Ohrhörer](#mic-earbud))

Für Folgendes muss zusätzlich ein eigener Schalter eingeschaltet sein:

- der Codec **Opus (PipeWire)**: **Codec Opus (PipeWire)** unter **Entwickler > Stream > Codec-Einstellungen**
- die Markierung **Dienste** bei **Audiogeräte** und ihre Kopplungsschlüssel: **Dienste anzeigen** und **Kopplungsschlüssel anzeigen** unter **Entwickler > Debug** (siehe [Dienste und Kopplungsschlüssel](#shared-pairing))
- **Chip-Infos lesen** unter **Adapter**: **Chip-Tools und nicht unterstützte Adapter** unter **Tools > Tools auswählen** (siehe [Chip](#developer-chip))

## Entwickler {#developer}

Die Seite **Entwickler** dient zum Testen von Geräten und zur Fehlersuche. Manche ihrer Einstellungen funktionieren nur mit bestimmten Geräten.

Die Seite **Tools** zeigt die Tools, die Sie unter **Tools > Tools auswählen** einschalten.

### Funktionen {#developer-app-settings}

Eine ausgeschaltete Funktion ist ausgeblendet und wird nicht verwendet.

| Einstellung | Funktion | Standard |
|:------------|:---------|:---------|
| **Lautstärkemixer verwenden** | Schaltet die Seite **Lautstärkemixer**, die App-Liste im Flyout und die Stummschaltung der Ausgabe ein (siehe [Lautstärkemixer und Stummschaltung der Ausgabe](#volume-mixer)). Nicht empfohlen: Mit VB-CABLE bleibt der PC zuverlässiger stumm | Aus |
| **Alle Audiogeräte in den Quelllisten anzeigen** | **Ausgabequelle** und **Eingangsquelle** unter **Audiogeräte** bieten jedes Gerät an, auch ungeeignete (siehe [Alle Audiogeräte in den Quelllisten](#every-audio-device)) | Aus |
| **Warnung zu virtuellen Audiogeräten ausblenden** | Entfernt die Warnung, dass ein Kabel von VB-Audio fehlt (siehe [Virtuelle Kabel](usage#virtual-cables)) | Aus |
| **Alphaversionen bei der Updatesuche einbeziehen** | Bietet auch Alphaversionen an: Builds zwischen zwei Betas, etwa mit neuer Chip-Unterstützung, die häufiger erscheinen und weniger getestet sind | In Alpha-Builds an |

Außerdem finden Sie hier **Crossfeed** (siehe [Crossfeed](#crossfeed)) und **Akkustand im Infobereichssymbol anzeigen** (siehe [Infobereich und Flyout](usage#tray)).

Auf einem Mac gibt es hier außerdem **Wiedergabe über die Tasten des Audiogeräts steuern**. Beim Einschalten fragt macOS nach der Berechtigung für Bedienungshilfen. Unter **Systemeinstellungen > Datenschutz & Sicherheit > Bedienungshilfen** können Sie Ihre Auswahl ändern. Die Tasten funktionieren dann wie die Medientasten einer Tastatur. Wenn keine App etwas wiedergibt, öffnet macOS daher möglicherweise die App „Musik“. Eine Stopptaste hat keine Wirkung. Diese Funktion wurde noch nicht auf einem Mac getestet.

### Codec-Einstellungen {#developer-codec-settings}

Auf der Registerkarte **Stream** unter **Codec-Einstellungen**:

- **Codec Opus (PipeWire)**: fügt unter **Codecs** die Karte **Opus (PipeWire)** hinzu (siehe [Opus (PipeWire)](#opus-pipewire)).
- Schalter, um herauszufinden, warum ein Gerät stumm bleibt: RTP-Markerbit, AAC-Konfiguration und Encoder-Optionen.
- Die **Max. Mediapaketgröße** jedes gespeicherten Geräts (siehe [Max. Mediapaketgröße](#max-packet)).
- **Bei automatischer Codec-Wahl die Einstellungen jedes Codecs nutzen**: Bei eingeschalteter automatischer Auswahl öffnet sich das **…** einer Codec-Karte, ohne die automatische Auswahl auszuschalten. Der automatisch gewählte Codec verbindet sich dann mit diesen Einstellungen statt mit den automatischen.
- **Abtastrate und Bittiefe an die PC-Ausgabe anpassen**: Eine Abtastrate oder Bittiefe auf Automatisch folgt statt 48 kHz dem Format des Ausgabegeräts in den Soundeinstellungen von Windows.
  - Von den Raten, die das Gerät für den Codec aufführt, nimmt BlueCaster die des PCs, sonst die nächstgelegene derselben Familie (Vielfache von 44,1 oder 48 kHz), sonst die nächsthöhere.
  - Eine 16-Bit-Ausgabe streamt mit 16 Bit.
- **Maximale Bitrate des Geräts ignorieren**: Jeder Codec läuft mit der Bitrate der gewählten Qualität, auch wenn das Gerät ein niedrigeres Maximum aufführt (die Bitrate von LHDC V5, AAC oder Opus 05 oder den SBC-Bitpool).
  - Die Seite **Codecs** bietet dann jede Qualität und jeden Bitpool an.
  - Oberhalb seines Maximums kann ein Gerät aussetzen oder verstummen.
- **Schnelleres ABR mit höheren Bitraten**: Bei aktivem ABR steigt LHDC V5 über 400 kbps, bis 1000 kbps oder bis zum Maximum des Geräts.
  - Über 400 kbps senkt LHDC V5 die Bitrate bei Verbindungsproblemen um jeweils eine Stufe.
  - LDAC erhöht die Qualität jede Sekunde um eine Stufe statt alle 2 bis 6 Sekunden.
  - Bei schwacher Verbindung gibt es dadurch mehr Aussetzer.
- **A2DP bei Stille pausieren** (Sekunden, leer oder 0 = aus): Meldet Windows so lange Stille, sendet BlueCaster nichts mehr an die Kopfhörer, nimmt aber weiter auf. Sobald wieder Audio läuft, wird auch wieder gesendet.
  - Das funktioniert nur mit einer Windows-Loopback-Quelle und nicht, solange unter **Weitere Kopfhörer** Kopfhörer hinzugefügt sind.
  - Ein Anruf startet die Zeitmessung neu.
  - Nehmen die Kopfhörer die Wiedergabe nicht wieder auf, etwa weil gerade ein Smartphone darauf abspielt, versucht BlueCaster es noch zweimal. Danach bleibt der Stream pausiert. Läuft Audio, folgt nach 5 Sekunden der nächste Versuch.
  - Dauert das Fortsetzen lange, kann Audio verloren gehen, weil der Aufnahmepuffer begrenzt ist.
- **Limit der Sendewarteschlange** (siehe [Limit der Sendewarteschlange](#send-queue-limit)).
- **Erst beim Senden kodieren**: Solange die Verbindung stockt, wartet das Audio unkodiert statt als bereits kodierte Pakete.
  - Mit eingeschaltetem ABR (SBC, SBC XQ, LDAC, LHDC V5 und aptX Adaptive) wird das Audio dann mit der Bitrate gesendet, auf die ABR inzwischen gesenkt hat, nicht mit der vom Beginn des Stockens.
  - Das Stocken selbst wird dadurch nicht kürzer: Nichts wird gesendet, bis der Funk wieder läuft. Nur das Aufholen danach braucht weniger Daten.
  - Audio, das länger als das Limit der Sendewarteschlange wartet, wird so oder so verworfen. Die Diagnose zählt das wartende Audio zur Wartezeit der Sendewarteschlange.

Unter **Codecs** haben die Einstellungen von AAC, LHDC V5, Opus und Opus (PipeWire) auf dem Tab **Entwickler** das Feld **Encoder-Bitrate (kbit/s)**:

- Der Encoder verwendet diese Bitrate statt der Bitrate der gewählten Qualität. Lassen Sie das Feld leer, um wieder die Bitrate der Qualität zu verwenden.
- LHDC V5 akzeptiert jede Bitrate von 64 bis 1000 kbit/s, nicht nur die Stufen, die Android verwendet. Eine Bitrate zwischen zwei Stufen kann zwei Frames statt einem in jedes Paket bringen. Der Kopfhörer empfängt dann nur halb so viele Pakete.
- Die Grenzen des Geräts und die Größe der Medienpakete gelten weiterhin. Das Protokoll zeigt die verwendete Bitrate. Bei LHDC V5 zeigt es auch die Frames pro Paket.
- Eine eingestellte Bitrate schaltet ABR für LHDC V5 aus.
- Manche Kopfhörer verstummen bei Bitraten, die Android nie verwendet.

Alle diese Schalter sind standardmäßig aus und gelten ab dem nächsten Streamstart.

### Hersteller {#developer-vendors}

Auf der Registerkarte **Stream** legen Sie unter **Hersteller** fest, ob BlueCaster die eigenen Protokolle von Ohrhörern verwendet: Huawei für LDAC und niedrige Latenz, OPPO für Hi-Res, vivo für LE Audio, AirPods und viele andere Ohrhörer für Akku, Geräuschkontrolle, Equalizer und Multipoint (siehe [Codecs](usage#codecs)).

- Jeder Hersteller hat **Herstellerprotokoll**:
  - **Automatisch** (Standard): Ohrhörer, die BlueCaster am gemeldeten Hersteller oder am eigenen Bluetooth-Dienst des Herstellers erkennt. Der Name spielt keine Rolle
  - **Immer**: jedes Gerät
  - **Nie**
- OPPO hat außerdem **Bei jeder Verbindung Hi-Res anfordern (verbindet jedes Mal neu)**.
- vivo hat außerdem **Bei jeder Verbindung auf LE Audio prüfen**.

Wenn Sie einen dieser Codecs wählen, ändert BlueCaster auch die Einstellung im Gerät selbst. Das wurde noch nicht mit echten Geräten getestet und funktioniert daher nur im Entwicklermodus:

| Hersteller | Gewählter Codec | Was BlueCaster im Gerät ändert |
|:--|:--|:--|
| Sony | LDAC | Schaltet den Klangqualitätsmodus ein |
| Nothing, CMF | LDAC oder LHDC V5 | Stellt die Hi-Res-Codec-Einstellung auf diesen Codec um |
| Soundcore, Technics, Edifier, UGREEN, Cambridge Audio, Audio-Technica (nur einige Modelle) | LDAC | Schaltet die LDAC-Einstellung ein |
| EarFun | LDAC oder ein aptX-Codec | Stellt die Codec-Einstellung passend um |
| FiiO-Empfänger (BTR-Serie) | LDAC, aptX, aptX HD oder AAC | Trägt den Codec in die Codec-Liste des Empfängers ein, wenn der Empfänger ihn nicht anbietet |
| SoundPEATS, QCY, Moondrop | LDAC | Schaltet die LDAC-Einstellung ein, nur mit **Immer** |

- EarFun: Für Ohrhörer, die sich nicht als EarFun-Geräte melden, wählen Sie **Immer**.
- FiiO: FiiO Control schaltet jeden Codec aus, der in der App nicht angehakt ist. BlueCaster schaltet nie einen Codec aus. Erscheint der Codec trotzdem nicht, stellt BlueCaster die vorherige Codec-Liste wieder her. Geändert werden nur Modelle, die BlueCaster kennt.
- SoundPEATS, QCY und Moondrop: BlueCaster kann diese Ohrhörer nicht am Hersteller erkennen, daher greift **Automatisch** hier nie. Wählen Sie stattdessen für diesen Hersteller **Immer**. BlueCaster ändert dann nur Ohrhörer, die wie die Geräte dieses Herstellers antworten, und lässt andere Geräte unverändert. Bei SoundPEATS-Ohrhörern ändert BlueCaster nichts, solange Multipoint eingeschaltet ist. Für QCY muss LE Audio oder die Hörgeräte-Funktion eingeschaltet sein, weil BlueCaster QCY-Ohrhörer über Bluetooth LE findet.
- SoundPEATS, EarFun, UGREEN, 1MORE, Moondrop, Technics, Shokz, Baseus und Haylou: Mit **Automatisch** kann BlueCaster diese Ohrhörer für die Geräuschkontrolle an ihrem Antwortverhalten erkennen. Wenn die Geräuschkontrolle nicht erscheint, wählen Sie beim Hersteller **Immer**, und verbinden Sie die Ohrhörer dann neu.
- Sony-Ohrhörer über LE Audio: Während der Wiedergabe finden Sie auf der Seite **Audiogeräte** unter **Weitere Einstellungen** die Einstellung **LE Audio-Verbindungsqualität**, die es auch in der Sony-App gibt. Wenn der Ton bei eingeschaltetem Mikrofon abgehackt oder dumpf klingt, wählen Sie **Niedrige Latenz**. Die Ohrhörer speichern die Einstellung und verbinden sich nach einer Änderung neu. Die Einstellung erscheint nur, wenn die Ohrhörer sie anbieten.
- Wenn Sie bei mehreren Herstellern **Immer** wählen, probiert BlueCaster für die Geräuschkontrolle einen Hersteller nach dem anderen aus. Zuerst kommt der Hersteller, den die Ohrhörer selbst melden.
- Änderungen gelten ab dem nächsten Streamstart.
- Ohne Entwicklermodus werden diese Einstellungen nicht verwendet.

### Adapter {#developer-adapters}

Diese Einstellungen finden Sie auf der Registerkarte **Entwickler** der Seite **Adapter**.

- **Modus „Kombiniert“ beim Meiden von WLAN-Kanälen** (siehe [Kombiniert](#afh-blend)).
- **Firmware aus dem Adaptertreiber für Realtek-Chips außer RTL8761B verwenden**.
- **Auch Geräte anzeigen, die keine Bluetooth-Adapter sind**: für einen Adapter, der in der Liste unter **Adapter** fehlt.
- **USB-Abschlussmeldungen auf Threads mit Audiopriorität empfangen**: standardmäßig an. Bei Adaptern mit WinUSB bleibt die Verzögerung niedrig, auch wenn der PC ausgelastet ist. Ausgeschaltet nutzt BlueCaster den Standard-Threadpool von Windows. Die Änderung gilt ab dem nächsten Start des Adapters. Ohne Entwicklermodus ist die Einstellung immer an.
- **MediaTek LE Audio**: Experimente für MediaTek-Adapter.

### Protokollierung {#developer-logging}

- Wie lange Protokolldateien aufbewahrt werden (Standard 7 Tage).
- Die tägliche Größengrenze (Standard 100 MB).
- Eine ausführliche Protokollierung, die eingeschaltet bleibt: ohne Grenze von 24 Stunden oder 1 Stunde und schon ab dem Start des Kerns aktiv.
- Die Zeile zum Zustand des Streams, alle 10 Sekunden.
- **Die ersten Pakete protokollieren**: schreibt Größe, Zeitstempel und erste Bytes jedes Pakets ins Protokoll.
- **Markierung hinzufügen**: schreibt eine nummerierte Zeile ins Protokoll, damit Sie den Zeitpunkt später wiederfinden.

Wird der Entwicklermodus ausgeschaltet, gelten wieder die Standardwerte.

### Peer-Empfängertest {#developer-receiver}

Das Tool streamt an den messenden Empfänger auf einem anderen PC und vergleicht, was gesendet wurde, mit dem, was ankam (siehe [Peer-Empfängertest](#receiver)).

### A2DP-Sink {#developer-sink}

Spielt den Ton eines Smartphones oder eines anderen PCs über diesen PC ab, wie ein Bluetooth-Lautsprecher (siehe [A2DP-Sink](#a2dp-sink)).

### LE-Audio-Sink {#developer-le-sink}

Spielt den Ton eines Smartphones oder PCs mit LE Audio über diesen PC ab (siehe [LE-Audio-Sink](#le-audio-sink)).

### Weitere Kopfhörer {#developer-more-headphones}

Gibt den Stream gleichzeitig auf weiteren Kopfhörern wieder (siehe [Weitere Kopfhörer](#more-headphones)).

### PC-Audioverbindung {#developer-pc-link}

Gibt den Ton anderer PCs über das Heimnetzwerk auf den Kopfhörern dieses PCs wieder. Die PCs werden einmalig mit einem Code gekoppelt (siehe [PC-Audioverbindung](#pc-audio-link)).

### Bitratentest {#developer-rate-test}

Testet den Stream mit mehreren Bitraten und zählt jeweils die verworfenen Pakete (siehe [Bitratentest](#rate-test)).

### TWS {#developer-tws}

Das Tool enthält den **TWS-Matrixmischer**, **Versatz der Ohrhörer** und **Balance der Ohrhörer**.

**Versatz der Ohrhörer** rückt den Klang wieder in die Mitte, wenn die linke und die rechte Seite von True-Wireless-Ohrhörern über LE Audio zeitversetzt spielen.

- Funktioniert während der LE-Audio-Wiedergabe (nicht bei Auracast).
- Bei klassischem Bluetooth schalten Sie zuerst **Matrix verwenden** ein und verbinden Sie das Gerät neu.
- Ziehen Sie den Regler zu der Seite, zu der der Klang wandern soll. Die Tasten ändern den Versatz um 0,1 ms oder einen Codec-Frame (bei klassischem Bluetooth 1 ms). Oft beträgt der Versatz der Ohrhörer eine ganze Zahl von Frames.
- Schalten Sie **Mono** ein, um auf beiden Seiten denselben Ton zu hören. So lässt sich die Mitte leichter finden.
- Korrektur, Balance und **Mono** werden nicht gespeichert. Sie bleiben beim Wechsel des Codecs erhalten und werden zurückgesetzt, wenn Sie andere Ohrhörer verbinden oder zwischen LE Audio und klassischem Bluetooth wechseln. Die Korrektur springt auch dann auf 0 zurück, wenn eine LE-Audio-Verbindung abbricht, weil sich der Versatz dann meist ändert.
- Beim Ändern der Korrektur kann es knacken.
- Wenn Sie **TWS** oder den Entwicklermodus ausschalten, werden Korrektur und Balance zurückgesetzt und **Mono** wird ausgeschaltet.

**Balance der Ohrhörer** macht eine Seite um bis zu 12 dB lauter als die andere. So prüfen Sie, ob ein Ohrhörer leiser spielt. Dazu wird die andere Seite leiser gestellt, damit der Klang nicht verzerrt.

Wenn eine Korrektur den Klang in die Mitte rückt, melden Sie das bitte auf GitHub, mit Ohrhörern, Adapter, Codec und Anzahl der Frames. Diese Meldungen helfen uns, eine automatische Korrektur zu entwickeln.

### Chip {#developer-chip}

- Um dieses Tool zu verwenden, schalten Sie **Chip-Tools und nicht unterstützte Adapter** unter **Tools > Tools auswählen** ein.
- Führt auf einem Adapter mit WinUSB ein Chip-Skript aus: Anfragen an den Chip, eingetippt oder aus einer Datei geladen.
- Das Tool ist für alle gedacht, die Unterstützung für einen Chip hinzufügen (siehe [Unterstützung für Chips hinzufügen](chip-support#chip-scripts)).
- Zeilen, die den Chip verändern können, laufen erst, wenn Sie auf **Ausführen erlauben** klicken.
- Bluetooth hält dafür an und startet bei der nächsten Nutzung neu.
- Die Chip-Tools funktionieren auch unter Linux und macOS, dort ohne WinUSB. Siehe [Linux und macOS](chip-support#linux-macos).

Ist derselbe Schalter eingeschaltet, gibt es unter **Adapter** außerdem:

- **Chip-Infos lesen** bei einem Adapter mit WinUSB: speichert die Antworten des Chips auf einige Lesebefehle in `logs\probe\`, für alle, die Unterstützung für den Chip hinzufügen. Bluetooth hält dafür an und startet bei der nächsten Nutzung neu. **Auf GitHub melden** eröffnet anschließend ein Issue, in dem diese Informationen bereits eingetragen sind.
- WinUSB für einen Adapter, den BlueCaster nicht verwenden kann (siehe [Adapter, die BlueCaster nicht verwenden kann](usage#unsupported-adapters)).

### Debug {#developer-debug}

Experimente, alle standardmäßig aus.

- **Dienste anzeigen** (siehe [Dienste und Kopplungsschlüssel](#shared-pairing)).

Unter **Kopplungsschlüssel und Windows**:

- **Kopplungsschlüssel anzeigen** (siehe [Kopplungsschlüssel](#pairing-keys)).
- **Beim Wiederherstellen des Originaltreibers auch die LE-Schlüssel nach Windows kopieren**: schreibt bei **Originaltreiber wiederherstellen** die LE-Schlüssel von BlueCaster (Long Term Key, EDIV, Rand, Schlüssellänge, Identity Resolving Key) nach Windows.
  - Das gilt nur für Geräte, für die Windows über diesen Adapter bereits LE-Schlüssel hat.
  - Die alten Schlüssel von Windows werden in `pairing\replaced_windows_keys.json` gesichert, nur für Ihren Windows-Benutzer lesbar.
- **Mit Windows vergleichen** (Administratorrechte): zählt für einen Adapter die Geräte, deren Verbindungs- und LE-Schlüssel in BlueCaster und Windows übereinstimmen, sich unterscheiden oder nur auf einer Seite vorhanden sind.
  - Angezeigt und protokolliert werden nur Zahlen, nie eine Adresse oder ein Schlüssel. Das Ergebnis können Sie also bedenkenlos weitergeben.
  - Außerdem listet das Ergebnis Namen, Typen und Größen der Werte auf, die Windows für den Adapter und seine LE-Geräte speichert, nie deren Inhalt.

## Codec-Optionen {#developer-codec-options}

### Frame-Aufbau von SBC {#sbc-frame-setup}

**Frame-Aufbau** in den Einstellungen von SBC und SBC XQ erfordert den Entwicklermodus.

- Stellt Blöcke, Subbänder, Bitzuteilung und bei SBC den Kanalmodus ein.
- Automatisch behält 16 Blöcke, 8 Subbänder, Loudness und Joint Stereo.
- Nimmt das Gerät einen Wert nicht an, verwendet BlueCaster dafür beim Verbinden Automatisch.
- Bei einem Sony-Gerät, das ein Nutzer getestet hat, verzerren 12 Blöcke den Ton und können die Verbindung trennen. Die Ausgabe des Encoders lässt sich korrekt dekodieren, und die anderen Blockzahlen spielen einwandfrei.
- Ihre Auswahl bleibt gespeichert, wird aber nicht verwendet, solange der Entwicklermodus aus ist.

### aptX Adaptive: Quellgesteuert {#aptx-adaptive-source-timed}

Der Schalter **Quellgesteuert** befindet sich in den Einstellungen von aptX Adaptive und aptX Adaptive LL. Er benötigt keinen Entwicklermodus.

- Er ist für Kopfhörer gedacht, die mit aptX Adaptive stumm bleiben, etwa die Bose QC Ultra Headphones.
- BlueCaster versieht jedes Paket mit dem Abspielzeitpunkt nach dem Takt des Bluetooth-Adapters.
- Der Adapter muss diesen Takt melden können. Kann er das nicht, startet der Stream nicht, und das Protokoll nennt den Grund.

### Opus (PipeWire) {#opus-pipewire}

- Die Karte **Opus (PipeWire)** ist der Codec Opus 05 von PipeWire, für PipeWire-Senken. Die Karte erscheint nur, wenn **Entwickler > Stream > Codec-Einstellungen > Codec Opus (PipeWire)** eingeschaltet ist.
- Opus 05 verwendet BlueCaster nur, wenn Sie es wählen, egal wo seine Karte steht. Ist dieser Schalter aus, wird Opus 05 nicht verwendet, auch wenn es gewählt ist.

#### Opus 05 im Detail {#opus-05}

Opus 05 ist der eigene A2DP-Opus-Herstellercodec von PipeWire (Vendor ID 0x000005F1, Codec 0x1005; PipeWire `opus_05`). Nur PipeWire implementiert ihn, der Empfänger muss also ein PC sein, auf dem PipeWire als A2DP-Senke läuft.

- BlueCaster sendet nur Stereomusik (kein 5.1 / 7.1, kein Rückkanal).
- 48 kHz, Frames von 10 ms (20 ms, wenn die Senke nur das unterstützt).
- Derselbe libopus-Encoder und dieselben Bitraten wie bei Opus, begrenzt auf das Limit der Senke.
- Opus 05 besteht den End-to-End-Test gegen eine virtuelle Senke mit den Fähigkeiten von PipeWire, wurde aber noch nicht mit einem echten PipeWire-Empfänger ausprobiert.

| Ubuntu | PipeWire | Dekodiert |
|:--|:--|:--|
| 24.04 LTS | 1.0.5 | Nur Opus 05 |
| 25.10 | 1.4.7 | Opus 05 und das Opus von Android |
| 26.04 LTS | 1.6.2 | Opus 05 und das Opus von Android |

Als A2DP-Senke dekodiert PipeWire Opus 05 seit 0.3.57 und das Opus von Android (`opus_g`) seit 1.2.0. Keiner der beiden Codecs wurde bisher mit BlueCaster getestet.

### SSC {#ssc}

- Die Karte **SSC** ist der Codec von Samsung für Galaxy Buds. SSC steht für Samsung Scalable Codec; Samsung nennt die 24-Bit-Modi Samsung Seamless Codec.
- SSC verwendet BlueCaster nur, wenn Sie es wählen, egal wo seine Karte steht.
- SSC funktioniert mit Galaxy Buds 2 (siehe [Geprüfte Hardware](hardware#headphones)). Andere Galaxy-Buds-Modelle wurden noch nicht getestet.

| Abtastrate | Bittiefe | Bitrate | Mit ABR |
|:--|:--|:--|:--|
| 44,1 kHz | 16 Bit | 192 kbps | herunter auf 128, dann 88 kbps |
| 48 kHz | 16 oder 24 Bit | 192 kbps | herunter auf 128, dann 88 kbps |
| 96 kHz | 24 Bit | 584 kbps | herunter auf 291, dann 152 kbps |

- Auf **Automatisch** läuft SSC mit 48 kHz. Führen die Ohrhörer den 24-Bit-Modus auf, läuft SSC mit 24 Bit.
- Bei 44,1 und 48 kHz läuft SSC mit 128 kbps, wenn die Ohrhörer 192 kbps nicht aufführen.
- **ABR** senkt die Bitrate, wenn die Verbindung überlastet ist, und erhöht sie wieder, sobald sich die Verbindung erholt. Galaxy-Smartphones machen es genauso.
- In der Befehlszeile wählen Sie SSC mit `-c ssc`. Für 96 kHz fügen Sie `--rate 96000` hinzu.
- Den 96-kHz-Modus gibt es nur mit Ohrhörern, die ihn aufführen.
- Galaxy Buds 2 führen 44,1 und 48 kHz mit 16 Bit und 48 kHz mit 24 Bit auf, aber keinen 96-kHz-Modus. SSC läuft mit diesen Ohrhörern deshalb mit 48 kHz, 24 Bit und 192 kbps.
- BlueCaster steht in keiner Verbindung zu Samsung, und Samsung hat die SSC-Unterstützung von BlueCaster nicht zertifiziert.

### Spielmodus (LE Audio) {#game-mode}

- Der **Spielmodus** ist ein Spielcodec mit geringer Latenz, den manche LE-Audio-Headsets und -Ohrhörer zusätzlich zu LC3 unterstützen.
- Damit die Karte **Spielmodus** erscheint, schalten Sie den Entwicklermodus ein und öffnen Sie unter **Codecs** die **Einstellungen für LC3** (Zahnrad auf der Karte **LC3**). Schalten Sie dann auf der Registerkarte **Entwickler** den Spielmodus ein.
- BlueCaster verwendet den Spielmodus nur, wenn Sie ihn wählen. Unterstützen die Kopfhörer den Codec nicht, verwendet BlueCaster stattdessen LC3.
- Der Spielmodus läuft mit 48 kHz. Die Bitrate beträgt 328 kbps bei einem Stereo-Headset oder 138 kbps für jeden Ohrhörer eines Paars.
- Der Klang kann Artefakte haben. Der Spielmodus funktioniert mit den Creative Aurvana Ace 2 (siehe [Geprüfte Hardware](hardware#headphones)).

### OPPO Hi-Res {#oppo-hi-res-again}

**Erneut nach Hi-Res fragen** in den Einstellungen von LHDC V5 vergisst, was das Gerät aufgeführt hat und dass BlueCaster schon gefragt hat. Die nächste Verbindung fragt dann erneut (siehe [OPPO Hi-Res](usage#oppo-hi-res)).

## Optionen für Audiogeräte {#developer-audio-options}

### Crossfeed {#crossfeed}

Ist **Entwickler > Funktionen > Crossfeed** eingeschaltet, hat jedes Gerät unter **Audiogeräte** die Einstellung **Crossfeed** unter **Equalizer**. Kopfhörer klingen dann mehr nach Lautsprechern: Unterhalb der Frequenz der Voreinstellung hört jedes Ohr auch etwas vom anderen Kanal.

- Die Voreinstellungen stammen von bs2b: **Standard** (700 Hz, 4,5 dB), **Chu Moy** (700 Hz, 6 dB) und **Jan Meier** (650 Hz, 9,5 dB).
- **Sehr stark** (1000 Hz, 2 dB) und **Stark** (700 Hz, 3 dB) mischen mehr vom anderen Kanal bei als jede bs2b-Voreinstellung.
- Im Flyout gibt es einen Schalter **Crossfeed** für das verwendete Gerät. Beim Ausschalten bleibt die Voreinstellung erhalten.
- Crossfeed wirkt nur bei Stereo-Streams. Änderungen werden sofort übernommen, auch während der Wiedergabe.

### Mikrofon der Ohrhörer {#mic-earbud}

Im Entwicklermodus haben LE-Audio-Ohrhörer unter **Audiogeräte** im Bereich **Mikrofon anpassen** die Einstellung **Mikrofon**: **Auto**, **Links** oder **Rechts**.

- **Links** oder **Rechts** verwendet das Mikrofon dieses Ohrhörers. Hat er kein Mikrofon oder ist er nicht verbunden, verwendet BlueCaster den anderen.
- Beim Ändern dieser Einstellung wird der Stream neu eingerichtet.
- Mit echten Ohrhörern wurde das noch nicht getestet. Ohne Entwicklermodus verwendet BlueCaster immer **Auto**.

### Windows-Standardgeräte {#developer-default-devices}

Im Entwicklermodus zeigt **Audiogeräte** unter **Eingangsquelle** den Schalter **Bei Verbindung als Windows-Standardeingabe festlegen**. Dieser Schalter macht die Aufnahmeseite des Kabels (*CABLE Output*) zum Windows-Standardmikrofon, solange das Gerät verbunden ist. Außerhalb des Entwicklermodus ist der Schalter immer eingeschaltet.

Der entsprechende Schalter für die Ausgabe erscheint in jedem Modus (siehe [Windows-Standardausgabe während der Verbindung](usage#default-output-while-connected)).

Windows hat keine öffentliche API, um das Standardgerät zu ändern. BlueCaster verwendet die undokumentierte Schnittstelle IPolicyConfig, wie andere Tools zum Umschalten von Audiogeräten auch (Windows 10 und 11).

Der Mikrofonmodus **An** hält das Mikrofon ständig offen. Eine App, die ein Ausgabegerät aufnimmt (etwa die Audioausgabeaufnahme von OBS), kann das Mikrofon dann dort abgreifen. **Auto** kann nicht erkennen, wer einer Soundkarte zuhört. Ohne Entwicklermodus verhält sich ein Gerät auf **An** wie auf **Auto**.

### Außerhalb der Reichweite wieder verbinden {#away-reconnect}

Im Entwicklermodus legen Sie fest, wie oft BlueCaster Kopfhörer außer Reichweite wieder zu verbinden versucht. Die Einstellung finden Sie auf der Registerkarte **Entwickler** unter **Audiogeräte > Alle Audiogeräte**. Außerhalb des Entwicklermodus versucht BlueCaster es etwa 9 Minuten lang, mit der Zeit seltener.

- **Begrenzt**: BlueCaster versucht es so oft wie unter **Versuche** eingestellt, jeweils nach dem **Intervall**.
- **Unbegrenzt**: BlueCaster versucht es jeweils nach dem **Intervall** weiter, solange **Automatisch wieder verbinden** eingeschaltet ist.
- **Aus**: BlueCaster macht nur drei schnelle Versuche. Danach verbinden sich die Kopfhörer wieder, wenn sie selbst eine Verbindung zum PC aufbauen.

Jeder Versuch kann die Kopfhörer von einem Smartphone wegholen, zu dem sie inzwischen gewechselt sind.

### Alle Audiogeräte in den Quelllisten {#every-audio-device}

Ist **Entwickler > Funktionen > Alle Audiogeräte in den Quelllisten anzeigen** eingeschaltet, bieten die Listen **Ausgabequelle** und **Eingangsquelle** jedes Gerät an:

- Ausgaben ohne Aufnahmeseite (Lautsprecher usw.) erscheinen unter **Mithören**, da sie das Mikrofon nur wiedergeben.
- Das 16-Kanal-Kabel von VB-CABLE erscheint als *CABLE Output · CABLE In 16ch*: die gemeinsame Aufnahmeseite, dann sein eigener Name.
- Das Kabel der Ausgabequelle erscheint ausgegraut, mit *(als Ausgabequelle verwendet)* hinter dem Namen.

### Lautstärkemixer und Stummschaltung der Ausgabe {#volume-mixer}

Ist **Entwickler > Funktionen > Lautstärkemixer verwenden** eingeschaltet, kann BlueCaster die Ausgabe des PCs stummschalten und die Lautstärke jeder App einstellen.

- **Bei Verbindung die Windows-Standardausgabe stummschalten** (auf der Seite **Lautstärkemixer**; standardmäßig aus) schaltet dieses Gerät während des Streamings stumm. Endet das Streaming, wird die Stummschaltung aufgehoben.
  - Die Stummschaltung gilt für jede Aufnahmequelle außer dem Testton.
  - Was BlueCaster aufnimmt, ändert sich dadurch nicht.
- Die Stummschalttaste von Windows schaltet dann stattdessen die Kopfhörer stumm: BlueCaster sendet Stille. Ein erneuter Druck setzt die Wiedergabe fort. Das Gerät bleibt stumm.
- Die Lautstärketasten, die in Windows ebenfalls die Stummschaltung aufheben, lassen das Gerät stumm und die Kopfhörer weiterspielen.
- Bei einem LE-Audio-Gerät hält die Stummschalttaste nur das Gerät stumm.
- Ein Gerät, das Sie selbst stummgeschaltet haben, bleibt stumm.
- Ohne Entwicklermodus wird nie stummgeschaltet, unabhängig von dieser Einstellung.
- Die Seite **Lautstärkemixer** und das Flyout stellen die Lautstärke jeder App ein, mit oder ohne Stummschaltung. Sie funktionieren auch bei stummgeschalteter Ausgabe, wenn der Windows-Mixer den Ton womöglich unterbricht.
- Ist die Windows-Standardausgabe ein virtuelles Gerät, kann die Stummschaltung auch den Stream stumm machen. Schalten Sie die Stummschaltung dann aus.

{: .warning }
Beendet sich BlueCaster unerwartet, bleibt das Gerät stumm. Heben Sie die Stummschaltung dann in Windows auf.

## Max. Mediapaketgröße (pro Gerät) {#max-packet}

Die **Max. Mediapaketgröße** legt die Obergrenze für die Audiodaten in jedem Bluetooth-Paket fest, von 679 bis 1679 Bytes.

- Stellen Sie den Wert unter **Entwickler > Stream > Codec-Einstellungen** ein, ein Feld pro gespeichertem Gerät, oder im CLI-Modus mit `--max-packet <bytes>`.
- Zusätzlich gilt immer die eigene Grenze des Audiogeräts (MTU), und BlueCaster verwendet den kleineren der beiden Werte.
- Änderungen gelten ab der nächsten Verbindung.
- Der Wert bleibt gespeichert, wird aber nicht verwendet, solange der Entwicklermodus aus ist. Dann gilt der Standardwert.

**1005 (Standard) wird empfohlen.**

- 1005 passt in ein Bluetooth-Basisbandpaket (3-DH5).
- Größere Werte sparen nur 1-2 % Overhead, und jedes verlorene Paket kostet dann mehr Audio.
- 679 passt in ein 2-DH5-Paket und ist das Minimum, das LDAC annimmt.

## Limit der Sendewarteschlange {#send-queue-limit}

**Entwickler > Stream > Codec-Einstellungen > Limit der Sendewarteschlange** legt fest, wie lange ein Medienpaket in der Sendewarteschlange warten darf, bevor es verworfen wird: 50 bis 2000 ms (leer = 100 ms).

- Bei guter Verbindung ändert das Limit nichts: Kein Paket kommt auch nur in seine Nähe, und die Verzögerung bleibt gleich (siehe [Latenz](usage#latency)).
- Das Limit zählt nur, wenn der Funk stockt. Dann tauscht ein kürzeres Limit eine Lücke im Ton gegen weniger Verzögerung danach.

## Veraltetes Audio und Neustarts des Streams {#stale-audio}

Stockt der Funk, wird verspätetes Audio verworfen, damit die Verzögerung nicht weiter wächst:

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    q{"Paket innerhalb des Limits<br>der Sendewarteschlange (100 ms)<br>an den Adapter übergeben?"}
    q -->|"Ja"| a{"Vom Adapter innerhalb<br>von 100 ms zugestellt?"}
    q -->|"Nein"| drop["Verworfen"]
    a -->|"Ja"| play["Kopfhörer spielen es ab"]
    a -->|"Nein"| drop
    drop -->|"40 % oder mehr des Audios<br>innerhalb von 10 s verloren"| rs["Stream startet neu, sobald die<br>Verbindung 5 s verlustfrei war"]
```

- Verworfen wird nur Audio: Steuernachrichten, AVRCP und Anrufe kommen immer an. Ein Adapter, der verspätete Pakete nicht verwerfen kann, behält jedes Paket.
- Die Umgebungsvariable `BLUECASTER_MEDIA_FLUSH_MS` legt für den Adapter ein anderes Limit fest, bis 1279 ms. `0` schaltet das Verwerfen aus, und das Limit der Sendewarteschlange liegt wieder bei 350 ms (100 ms bei LHDC V5 mit niedriger Latenz).
- Der Stream startet höchstens einmal alle 30 s automatisch neu. `BLUECASTER_RESYNC_LOSS_PCT` legt eine andere Schwelle fest, `0` schaltet den Neustart aus.
- **Verworfene Pakete** unter **Diagnose > Stream** enthält auch die Pakete, die der Adapter verworfen hat.

## Den Medienstream prüfen (bluecaster_decode) {#verify-stream}

Die meisten Kopfhörer können nicht anzeigen, welcher Codec verwendet wird. Mit einer HCI-Aufzeichnung prüfen Sie, was BlueCaster tatsächlich gesendet hat.

### Aufzeichnung erstellen {#hci-capture}

- **Diagnose > HCI-Aufzeichnung starten** / **HCI-Aufzeichnung beenden** zeichnet ein HCI-Paketprotokoll auf: `hci_<date>_<time>.pklg`, direkt im Einstellungsordner.
- Das Protokoll enthält die Codec-Aushandlung und jedes gesendete Medienpaket.
- Im CLI-Modus zeichnet `--hci-capture <file.pklg>` den gesamten Lauf auf.
- Eine Aufzeichnung ist standardmäßig maskiert. Sie enthält kein Audio, keine Bluetooth-Adressen, Gerätenamen oder Kopplungsschlüssel und keine Tastatur- oder Mauseingaben. Paketgrößen und Zeitverhalten bleiben erhalten.
- **Diagnosepaket speichern** enthält auch maskierte Aufzeichnungen.
- Um das Audio für `bluecaster_decode` zu behalten, schalten Sie vor dem Start der Aufzeichnung **Entwickler > Protokollierung > Audio in HCI-Aufzeichnungen behalten** ein. Im CLI-Modus fügen Sie `--hci-capture-keep audio` hinzu.
- **Adressen, Schlüssel und Eingaben in HCI-Aufzeichnungen behalten** behält auch die Gerätenamen. Eine Aufzeichnung, die mit einem der beiden Schalter erstellt wurde, kommt nicht in das Diagnosepaket.
- Starten Sie die Aufzeichnung während einer Verbindung, schreibt BlueCaster zuerst die gemerkten Pakete des Verbindungsaufbaus (L2CAP-Kanalaufbau und AVDTP-Signalisierung, einschließlich der Codec-Aushandlung). So lässt sich die Datei trotzdem auswerten.

{: .warning }
Bei LDAC mit 990 kbps wächst eine Aufzeichnung um etwa 0,5 GB pro Stunde. Zeichnen Sie nur so lange auf wie nötig.

### Aufzeichnung prüfen {#check-capture}

Öffnen Sie die Aufzeichnung in Wireshark oder prüfen Sie sie mit dem Entwicklerwerkzeug `bluecaster_decode` (aus dem Quellcode gebaut, siehe [Bauen](building)):

```
bluecaster_decode "%APPDATA%\BlueCaster\hci_20260925_120000.pklg" -o C:\temp\check
```

Das Werkzeug verfolgt die AVDTP-Signalisierung (SET_CONFIGURATION / RECONFIGURE und ob die Kopfhörer sie akzeptiert haben). Es extrahiert die von BlueCaster gesendeten Medienpakete und prüft sie gegen die ausgehandelte Konfiguration:

| Codec | Was geprüft wird | Ausgabe |
|:------|:-----------------|:--------|
| SBC, SBC XQ, FastStream, AAC, aptX, aptX HD, aptX LL, Opus, Opus 05, SSC | Vollständige Dekodierung mit den Referenzdecodern; Frame-Parameter gegen Konfiguration; Frame-Anzahl im Header der Mediennutzdaten | `<prefix>.<n>.<codec>.wav` zum Anhören |
| LDAC | Nur Frame-Header (Sync-Wort, Abtastrate, Kanalmodus, Frame-Länge), Frame-Anzahl, Bitrate. `bluecaster_decode` enthält keinen LDAC-Decoder | Nur Bericht |
| LHDC V5 | Nur Frame-Header (Frame-Anzahl im Header der Mediennutzdaten, Sequenznummern), Bitrate. `bluecaster_decode` enthält keinen LHDC-V5-Decoder | Nur Bericht |
| aptX Adaptive | Nur sein eigener RTP-Header (Zeitstempel als Sample-Zähler, Latenzmodus) und der Header der Codec-Pakete. Es gibt keinen Open-Source-Decoder | Nur Bericht |

- `bluecaster_decode --le-audio` macht dasselbe für eine LE-Audio-Aufzeichnung (LC3 über CIS).
- Für jeden Stream meldet das Werkzeug außerdem Lücken in den RTP-Sequenznummern, wie schnell der RTP-Zeitstempel fortschreitet, die Bitrate und wie viele ACL-Pakete der Bluetooth-Controller als abgeschlossen gemeldet hat.
- Die letzte Zeile lautet `RESULT: OK` oder `RESULT: PROBLEMS FOUND` (Exitcode 0 oder 1).

{: .note }
Dies zeigt, was BlueCaster gesendet hat und dass es für den ausgehandelten Codec gültig ist. Da eine Senke nur den ausgehandelten Codec dekodieren kann, sind korrektes Audio aus den Kopfhörern und ein fehlerfreier Bericht zusammen ein starker Beleg dafür, dass der Codec tatsächlich verwendet wird.

## Funk-Tab und Kombiniert {#radio-and-blend}

### Der Funk-Tab {#radio-tab}

**Diagnose > Funk** zeichnet die Kanalkarte, die der Adapter für die Verbindung meldet (Read AFH Channel Map). So sehen Sie, wo die Verbindung auf Störungen trifft, auch auf einem PC ohne WLAN.

- Rote Kanäle hat das eigene AFH des Adapters ausgelassen. Bei LHDC V5 mit fest eingestellten 900 oder 1000 kbps auf einem RTL8761BU-Adapter lässt BlueCaster zusätzlich Kanäle aus, auf denen immer wieder Pakete fehlschlagen.
- Ist der Großteil eines WLAN-Kanals rot, nennt die Registerkarte diesen Kanal.
- Graue, umrandete Kanäle meidet der Adapter auf Anweisung von BlueCaster (Automatisch oder Manuell, siehe [WLAN-Kanäle meiden](usage#avoid-wifi)). Die zugehörigen WLAN-Kanäle sind hervorgehoben. Ein WLAN-Kanal ist etwa 22 MHz breit, die Nummern liegen aber nur 5 MHz auseinander. Wer 4 bis 9 meidet, sieht deshalb etwa 2 bis 11 in Grau.

Im Entwicklermodus fordert **Suchen** bei Windows eine neue WLAN-Suche an und zeichnet jedes 2,4-GHz-Netz über das Band, je stärker, desto höher.

- Ab Windows 11 24H2 gilt die Liste als Standortdaten. Windows fragt womöglich nach Standortzugriff und liefert keine Liste, wenn **Desktop-Apps Zugriff auf Ihren Standort gewähren** ausgeschaltet ist.
- Die Suche ändert AFH nicht: Automatisch meidet weiterhin nur den Kanal des PCs selbst (Gründe siehe [WLAN-Kanäle meiden](usage#avoid-wifi)).

Im Entwicklermodus zeigt die Gerätekarte zusätzlich **Gemeldeter Hersteller**: den Hersteller, den die Kopfhörer melden. Das ist oft der Hersteller ihres Bluetooth-Chips statt der Marke. Das Protokoll hält diesen Hersteller bei jeder Verbindung fest. Wenn Sie ihn uns mitteilen, kann BlueCaster mehr Kopfhörer erkennen.

### Kombiniert {#afh-blend}

Ist **Adapter > Entwickler > Modus „Kombiniert“ beim Meiden von WLAN-Kanälen** eingeschaltet, bietet **WLAN-Kanäle meiden** zusätzlich **Kombiniert** mit **Mild**, **Mittel** oder **Streng**. Kombiniert meidet, was Automatisch meidet, und dazu Bluetooth-Kanäle, bei denen zwei Signale auf Störungen hindeuten:

- WLAN-Netze, die innerhalb von 11 MHz zu hören sind, gezählt ab -90 dBm, voll bei -50 dBm.
- Wie oft der Adapter selbst den Kanal in seinen letzten Kanalkarten ausgelassen hat.

| Einstellung | Kanäle, die immer in Gebrauch bleiben (von 79) |
|:------------|:-----------------------------------------------|
| **Mild** | 56 |
| **Mittel** | 48 |
| **Streng** | 40 |

- Je strenger die Einstellung, desto eher wird ein Kanal gemieden und desto weniger Kanäle bleiben immer in Gebrauch.
- Bei Mild und Mittel reicht ein lautes Netz allein nicht aus, wenn der Adapter den Kanal ohne Probleme weiter nutzt.
- Solange Kombiniert aktiv ist, sucht BlueCaster alle 2 Minuten nach WLAN-Netzen. Die Suche braucht wie **Suchen** den Standortzugriff. Ohne ihn entscheidet allein die Kanalkarte des Adapters.
- Ist dieser Schalter oder der Entwicklermodus aus, läuft Kombiniert als Automatisch.
- In `settings.json` und mit `--afh` heißen die Werte `blend-mild`, `blend-medium` und `blend-strong`.

{: .warning }
Kombiniert wurde noch nicht mit echten Adaptern gemessen und kann die Verbindung schlechter machen als Automatisch. Vergleichen Sie es mit dem [Peer-Empfängertest](#receiver), bevor Sie es beibehalten.

## Peer-Empfängertest (bluecaster-sink) {#receiver}

Die Verbindungsqualität zeigt, was BlueCaster sendet. Um zu sehen, was tatsächlich ankommt, führen Sie `bluecaster-sink` auf einem zweiten PC mit Linux aus.

- Der Empfänger steuert den gewöhnlichen Bluetooth-Adapter dieses PCs direkt an. Ein eingebauter Adapter genügt.
- Er arbeitet als A2DP-Senke für alle Codecs, einschließlich LDAC.
- Er misst jedes ankommende Medienpaket und stellt die Statistik über das Netzwerk bereit.

### Über die Befehlszeile {#receiver-cli}

1. Führen Sie auf dem Linux-PC aus:

   ```bash
   git clone --depth 1 https://github.com/SeiyaFunaokaJP/BlueCaster
   cd BlueCaster/tools/bluecaster-sink
   sh setup.sh             # einmalig: installiert, was fehlt, und baut den Empfänger (Ubuntu / Debian)
   sudo ./bluecaster-sink  # Empfänger starten (root: er übernimmt den Bluetooth-Adapter)
   ```

2. Beenden Sie auf dem Windows-PC BlueCaster (Infobereich > **Beenden**) und führen Sie aus:

   ```bash
   bluecaster-core.exe --cli --remote-sink auto -c ldac --test-tone
   ```

- `--remote-sink auto` findet den Empfänger im lokalen Netzwerk und streamt an dessen Bluetooth-Adapter, sofern `-d` kein anderes Gerät angibt.
- `--remote-sink <host[:port]>` gibt den Empfänger direkt an, statt ihn zu suchen.
- Ohne `--test-tone` sendet der Test das Systemaudio.
- Die Statistik des Empfängers erscheint alle 5 Sekunden und am Ende:
  - Bitrate
  - verlorene und verspätete Pakete (RTP-Sequenznummern)
  - Jitter und Lücken
  - Aussetzer und Sprünge eines simulierten Wiedergabepuffers
  - Stream- / Dekodierfehler
  - der RSSI beim Empfänger, relativ zu dessen Golden Receive Range: 0 = gut, negativ = zu schwach

### Im Fenster {#receiver-window}

Sie müssen vorher nichts beenden: Das Fenster verwendet das laufende BlueCaster.

1. Öffnen Sie **Tools > Tools auswählen** und schalten Sie **Peer-Empfängertest** ein. Öffnen Sie dann **Tools > Peer-Empfängertest**.
2. Lassen Sie **Empfänger** leer, um den Empfänger im lokalen Netzwerk zu finden, oder geben Sie seine Adresse ein. **Verbinden** verbindet sich mit seiner Statistik.
3. Wählen Sie den Codec, seine Einstellungen und die Quelle (**Testton** oder **Systemaudio**). Stellen Sie bei Bedarf die L2CAP-MTU und den Wiedergabepuffer ein, die der Empfänger anbietet.
4. Klicken Sie auf **Start**. Der Test prüft jeden Schritt und zeigt, was dieser PC gesendet hat, neben dem, was der Empfänger gezählt hat.

### Ergebnisse lesen {#receiver-results}

- Beide Seiten zählen die Pakete eines Streams ab seinem ersten Paket, sodass sich gesendete und empfangene Pakete vergleichen lassen: Die Zahlen sollten übereinstimmen.
- Bluetooth überträgt verlorene Funkpakete innerhalb der Controller erneut. Der Adapter verwirft Audio, das er nicht innerhalb von 100 ms zustellen konnte (siehe [Veraltetes Audio und Neustarts des Streams](#stale-audio)).
- Eine schlechte Funkverbindung zeigt sich daher beim Empfänger als Lücken, Jitter und Aussetzer und auf der Sendeseite als verworfene Pakete.
- Keine der beiden Seiten sieht, wie oft die Controller neu übertragen.
- Als aufgegebene Übertragungen zählen nur Pakete, deren Zustellung der Adapter aufgegeben hat. Auch Audio, das er nach 100 ms verworfen hat, kann mitzählen. Bei guter Verbindung bleibt der Wert bei 0.

Hinweise:

- Solange das Werkzeug läuft, steht der Adapter des Empfängers dem eigenen Bluetooth-Stack dieses PCs nicht zur Verfügung.
- Die Suche verwendet einen UDP-Broadcast auf Port 51201, daher müssen beide PCs im selben Netzwerksegment sein. Sonst geben Sie die Adresse ein.
- Alle Optionen und das Statistikprotokoll finden Sie in `tools/bluecaster-sink/README.md`.

## A2DP-Sink {#a2dp-sink}

Ein Smartphone oder ein anderer PC streamt an BlueCaster, und der Ton kommt aus dem Ausgabegerät Ihrer Wahl.

- Öffnen Sie **Tools > Tools auswählen** und schalten Sie **A2DP-Sink** ein. Schalten Sie dann unter **Tools > A2DP-Sink** die Option **Audio empfangen** ein.
- 3 Minuten lang finden andere Geräte den PC als Audioempfänger. Koppeln und verbinden Sie ihn vom Smartphone aus. Ein bereits gekoppeltes Gerät kann sich auch später verbinden, solange das Tool an ist.
- Das Ausgabegerät wählen Sie im Tool. Ohne Auswahl wird das Standardausgabegerät verwendet.
- Die Lautstärke des Smartphones bestimmt die Wiedergabelautstärke (AVRCP Absolute Volume).
- Unterstützt werden SBC (auch SBC XQ), AAC, aptX, aptX HD, aptX LL, FastStream, Opus, Opus 05, SSC, LDAC und LHDC V5. Für aptX Adaptive hat BlueCaster keinen Decoder und bietet diesen Codec deshalb nicht an.
- Unter **Erlaubte Codecs** legen Sie fest, welche Codecs das Smartphone wählen kann. Ändern lässt sich die Auswahl nur, solange **Audio empfangen** aus ist. SBC ist immer erlaubt. Googles Opus ist standardmäßig aus: Ein Pixel wechselte bei jedem Wiedergabestart zwischen Opus und aptX HD, und es kam kein Ton.
- Ein Stream an Kopfhörer läuft weiter, während das Tool empfängt. Beide teilen sich die Funkzeit eines Adapters. Bei Codecs mit hoher Bitrate auf beiden Seiten kann einer der Streams stocken. Dann hilft eine niedrigere Qualität für die Kopfhörer oder ein [zweiter Adapter](#a2dp-sink-second-adapter).
- Wenn Sie das Tool ausschalten, wird das Gerät getrennt und der PC ist nicht mehr sichtbar. Auch ein Neustart von BlueCaster oder Bluetooth schaltet das Tool aus.
- Der Takt des Smartphones stimmt nie genau mit dem des PCs überein. BlueCaster spielt deshalb minimal schneller oder langsamer ab und hält so den Puffer konstant, ohne Samples zu verwerfen oder zu wiederholen. **Taktkorrektur** zeigt die Abweichung in ppm.
- Solange das Tool an ist, zeigt **Diagnose > Empfang** Diagramme der letzten Minute. Knackser und Taktabweichungen sehen Sie so in dem Moment, in dem sie auftreten. Auch die Verbindung zum Smartphone wird dargestellt: Signalstärke (RSSI), Kanalwechsel (AFH) und die Funkzeit des empfangenen Streams. Die Funkzeit wird aus den ankommenden Paketen geschätzt und enthält daher keine Wiederholungen.
- **Diagnose > Funk** zeigt die Verbindung zum Smartphone in einer eigenen Karte **Empfang**. Nutzt das Tool den Adapter der Kopfhörer, steht unter **Gesamt inkl. Empfang** die Funkzeit beider Streams zusammen. Ab etwa 80 % kann einer der Streams stocken.

Auf der Befehlszeile: `bluecaster-core.exe --cli --a2dp-sink`, auf Wunsch mit `--sink-output <Datei>.wav` oder neben einem Stream (`-d <Adresse>`). `--sink-codecs sbc,aac,aptxhd,opus` legt die erlaubten Codecs fest.

{: .warning }
Solange das Tool an ist, kann sich jedes Gerät in der Nähe ohne Bestätigung mit dem PC koppeln. Schalten Sie es nach Gebrauch aus.

### Empfangenes Audio weitersenden {#a2dp-sink-relay}

Das empfangene Audio kann als Quelle für einen Stream an Kopfhörer oder für eine Auracast-Übertragung dienen. Das klappt auch mit einem Smartphone ohne LE Audio.

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart LR
    phone["Smartphone oder<br>anderer PC"] -->|"Bluetooth"| bc["BlueCaster:<br>dekodiert, puffert etwa 80 ms,<br>kodiert neu"]
    bc -->|"Bluetooth"| hp["Kopfhörer"]
    bc -->|"Auracast"| au["Hörer der<br>Übertragung"]
```

- Wählen Sie unter **Audiogeräte** als Quelle des Geräts **Über Bluetooth empfangen**. Bei einer Übertragung wählen Sie diese Quelle auf der Registerkarte **Auracast**.
- Das Audio geht direkt an den Stream, ohne Umweg über ein Windows-Gerät. Solange ein Stream es verwendet, gibt der PC es nicht selbst aus.
- Wird nichts empfangen, sendet der Stream Stille und läuft weiter.
- Unterscheiden sich die Abtastraten von Smartphone und Stream, rechnet BlueCaster um. BlueCaster folgt außerdem dem Takt des Smartphones, sodass der Puffer bei etwa 80 ms bleibt.
- Die Verzögerungen addieren sich: die Verbindung zum Smartphone, der Puffer und die Verzögerung der Kopfhörer oder der Übertragung.
- Ohne Entwicklermodus erhält ein Gerät mit dieser Quelle stattdessen den Ton, den Windows wiedergibt.
- Das geht auch, wenn das Tool auf einem [zweiten Adapter](#a2dp-sink-second-adapter) empfängt. Empfang und Senden nutzen dann jeweils ein eigenes Funkmodul.

Auf der Befehlszeile: Ergänzen Sie `-m bluetooth` bei `--a2dp-sink -d <Adresse>` oder bei `--a2dp-sink --auracast <Name>`.

### Empfang mit einem zweiten Adapter {#a2dp-sink-second-adapter}

Mit einem zweiten USB-Adapter für den Empfang nutzen Empfang und Kopfhörer-Stream jeweils ein eigenes Funkmodul. Der zweite Adapter muss WinUSB verwenden.

- Wählen Sie den Adapter unter **Adapter für den Empfang**. Standard ist **Derselbe wie für die Kopfhörer**. Solange nur ein Adapter WinUSB verwendet, lässt sich die Auswahl nicht ändern.
- Der zweite Adapter läuft in einem eigenen Prozess, solange das Tool an ist. Bis Sie das Tool ausschalten, verwendet BlueCaster diesen Adapter für nichts anderes.
- Das Smartphone wird mit dem zweiten Adapter separat gekoppelt. Diese Kopplungen liegen in `sink-adapter\pairing\`, getrennt von denen Ihrer Kopfhörer.
- Der Prozess endet, wenn Sie das Tool ausschalten oder BlueCaster beenden. Bricht er unerwartet ab, schaltet sich das Tool aus, und die Kopfhörer spielen weiter.
- **Diagnose > Empfang** zeigt die Verbindung und die Funkzeit des zweiten Adapters. Diese Funkzeit zählt nicht zum Adapter der Kopfhörer.
- Zwei Adapter direkt nebeneinander teilen sich trotzdem das 2,4-GHz-Band. Mit einem USB-Verlängerungskabel schaffen Sie Abstand.
- Mit zwei echten Adaptern wurde das noch nicht getestet.

Auf der Befehlszeile: Ergänzen Sie `--sink-adapter <Instanz-ID>` bei `--a2dp-sink`. Es ist dieselbe Instanz-ID wie bei `-u`.

## LE-Audio-Sink {#le-audio-sink}

Ein Smartphone oder ein anderer PC streamt über LE Audio an BlueCaster, und der Ton kommt aus dem Ausgabegerät Ihrer Wahl.

- Der Adapter muss LE Audio unterstützen (siehe [LE Audio](usage#le-audio)). Solange unter **Tools > Peripheriegeräte** die Freigabe an Windows eingerichtet ist, funktioniert das Tool nicht.
- Öffnen Sie **Tools > Tools auswählen** und schalten Sie **LE-Audio-Sink** ein. Schalten Sie dann unter **Tools > LE-Audio-Sink** die Option **Audio empfangen** ein.
- Koppeln Sie das Smartphone mit **BlueCaster**. Der PC ist sichtbar, solange das Tool an ist.
- Der Codec ist LC3 mit bis zu 48 kHz in Stereo. Das Mikrofon des PCs kann das Smartphone nicht nutzen.
- Pro Adapter kann entweder dieses Tool oder der [A2DP-Sink](#a2dp-sink) an sein: Schalten Sie eines ein, geht das andere aus. Ein A2DP-Sink auf einem [zweiten Adapter](#a2dp-sink-second-adapter) bleibt an.
- Solange das Tool an ist, können sich Geräte nicht über klassisches Bluetooth mit dem PC verbinden. Verbinden Sie Ihre Kopfhörer stattdessen in BlueCaster.
- Wenn Sie das Tool ausschalten, wird das Smartphone getrennt.

Auf der Befehlszeile: `bluecaster-core.exe --cli --le-audio-sink`, auf Wunsch mit `--sink-output <Datei>.wav`.

{: .warning }
Solange das Tool an ist, kann sich jedes Gerät in der Nähe ohne Bestätigung mit dem PC koppeln. Schalten Sie es nach Gebrauch aus.

## Weitere Kopfhörer {#more-headphones}

Der Windows-Ton läuft gleichzeitig auf bis zu 3 weiteren Kopfhörern, zusätzlich zu den Kopfhörern des Streams (nur A2DP).

- Öffnen Sie **Tools > Tools auswählen** und schalten Sie **Weitere Kopfhörer** ein. Klicken Sie dann unter **Tools > Weitere Kopfhörer** neben den gewünschten gespeicherten Kopfhörern auf **Hinzufügen**.
- Hinzugefügte Kopfhörer verbinden sich, sobald ein Stream läuft. Nach dem Ausschalten oder außer Reichweite verbinden sie sich automatisch wieder. **Entfernen** trennt sie.
- **Codec.** Alle hinzugefügten Kopfhörer verwenden ihren eigenen Codec. Ein Codec-Wechsel verbindet die Kopfhörer neu.
  - Mit **Automatisch** wählt BlueCaster einen Codec mit mäßiger Bitrate, damit alle Streams auf einen Adapter passen. Das ist der Codec des Streams, sofern es AAC, aptX Adaptive, aptX oder SBC ist und die Kopfhörer ihn unterstützen. Andernfalls ist es der erste unterstützte Codec aus dieser Liste.
  - Bei automatischer Wahl läuft AAC mit 192 kbps und SBC mit Bitpool 35. aptX Adaptive beginnt mit ABR bei der mittleren Bitrate. aptX HD, LDAC, LHDC V5, SBC XQ und Opus werden für hinzugefügte Kopfhörer nie automatisch gewählt.
  - Sie können jeden Codec wählen, den die Kopfhörer unterstützen. BlueCaster verwendet ihn dann unverändert.
- Verlieren Kopfhörer mit automatischer Wahl anhaltend Audio (mindestens 2 % der Pakete, 15 Sekunden lang), verbindet BlueCaster sie einmal mit niedrigerer Bitrate neu: AAC mit 128 kbps oder SBC mit Bitpool 29. Dabei bleibt es, bis der Stream endet oder Sie einen anderen Codec wählen.
- Hinzugefügte Kopfhörer verwenden die Abtastrate des Streams, wenn ihr Codec sie unterstützt, bei automatischer Wahl bis 48 kHz. Andernfalls rechnet BlueCaster das Audio um.
- Sendewarteschlange, ABR und das Verwerfen veralteten Audios arbeiten für alle hinzugefügten Kopfhörer getrennt (siehe [Veraltetes Audio](#stale-audio)). Die Einstellungen des Streams (EQ, Crossfeed, L/R-Tausch, Lautstärkesynchronisierung) gelten außer bei einem TWS-Paar nur für die Kopfhörer des Streams. Hinzugefügte Kopfhörer behalten ihre eigene Lautstärke.
- **Zeitabgleich.** Kopfhörer geben ein Paket erst kurz nach dem Eintreffen wieder, und viele melden diese Verzögerung (**Gerätelatenz (gemeldet)** in der Diagnose). Kopfhörern mit kürzerer Verzögerung schickt BlueCaster das Audio später. Stimmen die Angaben, spielen alle gleichzeitig. Das Tool zeigt die zusätzliche Verzögerung als **Sync-Verzögerung**. Melden Kopfhörer einen falschen Wert, lassen Sie sie mit **Versatz** früher oder später spielen.
- Haben hinzugefügte Kopfhörer eine längere Verzögerung als die des Streams, verzögert BlueCaster die Kopfhörer des Streams entsprechend. Ihr Ton setzt dabei einmal kurz aus.
- **Funkzeit.** Ein Adapter überträgt alle Streams. Klassisches Bluetooth schafft bei guter Verbindung etwa 1 bis 1,4 Mbit/s Audio, bei Störungen weniger.
  - Drei oder vier Streams mit 200 bis 380 kbps sollten passen. Codecs mit hoher Bitrate (LDAC, LHDC V5, aptX HD) auf zwei oder mehr Kopfhörern passen möglicherweise nicht.
  - Kommt ein Stream nicht mit, verwirft er altes Audio. Unterstützt sein Codec ABR, senkt ABR die Bitrate. Bei hinzugefügten Kopfhörern ist ABR immer an.
  - Der Codec des Streams selbst ändert sich durch weitere Kopfhörer nicht. Hat er eine hohe Bitrate, wählen Sie auf seiner Codec-Karte eine niedrigere.
- Unter **Kanäle** legen Sie fest, was die einzelnen Kopfhörer wiedergeben: **Stereo**, **Links**, **Rechts** oder **Mono**. So kann zum Beispiel jeder von zwei Lautsprechern eine Seite übernehmen.
- **Als TWS hinzufügen** verbindet die Kopfhörer des Streams und die hinzugefügten zu einem Stereopaar (**TWS-Paar**). Die Kopfhörer des Streams spielen links, die hinzugefügten rechts. Es ist nur ein Paar gleichzeitig möglich.
  - EQ, Crossfeed und L/R-Tausch des Streams gelten für beide Seiten. Die hinzugefügte Seite verwendet den Codec des Streams, wenn die Kopfhörer ihn unterstützen.
  - **Versatz im Paar** gleicht einen Zeitversatz zwischen den Seiten aus. Mit **Lautstärke gemeinsam** ändern sich beide Lautstärken zusammen.
  - Solange ein Paar hinzugefügt ist, startet der Headset-Modus nicht.
- Kopfhörer mit verschiedenen Codecs können trotz korrekter Angaben leicht versetzt spielen. Am besten passen sie meist zusammen, wenn alle denselben Codec verwenden.
- Das Tool A2DP-Sink kann gleichzeitig laufen. Ein Smartphone, das sich mit dem PC verbindet, landet beim A2DP-Sink. Kopfhörer, die BlueCaster verbindet, erhalten den Stream.
- Mit LE-Audio-Streams funktioniert das nicht. Der Headset-Modus (die Sprachverbindung) pausiert die hinzugefügten Kopfhörer zusammen mit dem Stream.

Auf der Befehlszeile: `bluecaster-core.exe --cli -d <Adresse> --also <Adresse>[,<Adresse>]`, dazu `--also-at`, `--also-for`, `--also-offset`, `--also-codec` und `--also-codec-at` (siehe `--help`).

## PC-Audioverbindung {#pc-audio-link}

Hören Sie andere PCs über die Kopfhörer, die mit diesem PC verbunden sind. Apps auf diesen PCs können auch das Mikrofon der Kopfhörer nutzen.

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart LR
    send["Sendende PCs<br>(bis zu 4)"] -->|"Audio über das<br>Heimnetzwerk"| recv["Empfangender PC"]
    recv -->|"Bluetooth"| hp["Kopfhörer"]
    hp -.->|"Mikrofon"| recv
    recv -.->|"Mikrofon"| send
```

Koppeln Sie die PCs einmalig mit einem Code, wie ein Bluetooth-Gerät:

1. Schalten Sie auf jedem PC **Einstellungen > Erweitert > Entwicklermodus** ein. Öffnen Sie dann **Tools > Tools auswählen** und schalten Sie **PC-Audioverbindung** ein.
2. Wählen Sie auf dem PC mit den Kopfhörern unter **Tools > PC-Audioverbindung** die Option **Audio anderer PCs wiedergeben**. Lassen Sie BlueCaster in der Windows-Firewall zu, wenn Windows danach fragt.
3. Klicken Sie auf diesem PC unter **Gekoppelte PCs** auf **Neuen PC zulassen**. Ein 6-stelliger Code erscheint, der 2 Minuten lang gilt.
4. Wählen Sie auf dem sendenden PC **Audio dieses PCs senden** und klicken Sie unter **Empfangende PCs im Netzwerk** auf **Suchen**.
5. Klicken Sie neben dem empfangenden PC auf **Koppeln**, geben Sie den Code ein und klicken Sie erneut auf **Koppeln**. Sobald Audio übertragen wird, zeigt das Tool **Mit dem empfangenden PC verbunden** an.

Mehr zur Kopplung:

- Nach 3 falschen Codes oder 2 Minuten endet die Kopplung. Mit **Neuen PC zulassen** erhalten Sie einen neuen Code.
- Der Code erscheint nur in dem Fenster, in dem Sie auf **Neuen PC zulassen** geklickt haben. Haben Sie dieses Fenster geschlossen, klicken Sie auf **Neuen Code anzeigen**. Der alte Code gilt dann nicht mehr.
- Beide PCs merken sich die Kopplung. **Entfernen** unter **Gekoppelte PCs** löscht sie nur auf dem PC, auf dem Sie klicken. Um zwei PCs vollständig zu entkoppeln, klicken Sie auf beiden auf **Entfernen**.
- Ein PC, der mit mehreren empfangenden PCs gekoppelt ist, sendet an den unter **Senden an** gewählten.
- Das Audio zwischen gekoppelten PCs ist verschlüsselt. Ein nicht gekoppelter PC kann weder Audio senden noch das Mikrofon hören.
- Solange auf einem PC **Audio anderer PCs wiedergeben** gewählt ist, sehen andere PCs im lokalen Netzwerk bei der Suche seinen Namen.

Manche Netzwerke blockieren die Suche zwischen PCs. Fehlt der empfangende PC in der Liste, geben Sie seine IP-Adresse oder seinen Namen unter **Adresse des empfangenden PCs** ein und klicken Sie erneut auf **Suchen**. Der sendende PC verbindet sich dann immer mit dieser Adresse.

Alle PCs verwenden Port 51210, sofern Sie **Port** nicht ändern. Stellen Sie auf allen PCs denselben Port ein.

**Wiedergabe.**

- Auf dem empfangenden PC läuft der Ton der anderen PCs über die Windows-Standardausgabe und mischt sich mit dem eigenen Ton. Mit der üblichen Ausgabequelle ist beides auf den Kopfhörern zu hören.
- Um den Ton eines PCs direkt an die Kopfhörer zu senden, wählen Sie unter **Audiogeräte** als Ausgabequelle des Geräts **Von einem anderen PC empfangen**. Dann ist nur der PC zu hören, der zuerst Audio sendet.
- Der sendende PC spielt weiter über seine eigenen Lautsprecher, außer seine Standardausgabe ist stummgeschaltet oder ein virtuelles Gerät.
- Das Audio kommt etwa 50 bis 100 ms später an als der eigene Ton des sendenden PCs.
- Surround-Ton wird auf dem sendenden PC auf Stereo heruntergemischt.

**Mikrofon.** Apps auf dem sendenden PC können das Mikrofon der Kopfhörer nutzen, zum Beispiel für einen Anruf:

- Schalten Sie auf dem sendenden PC **Mikrofon des Kopfhörers an diesem PC verwenden** ein.
- Wählen Sie unter **Mikrofon für Apps** ein virtuelles Kabel. Die Kabel heißen in der Liste genauso wie in Ihren Apps. Wählen Sie in der App dasselbe Kabel als Mikrofon.
- Mit einem virtuellen Kabel nutzt der sendende PC das Mikrofon nur, solange dort eine App vom Kabel aufnimmt. Mit **Standardausgabegerät** nutzt er das Mikrofon, solange **Mikrofon des Kopfhörers an diesem PC verwenden** eingeschaltet ist.
- Steht das Mikrofon der Kopfhörer auf dem empfangenden PC unter **Audiogeräte** auf **Auto**, wechseln die Kopfhörer in Anrufqualität, solange ein sendender PC das Mikrofon nutzt. Musik klingt in dieser Zeit schlechter.
- Die Mikrofonanpassungen des empfangenden PCs (Verstärkung, Rauschunterdrückung) gelten nicht für das Audio, das an andere PCs geht.

## Bitratentest {#rate-test}

Findet die höchste Bitrate, die Ihr Adapter und Ihre Kopfhörer ohne Verluste übertragen. Starten Sie zuerst einen Stream. Öffnen Sie dann **Tools > Tools auswählen**, schalten Sie **Bitratentest** ein und klicken Sie unter **Tools > Bitratentest** auf **Start**.

- **Stufen**: die Bitraten in kbps, die getestet werden. Lassen Sie das Feld leer, um die vorgeschlagenen Stufen zu verwenden. Bei Codecs mit Frames liegen sie auf beiden Seiten jeder Stelle, an der sich die Zahl der Frames pro Paket ändert. Diese Stellen hängen von der Paketgröße des Streams ab.
- **Zeit pro Stufe**: wie lange jede Stufe läuft. Verluste in den ersten 5 Sekunden nach jedem Wechsel zählen als **Verluste beim Start**, spätere als **Verluste im Dauerbetrieb**.
- **Langer Test der besten zwei**: Die zwei Stufen mit den wenigsten Verlusten laufen noch einmal so lange.

Was sich je Codec ändert:

| Codec | Stufen |
|---|---|
| LHDC V5, AAC, Opus, Opus 05 | Die Bitrate des Encoders, wie im Bitratenfeld der Entwicklereinstellungen eines Codecs |
| LDAC | Die Qualitätsmodi: 330, 660 und 990 kbps |
| SBC, SBC XQ | Der Bitpool, innerhalb des von den Kopfhörern akzeptierten Bereichs |
| aptX, aptX HD, aptX LL, aptX Adaptive, FastStream, SSC | Nichts: Ihre Bitrate lässt sich nicht einstellen |

Jede Stufe ändert nur den Encoder. Die Verbindung bleibt bestehen und der Ton läuft weiter, mit einer kurzen Lücke bei jedem Wechsel. ABR ist während des Tests aus. Wenn der Test endet, abgebrochen wird oder der Stream endet, gelten wieder die Einstellungen des Streams. Der Test speichert nichts.

Die Verluste sind die eigenen Zähler von BlueCaster: aus der Sendewarteschlange verworfene Pakete, vom Adapter nicht zugestellte und verworfene Pakete sowie Sendefehler. Was an Ihren Ohren ankam, messen sie nicht. **Ergebnisse kopieren** kopiert die Tabelle als Text für einen Fehlerbericht. Dieselbe Tabelle steht auch im Protokoll.

Auf der Befehlszeile startet `--rate-test <Stufe>[:<lang>[:<Stufen>]]` den Test 2 Sekunden nach Beginn des Streams, zum Beispiel `--rate-test 20:180:400,530,540`.

## Dienste und Kopplungsschlüssel {#shared-pairing}

Ist **Entwickler > Debug > Dienste anzeigen** eingeschaltet, hat ein gespeichertes Gerät unter **Audiogeräte** die Markierung **Dienste**.

- Bei einem LE-Audio-Eintrag listet die Markierung die GATT-Dienste auf, die das Gerät bei seiner letzten Verbindung hatte, ohne Schlüssel.
- Bei einem klassischen Gerät öffnet die Markierung die Kopplungsschlüssel (wenn **Kopplungsschlüssel anzeigen** eingeschaltet ist) und die Liste der Dienste.

### Kopplungsschlüssel {#pairing-keys}

Ist **Entwickler > Debug > Kopplungsschlüssel anzeigen** eingeschaltet, steht **Kopplungsschlüssel** an erster Stelle, eingeklappt, bis Sie darauf klicken. Wie bei den Diensten ist es eine Tabelle mit **Name** und **Wert**:

| Name | Wert |
|:-----|:-----|
| **Link Key** | Der Verbindungsschlüssel, den BlueCaster für das Gerät speichert, und sein Typ |
| **Long Term Key (LTK)** | Der LE-Schlüssel des Geräts, mit seiner Länge (z. B. *Schlüssellänge 16*) |
| **Identity Resolving Key (IRK)** | Der andere LE-Schlüssel des Geräts |

Woher die LE-Schlüssel stammen:

- Die LE-Schlüssel stammen vom Verbindungsschlüssel. BlueCaster fragt das Gerät direkt nach der Kopplung danach, oder bei der nächsten Verbindung, wenn es schon früher gekoppelt wurde (einmal pro Gerät bei jedem Start von Bluetooth).
- Beide Seiten leiten den Long Term Key aus dem Verbindungsschlüssel ab (Cross-Transport Key Derivation), und das Gerät sendet seinen Identity Resolving Key.
- Nur Geräte, die das unterstützen, liefern die LE-Schlüssel, und nur auf einer Verbindung, die BlueCaster führt (meist eine, die BlueCaster selbst aufgebaut hat). LE Audio muss dafür nicht eingeschaltet sein.
- Ein Schlüssel, den BlueCaster nicht hat, zeigt **Nicht verfügbar**, nie einen erfundenen Wert.
- Fehlen die LE-Schlüssel, erklärt eine Zeile unter den Schlüsseln, warum: noch nicht angefragt (BlueCaster fragt nur auf einer Verbindung, die es selbst aufbaut) oder die Antwort des Geräts (kann keine liefern, verweigert, keine Antwort).

Schlüssel kopieren:

- Die Schlüssel stehen in der Bytereihenfolge, in der Bluetooth sie sendet (niederwertigstes Byte zuerst).
- Windows speichert den Typ eines Schlüssels nicht, daher erhält ein aus Windows übernommener Schlüssel Typ 4.
- Die Kopieren-Schaltfläche neben einem Schlüssel kopiert ihn. So können Sie etwa einem anderen System auf demselben PC dieselbe Kopplung mit demselben Adapter geben.

{: .warning }
Wer diese Schlüssel hat, kann sich als das Gerät ausgeben. Geben Sie sie nicht weiter.

### Dienste {#services}

- Unter den Schlüsseln (oder allein, wenn **Kopplungsschlüssel anzeigen** aus ist) listet die Markierung die Dienste auf, die das Gerät anbietet, als Tabelle mit **Name** und **GUID**.
- **Name** ist der Bluetooth-Name, sonst der eigene Name des Geräts, sonst ein bekannter Herstellername wie Qualcomm GAIA oder Google Fast Pair. Gibt es keinen, erscheint **Unbekannter Dienst**.
- BlueCaster fragt die Liste ab, während das Gerät verbunden ist. Sonst zeigt die Markierung die Liste der letzten Verbindung.

## aptX-Adaptive-Encoder {#aptx-adaptive-encoder}

- Der Encoder ist der rein in Rust geschriebene aptX-Adaptive-Encoder von [AKS-Logic/aptx-adaptive-linux](https://github.com/AKS-Logic/aptx-adaptive-linux) (MIT).
- Das Originalprojekt beschreibt ihn als Clean-Room-Neuimplementierung, deren Zahlentabellen aus rechtmäßig erworbenen, ausgelieferten Qualcomm-Binärdateien und Funkmitschnitten rekonstruiert wurden. Code, SDK oder Binärdateien von Qualcomm sind nicht enthalten (siehe [Lizenzen](licenses)).
- aptX Adaptive besteht die Unit-Tests, die bitgenaue Testsuite des Originalprojekts und den End-to-End-Test gegen die virtuelle Bluetooth-Senke (`tools/bluecaster-emu-test`).
- Der End-to-End-Test prüft den RTP-Header, die Paketgrößen und die Frame-Typen. Das Audio wird nicht dekodiert, da es keinen offenen Decoder gibt.
- Laut dem Originalprojekt funktioniert der Encoder unter Linux / PipeWire mit Bose QuietComfort Ultra (1. Generation) und B&W Px7 S2e bei 48 kHz, in Hoch und Niedrige Latenz.

## Hinweise zur Codec-Implementierung {#codec-implementation}

- **aptX HD und aptX Low Latency** folgen den Implementierungen von Android / PipeWire. Beide funktionieren mit einem echten Gerät (siehe [Geprüfte Hardware](hardware)).
- **LHDC V5**: BlueCaster verwendet eine C-Portierung des LHDC-V5-Encoders, den Google in Android 17 aufgenommen hat (AOSP, Apache-2.0). Die Ausgabe der Portierung ist bitgenau gleich der des Rust-Encoders von AOSP, und die A2DP-Signalisierung folgt `a2dp_vendor_lhdcv5` von Android. Für LHDC V2/V3 und den verlustfreien Modus „LHDC-RAW“ gibt es keinen Open-Source-Encoder.
- **aptX Adaptive**: siehe [aptX-Adaptive-Encoder](#aptx-adaptive-encoder). Niedrige Latenz verwendet bei R2-Senken 270 kbps. 96 kHz erfordert eine R2-Senke, die 96 kHz aufführt. Niedrige Latenz verwendet nie 96 kHz, und Automatisch streamt 48 kHz. In der Befehlszeile wählen Sie aptX Adaptive mit `-c aptxad`.
- **Opus**: der A2DP-Opus-Herstellercodec von Android (Android 13+, Vendor ID 0x000000E0 Google), Frames von 20 ms, libopus 1.6.1. 256 kbps Stereo, wie Android es anfordert (Standard 192, Mobil 128 kbps). Besteht den End-to-End-Test gegen eine virtuelle Senke.
- **SBC XQ** verwendet Dual Channel, Bitpool 43 bei 48 kHz (552 kbps), und braucht eine Senke, deren SBC Dual Channel mit Bitpool 29 oder mehr zulässt.
- **FastStream** besteht den End-to-End-Test gegen eine virtuelle Senke.

## Plattformunterstützung {#platform-support}

| Komponente | Windows 10 (x64 / ARM64) | Windows 11 (x64 / ARM64) | Linux (Ubuntu) |
|:-----------|:----------------:|:----------------:|:--------------:|
| **BlueCaster** (Fenster, Infobereich) | ✅ (noch nicht auf echter Hardware ausprobiert) | ✅ | Experimentell, noch keine Veröffentlichung (siehe [Linux](usage#linux)) |
| `bluecaster-core --cli` (Befehlszeile) | ✅ (noch nicht auf echter Hardware ausprobiert) | ✅ | Experimentell, noch keine Veröffentlichung (siehe [Linux](setup#linux)) |
| [Aus dem Quellcode bauen](building) | ✅ (Rust, Visual Studio 2022+) | ✅ (Rust, Visual Studio 2022+) | ✅ (siehe [Unter Linux bauen](building#linux)) |
| `bluecaster_decode` (Stream-Prüfer) | ✅ | ✅ | ✅ |
| End-to-End-Test `tools/bluecaster-emu-test` | ✅ | ✅ | ✅ (einige Testfälle erfordern Windows) |
| Virtueller Adapter `bluecaster-emu --controller vhci` | ❌ | ❌ | ✅ |
| [Messender Empfänger](#receiver) `tools/bluecaster-sink` | ❌ | ❌ | ✅ |

- `setup.sh` installiert Rust und die Decoder-Bibliotheken für den Messempfänger. Das Skript unterstützt Ubuntu und Debian. Unter anderen Distributionen installieren Sie die Pakete selbst.
- Für macOS gibt es noch keine Veröffentlichung. Sie können die App aus dem Quellcode bauen (siehe [Bauen](building#macos)).

## Adapterdetails {#adapter-details}

- **Intel AX211**: Das Laden der Firmware aus dem Bootloader dauert 1,5–1,7 s. `ibt-0180-0041` ist Variante 0x1B, `ibt-1040-0041` Variante 0x19.
- **Intel 7260 / 3160 / 7265 / 3165 / 3168**: BlueCaster wendet den passenden Patch `ibt-hw-*.bseq` aus `intel/` von linux-firmware an, wenn er vorhanden ist.
- **Broadcom**: BlueCaster erkennt auch Adapter, die die Herstellerklasse `FF/01/01` statt Bluetooth `E0/01/01` melden (OEM-Dongles mit BCM20702).
- **Actions ATS2851**: Der Adapter führt Befehle auf, die er nicht unterstützt. BlueCaster blendet sie aus.
- **Dongle „Realtek Bluetooth 6.0“ (0BDA:A760)**: meldet die LMP-Subversion 0x8761.
- **Realtek-Firmware**: Hat linux-firmware keine Konfigurationsdatei für einen Chip, speichert **Firmware herunterladen** eine leere `_config.bin`, und der Chip verwendet seine eigenen Einstellungen. BlueCaster prüft jede Datei gegen ihren erwarteten SHA-256-Hash.
- **LE Audio auf dem MediaTek MT7925** spielte nur in einigen Tests.

## Testgeräte {#test-equipment}

| Was | Aufbau | Codecs | Ergebnis |
|:--|:--|:--|:--|
| Messender Empfänger [`tools/bluecaster-sink`](#receiver) (frühere Version in Python) | TP-Link UB500 → Ubuntu 26.04 (Intel AX201) über Funk | SBC, AAC, aptX, aptX HD, aptX LL, LDAC | ✅ Ohne Verluste empfangen |
| Virtuelle Verbindung `tools/bluecaster-emu` | Kein Funk | Jeder Codec und LE Audio | ✅ End-to-End-Test bestanden |

## Alle Optionen {#all-options}

Die wichtigsten Optionen von `bluecaster-core.exe --cli` (Grundlagen: [CLI-Modus](usage#cli-mode)). `-h` listet alle Optionen auf.

| Option | Beschreibung |
|:-------|:-------------|
| `-d <addr>` | Bluetooth-Adresse der Kopfhörer / des Empfängers (`AA:BB:CC:DD:EE:FF`; Standard: das erste mit Windows oder Linux gekoppelte Audiogerät) |
| `--device-name <name>` | Der Name des Geräts, zusammen mit `-d`, wie bei einem gespeicherten Gerät |
| `--noise-control <mode>` | Ohrhörer mit Geräuschkontrolle: wechselt in diesen Modus der Geräuschkontrolle (`off`, `anc`, `transparency`, `adaptive`), sobald die Ohrhörer ihn unterstützen |
| `-l` | Die mit Windows oder Linux gekoppelten Bluetooth-Geräte auflisten und beenden |
| `-u <adapter>` | Der zu verwendende USB-Adapter, wenn mehrere WinUSB haben: Instanz-ID, Gerätepfad oder `VID:PID` (z. B. `0bda:8771`). Unter Linux geht auch der Systemname des Adapters, etwa `hci0` |
| `-c <codec>` | `ldac`, `aptxhd`, `aptxll`, `aptx`, `aptxad`, `aac`, `sbcxq`, `sbc`, `lhdcv5`, `opus`, `opus05`, `ssc`, `faststream`, `auto` (Standard: `auto`) |
| `-q <mode>` | Qualität: `hq` (Hoch, Standard); LDAC und LHDC V5 auch `sq` (Mittel) und `mq` (Niedrig), LHDC V5 auch `mhq` (Mittel-hoch); aptX Adaptive auch `ll` (Niedrige Latenz). Andere Codecs laufen bei jeder Stufe als `hq` |
| `-a` | ABR (LDAC, LHDC V5 und aptX Adaptive; SBC / SBC XQ: adaptiver Bitpool) |
| `--fallback` | Bieten die Kopfhörer den mit `-c` gewählten Codec nicht an, wie die App auf den besten angebotenen ausweichen, statt mit einem Fehler abzubrechen |
| `-m <mode>` | Aufnahmemodus: `loopback` (Standard), `virtual`, `app`, `bluetooth` (mit `--a2dp-sink`), `pc_link` (siehe [PC-Audioverbindung](#pc-audio-link)) |
| `--audio-device <id>` | Wiedergabegerät für `-m virtual` |
| `--app <exe>` | Programmdatei der App für `-m app`, z. B. `spotify.exe` unter Windows, `firefox` unter Linux oder `Music` unter macOS |
| `--headset-mic` | Headset-Mikrofon (siehe [Eingangsquelle](usage#input-source)): spielt das Mikrofon der Kopfhörer in `--mic-output`; ein klassisches Gerät spielt währenddessen in Anrufqualität. Mit `--le-audio` wird die LE-Audio-Konfiguration verwendet, die auch das Mikrofon überträgt |
| `--mic-output <name>` | Das Ausgabegerät, in das das Mikrofon spielt, angegeben über einen Teil seines Namens (z. B. `"CABLE Input"`; Standard: die Windows-Standardausgabe), oder eine `.wav`-Datei, die geschrieben wird. Unter Linux ist ein Eingabegerät namens [BlueCaster Microphone](setup#linux-microphone) der Standard |
| `--voice-codec <cvsd\|msbc\|lc3_swb>` | Mit `--headset-mic` bei einem klassischen Gerät: der beste zu verwendende Anrufcodec (der nächstniedrigere, wenn die Kopfhörer ihn nicht unterstützen; Standard: der beste, den beide Seiten unterstützen) |
| `--mic-rate <Hz>` | Mit `--headset-mic --le-audio`: die Abtastrate des Mikrofons (z. B. `16000`; unterstützen die Kopfhörer sie nicht, wird die erste unterstützte Rate verwendet) |
| `--mic-gain <dB>` | Mit `--headset-mic`: die Verstärkung des Mikrofons (-12 bis 24; Standard 0) |
| `--mic-noise-suppression` | Mit `--headset-mic`: unterdrückt Rauschen auf dem Mikrofon |
| `--rate <hz>` | Abtastrate der Aufnahme (Standard: 48 kHz oder, wenn das Gerät kein 48 kHz hat, eine andere Rate, die das Gerät aufführt) |
| `--bits <16\|24>` | Bittiefe (Standard: 24, wo der Codec sie überträgt) |
| `--max-packet <bytes>` | Max. Mediapaketgröße, 679-1679, Standard 1005 (siehe [Max. Mediapaketgröße](#max-packet)) |
| `--sbc-blocks <n>`, `--sbc-subbands <n>`, `--sbc-alloc <method>`, `--sbc-bitpool <n>` | Frame-Aufbau von SBC / SBC XQ: Blöcke 4/8/12/16 (Standard 16), Subbänder 4/8 (Standard 8), Bitzuteilung `loudness` (Standard) oder `snr`, Bitpool (Standard: nach Qualität; über 53 nur mit `--unlisted-options`) |
| `--sbc-mode <mode>` | SBC-Kanalmodus: `joint_stereo` (Standard), `stereo`, `mono` (Dual Channel ist `-c sbcxq`) |
| `--afh <auto\|off\|6,11>` | AFH-Host-Kanalklassifizierung (siehe [Verbindungsqualität und AFH](usage#link-quality)) |
| `--remote-sink <host[:port]\|auto>` | Anzeigen, was der Peer-Empfänger erhält; ohne `-d` an diesen Empfänger streamen (siehe [Peer-Empfängertest](#receiver)) |
| `--scan [seconds]` | Geräte in der Nähe auflisten und beenden (Standard 10 Sekunden) |
| `--probe` | Die Antworten des Adapters auf Lesebefehle in `logs\probe\` speichern und beenden, für Adapter, die BlueCaster noch nicht verwenden kann (siehe [Unterstützung für Chips hinzufügen](chip-support)) |
| `--script <file>`, `--allow-writes` | Ein Chip-Skript auf dem Adapter ausführen, seinen Bericht speichern und beenden; `--allow-writes` erlaubt Zeilen, die den Chip verändern können (siehe [Unterstützung für Chips hinzufügen](chip-support#chip-scripts)) |
| `-h` | Hilfe anzeigen |
| `--services` | Nach dem Streamstart die Dienste auflisten, die das Gerät per SDP ankündigt |

### LE-Audio-Optionen {#le-audio-cli}

`bluecaster-core.exe --cli -h` listet alle LE-Optionen auf (siehe [LE Audio](usage#le-audio)):

| Option | Beschreibung |
|:-------|:-------------|
| `--le-audio -d <Adresse>` | An ein LE-Audio-Gerät streamen |
| `--le-device <Adresse>` | Ein weiteres Gerät der Gruppe hinzufügen (den zweiten Ohrhörer) |
| `--le-scan` | Die LE-Audio-Geräte in der Nähe auflisten |
| `--le-low-latency` / `--le-preset <Name>` | Die Konfiguration wählen |

### Optionen für Entwicklung und Tests {#cli-dev-options}

Siehe [Bauen](building#emu).

| Option | Beschreibung |
|:-------|:-------------|
| `--hci-tcp <host:port>` | Ein virtueller Controller über TCP statt des WinUSB-Adapters |
| `--adapter-way <way>` | Linux: wie der Adapter verwendet wird: `auto` (Standard), `direct` oder `system`. Siehe [Einrichtung](setup#linux-choose-adapter) |
| `--hci-socket <hciN>` | Linux: diesen Adapter, etwa `hci0`, unabhängig von anderen Optionen über den Treiber des Systems verwenden |
| `--test-tone` | 1 kHz links / 1,5 kHz rechts statt des aufgenommenen Audios |
| `--duration <s>` | Nach dieser Anzahl Sekunden beenden |
| `--sessions <n>` | n-mal hintereinander streamen, wie Trennen / Verbinden in der App |
| `--restart` | Mit `--sessions`: Bluetooth dazwischen neu starten |
| `--listen-idle` | Vor der ersten Sitzung Bluetooth starten und warten, bis sich die Kopfhörer von selbst mit dem PC verbinden |
| `--restart-on-link` | Die Sitzung neu starten, sobald ihre Verbindung steht, wie es eine während des Verbindens geänderte Einstellung tut |
| `--wait-off` | Ausschalten der Kopfhörer beendet den Lauf nicht |
| `--eq <Hz>:<dB>[:<Q>[:<type>]],...` | Der Equalizer, eingeschaltet mit diesen Punkten; Typ `peak`, `lowshelf`, `highshelf`, `highpass` oder `lowpass` |
| `--hci-capture <file.pklg>` | HCI-Aufzeichnung des gesamten Laufs |
| `--hci-capture-keep <what>` | Was die Aufzeichnung behält: `audio`, `private` (Adressen, Namen, Schlüssel, Eingaben) oder `all` |

### Ohne --cli {#without-cli}

- Ohne `--cli` läuft `bluecaster-core.exe` als residentes Programm und startet auch das Fenster.
- `--background` startet nur das Symbol im Infobereich. **Mit Windows starten** verwendet diese Option, wenn **Im Infobereich starten** eingeschaltet ist.
- `--tray` (Linux) startet nur das Symbol im Infobereich. Erscheint innerhalb von 20 Sekunden kein Symbol, öffnet sich das Fenster. Unter Linux verwendet **Im Infobereich starten** `--tray` statt `--background`.
- `bluecaster-core.exe --quit` fordert ein laufendes BlueCaster auf, das Streaming zu beenden und sich zu schließen. Das Installationsprogramm nutzt das.
- `bluecaster-core.exe --resync` startet bei einem laufenden BlueCaster den Stream neu, wie **Audioverzögerung zurücksetzen**.

## Einstellungsdateien {#settings-files}

- BlueCaster führt in `profiles.json` einen Eintrag pro Gerät: den Codec des Geräts, die Einstellungen jedes Codecs und die Codec-Reihenfolge des Geräts. In dieser Datei heißt der Eintrag „*Gerät* | *Codec*“. Das Fenster und das Menü im Infobereich zeigen nur den Gerätenamen.
- `settings.json` enthält die App-Einstellungen, etwa **WLAN-Kanäle meiden** als `"afh"`.
- **Mit Windows starten** ist der Wert `BlueCaster` unter `HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run`. Seine Daten sind `"<folder>\bluecaster-core.exe"`, gefolgt von `--background`, wenn **Im Infobereich starten** eingeschaltet ist. Um die Einstellung von Hand auszuschalten, löschen Sie diesen Wert.
