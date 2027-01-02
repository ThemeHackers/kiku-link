---
title: Ajouter la prise en charge d'une puce
layout: default
parent: Accueil
nav_order: 3.5
---

# Ajouter la prise en charge d'une puce

BlueCaster pilote directement l'adaptateur Bluetooth (sous Windows, via WinUSB). BlueCaster doit donc faire lui-même ce que fait le pilote Windows du fabricant pour rendre l'adaptateur opérationnel. Pour de nombreuses puces, cela signifie charger un firmware à chaque démarrage.

| Fabricant | Prises en charge | Pas encore testées sur le matériel | Pas encore de chargeur |
|:--|:--|:--|:--|
| Intel, Broadcom, CSR | Toutes | | |
| Realtek | Toutes les autres | RTL8852BD, RTL8852BT | RTL8922D |
| MediaTek | MT7925, MT7922, MT7921 | MT7927, MT7920, MT7902, MT7663 | MT7935 et puces plus anciennes comme MT7630 et MT7650 |
| Qualcomm | WCN785x (FastConnect 7800) | QCA61x4, QCA9377, WCN6855, AR30xx | QCA6290 |
| Barrot | Dongles Bluetooth 5.3 à 6.0 | 33FA:0013, 33FA:0014 | |
| Marvell, Actions | | 88W8897, ATS2851 | |

Les puces CSR, Barrot et Actions n'ont besoin d'aucun chargeur, car elles fonctionnent depuis leur ROM. Sur les puces Marvell, c'est le pilote Wi-Fi qui charge le firmware.

Pour une autre puce MediaTek, partez du chargeur des MT79xx dans `crates/transport/bt-chips/src/mediatek.rs`.

### Puces Realtek sous Linux {#realtek-chips-on-linux}

Sous Linux, BlueCaster charge le firmware Realtek avec un autre chargeur (`realtek_common` dans `bt-chips`). Ce chargeur n'a pas encore été testé sur un vrai adaptateur.

| | Puces Realtek |
|:--|:--|
| Avec chargeur | RTL8723B, RTL8723D, RTL8761A, RTL8761B, RTL8821A, RTL8821C, RTL8822B, RTL8822C, RTL8851B, RTL8852A, RTL8852B, RTL8852BT, RTL8852C, RTL8922A |
| Pas encore de chargeur | RTL8723A, RTL8723F, RTL8725A, RTL8821D, RTL8822E, RTL8851A, RTL8922D |

La plupart des distributions fournissent les fichiers de firmware dans `/lib/firmware/rtl_bt`. Si ce n'est pas le cas de la vôtre, copiez les fichiers du dossier `rtl_bt/` de linux-firmware dans `~/.config/bluecaster/firmware`. Le TP-Link UB500 a besoin de `rtl8761bu_fw.bin` et de `rtl8761bu_config.bin`.

BlueCaster peut lire les fichiers compressés (`.zst`, `.xz`) dans `/lib/firmware`. Si vous en copiez un dans `~/.config/bluecaster/firmware`, décompressez-le d'abord.

### Ajouter un chargeur {#adding-a-loader}

- Il vous faut un adaptateur équipé de la puce que vous voulez prendre en charge. Les mainteneurs n'en ont pas.
- Même sans écrire de code, vous pouvez aider : les étapes 1 et 2 produisent le rapport dont un contributeur a besoin.

{: .note }
La [note pour les développeurs](../chip-bringup-dev) décrit la conception qui sous-tend tout cela et ce qui reste ouvert.

## Table des matières
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Ce qu'il vous faut {#what-you-need}

- L'adaptateur, branché sur un PC sous Windows 10 / 11
- BlueCaster 2.0.2 ou ultérieur (les étapes ci-dessous ne demandent que l'application)
- Pour écrire le chargeur : un environnement de compilation comme décrit dans [Compilation](building), et [USBPcap](https://desowin.org/usbpcap/) avec [Wireshark](https://www.wireshark.org/) pour enregistrer ce que fait le pilote de Windows

### Linux et macOS {#linux-macos}

Les étapes 1 à 3 ci-dessous concernent Windows. Sous Linux et macOS, vous pouvez aussi lire les infos de la puce et exécuter des [scripts de puce](#chip-scripts). Ces outils n'ont pas encore été testés avec de vrais adaptateurs sous Linux ou macOS.

1. Compilez BlueCaster à partir des sources sous [Linux](building#linux) ou [macOS](building#macos).
2. Vérifiez que BlueCaster peut ouvrir l'adaptateur. Vous n'avez aucun pilote à installer.
   - **Linux :** Installez la [règle udev](setup#linux-direct), puis débranchez et rebranchez l'adaptateur. Le paquet Debian `bluecaster-core` contient déjà cette règle. Les outils ouvrent toujours l'adaptateur USB directement : le programme d'aide pour le pilote du système ne suffit donc pas.
   - **macOS :** Si le Bluetooth du système utilise l'adaptateur, [désactivez le Bluetooth](setup#macos-adapter).
3. Dans la fenêtre de BlueCaster, activez **Mode développeur** et **Outils de la puce et adaptateurs non pris en charge**, comme à l'étape 1. Passez ensuite à l'[étape 2](#step-2-read-what-the-chip-says-chip-probe).

Pour utiliser plutôt la ligne de commande, quittez d'abord BlueCaster. Lancez ensuite la sonde depuis le dossier des sources :

```bash
target/release/bluecaster-core --quit
target/release/bluecaster-core --cli -u 0e8d:7961 --probe
```

Les rapports et le firmware se trouvent dans ces dossiers :

| | Linux | macOS |
|:--|:--|:--|
| Rapports | `~/.config/bluecaster/logs/probe` | `~/Library/Application Support/BlueCaster/logs/probe` |
| Firmware | `~/.config/bluecaster/firmware` | `~/Library/Application Support/BlueCaster/firmware` |

Si le rapport indique `could not open the Bluetooth adapter`, BlueCaster n'a pas pu ouvrir l'adaptateur. Fermez les autres programmes qui l'utilisent et vérifiez le point 2 de la liste ci-dessus.

## Étape 1 : confier l'adaptateur à BlueCaster {#step-1-give-the-adapter-to-bluecaster}

1. **Paramètres > Avancé > Mode développeur** : activé
2. **Outils > Choisir les outils > Outils de la puce et adaptateurs non pris en charge** : activé
3. **Adaptateur** : sur la carte de l'adaptateur, cliquez sur **Remplacer par le pilote WinUSB** (Windows demande l'autorisation de l'administrateur). Pour une puce que BlueCaster ne sait pas encore utiliser, ce bouton n'est actif que si **Outils de la puce et adaptateurs non pris en charge** est activé.
4. Si la carte indique **Rebranchez ou redémarrez Windows**, faites-le.

{: .warning }
Tant que l'adaptateur utilise WinUSB, le Bluetooth de Windows ne peut pas s'en servir. Sur un portable dont le seul Bluetooth est cette puce, les claviers, souris et casques connectés via Windows cessent de fonctionner. Pour les retrouver, cliquez sur **Restaurer le pilote d'origine** sur la même carte.

## Étape 2 : lire ce que dit la puce (sonde de la puce) {#step-2-read-what-the-chip-says-chip-probe}

1. Dans la section **Firmware** de la carte de l'adaptateur, cliquez sur **Lire les infos de la puce**. La pile Bluetooth s'arrête un instant pendant la sonde.
2. L'Explorateur affiche le rapport : `probe-<date>_<time>.json` dans `logs\probe\`, dans le dossier des paramètres (`%APPDATA%\BlueCaster`). Les 10 rapports les plus récents sont conservés.

### Ce que lit la sonde {#what-the-probe-reads}

La sonde ne fait que lire. Elle n'envoie ni HCI Reset ni commande constructeur.

| Requête | Ce qu'elle indique |
|:--|:--|
| Read Local Version Information | Version HCI / LMP, le fabricant (company ID), la sous-version LMP : souvent la version de la ROM ou du firmware |
| Read BD_ADDR | L'adresse de l'adaptateur (zéro ou une valeur provisoire sur certaines puces tant que leur firmware n'est pas lancé) |
| Read Local Supported Commands / Features, Read Buffer Size | Ce que propose le code en cours d'exécution : une ROM propose souvent bien moins que le firmware |
| Read Local Name | Certaines ROM indiquent leur nom |
| LE Read Local Supported Features, LE Read Buffer Size | La même chose pour LE |
| Descripteur de périphérique USB, chaînes du fabricant et du produit | Requêtes USB standard sur le canal par défaut |

Le rapport enregistre aussi :

- la configuration USB indiquée par Windows (interfaces, points de terminaison)
- tout événement que la puce envoie spontanément
- chaque requête restée sans réponse. Une puce qui ne répond à rien tant que son firmware n'est pas chargé, c'est déjà une information.

### En ligne de commande {#from-the-command-line}

Indiquez le VID:PID ou l'ID d'instance de l'adaptateur (la carte de l'adaptateur les affiche) :

```bat
"%LOCALAPPDATA%\BlueCaster\bluecaster-core.exe" --cli -u 0e8d:7961 --probe
```

Quittez d'abord BlueCaster depuis la zone de notification. Un seul programme à la fois peut utiliser l'adaptateur.

### Envoyer un rapport {#sending-a-report}

Après **Lire les infos de la puce**, la carte de l'adaptateur affiche ce qui a été lu et un bouton **Signaler sur GitHub**.

1. Cliquez sur **Signaler sur GitHub**. Une nouvelle issue s'ouvre, déjà remplie avec la version, l'adaptateur, le résumé, votre build de Windows et le rapport lui-même.
2. Indiquez la provenance de l'adaptateur. Pour un adaptateur intégré, indiquez le modèle du portable.

Si le rapport est trop long pour l'issue, le champ **Probe report** reste vide. BlueCaster copie le rapport dans le Presse-papiers et l'Explorateur affiche le fichier. Collez le rapport dans ce champ ou faites-y glisser le fichier. GitHub ne crée pas l'issue sans le rapport.

- Un rapport contient l'adresse Bluetooth et le nom de l'adaptateur. Il ne contient rien sur votre casque.
- Un **Paquet de diagnostic** (écran **Diagnostic**) avec les captures HCI contient aussi les rapports de sonde, sous `probe/`.

## Étape 3 : enregistrer ce que fait le pilote de Windows {#step-3-record-what-windows-driver-does}

Une sonde montre l'état de la puce, mais pas comment le modifier. Le pilote Windows du fabricant, lui, sait le faire. Enregistrez une fois ce que fait le pilote, et le chargeur pourra répéter les mêmes étapes.

1. Cliquez sur **Restaurer le pilote d'origine** sur la carte de l'adaptateur, pour que le pilote de Windows reprenne l'adaptateur.
2. Installez USBPcap et Wireshark. Lancez Wireshark en administrateur et capturez l'interface USBPcap sur laquelle se trouve l'adaptateur.
   - `USBPcapCMD.exe` (dans le dossier d'USBPcap) liste les périphériques de chaque concentrateur racine.
   - L'adaptateur intégré d'un portable se trouve sur un concentrateur interne, souvent listé seulement comme « USB Composite Device » ou par son VID:PID.
   - En cas de doute, capturez toutes les interfaces USBPcap à la fois.
3. Faites charger le firmware par le pilote : débranchez et rebranchez l'adaptateur. Pour un adaptateur intégré, cliquez sur **Désactiver l'appareil** puis **Activer l'appareil** dans le Gestionnaire de périphériques. Un firmware qui survit à un redémarrage à chaud peut ne se charger qu'après un arrêt complet.
4. Arrêtez la capture dès que l'adaptateur apparaît dans les paramètres Bluetooth de Windows.
5. Repérez le descripteur de périphérique de l'adaptateur (son VID:PID) parmi les premiers paquets. Filtrez sur son adresse (`usb.bus_id == <bus> && usb.device_address == <address>`) et enregistrez la capture.

### Ce qu'il faut chercher {#what-to-look-for}

Dans cet ordre :

- Les **transferts de contrôle** avant toute commande HCI : `bmRequestType` 0x40 / 0xC0 (constructeur, OUT / IN) avec leurs `bRequest`, `wValue`, `wIndex`. Ils lisent souvent un ID de puce ou réinitialisent une partie de la puce.
- Les **commandes HCI** (requêtes de classe, `bmRequestType` 0x20) avec des opcodes de 0xFC00 à 0xFFFF : les commandes constructeur.
  - Une longue suite du même opcode avec de gros paramètres correspond à l'envoi du firmware.
  - Les réponses montrent comment chaque partie est acquittée.
- Les **événements** autres que Command Complete / Status : événements constructeur (code 0xFF, ou un code propre au fabricant comme 0xE4). Par exemple « firmware démarré », ou l'acquittement de chaque partie du firmware à la place d'un Command Complete.
- Des données **Bulk OUT** avant le premier HCI Reset : certaines puces reçoivent le firmware sur le canal ACL.
- **La provenance du fichier** : comparez les données envoyées avec ces fichiers :
  - les fichiers du dossier du pilote (Gestionnaire de périphériques > détails du pilote, ou `C:\Windows\System32\DriverStore\FileRepository\`)
  - les fichiers de la puce dans [linux-firmware](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/) (`mediatek/`, `qca/`). Ces fichiers peuvent être redistribués, et les utilisateurs de BlueCaster peuvent les télécharger.

Notez les délais que le pilote observe entre deux étapes (voir les horodatages de la capture). Une puce encore en cours de réinitialisation ne répond pas.

{: .warning }
Travaillez à partir des captures, des rapports de sonde et de la documentation du fabricant. Ne copiez pas de code GPL et ne le suivez pas de près, par exemple les pilotes `btmtk` ou `btqca` du noyau Linux : BlueCaster est sous licence Apache-2.0 ou MIT, et un chargeur qui en serait dérivé ne pourrait pas être intégré.

## Essayer sans compiler : les scripts de puce {#chip-scripts}

Avant d'écrire un chargeur, essayez la séquence capturée sur l'adaptateur à l'aide d'un **script de puce**. Un script de puce est la séquence sous forme de texte, une requête par ligne, exécutée à la place de la pile Bluetooth.

- Quelqu'un qui n'a pas l'adaptateur peut écrire un script et l'envoyer à quelqu'un qui l'a.
- Le résultat revient sous forme de rapport, sans nouvelle compilation.

### Exécuter un script {#running-a-script}

1. En mode développeur, ouvrez **Outils > Choisir les outils** et activez **Outils de la puce et adaptateurs non pris en charge**. Ouvrez ensuite **Outils > Puce**.
2. Choisissez l'adaptateur (sous WinUSB).
3. Saisissez le script ou ouvrez un fichier.
4. Cliquez sur **Exécuter**.
5. **Afficher le rapport** ouvre `script-<date>_<time>.json` dans `logs\probe\`. Le rapport contient le script.

En ligne de commande : `bluecaster-core --cli -u <adapter> --script <file>`.

### Lignes d'un script {#script-lines}

```text
# une requête par ligne ; nombres en hexadécimal (0x facultatif) sauf wait, timeout= et chunk=
hci 1001                           # une commande HCI : opcode, puis octets de paramètres
hci fc05 ff
bulk fc09 00 01 02                 # la même chose sur le canal bulk OUT
usb in vendor device 63 0 0 4      # contrôle IN : type, destinataire, requête, valeur, index, longueur
usb out vendor device 64 0 0 01    # contrôle OUT : ..., puis les octets de données
wait 100                           # millisecondes
expect e4 02 01 timeout=5000       # un événement : son code et ses premiers octets de paramètres
bootloader off                     # mode bootloader (activé dès le départ)
upload mediatek/patch.bin fc6f 01 01 chunk=240 ack=event:e4:02,01
upload-bulk patch.bin fc09 01      # la même chose sur le canal bulk OUT
```

- `hci` et `bulk` attendent le Command Complete ou le Command Status de la commande (2 s) et l'enregistrent, quel que soit son statut.
- `upload` envoie un fichier du dossier du firmware sous forme de commandes de cet opcode.
  - Chaque commande porte les octets d'en-tête et jusqu'à `chunk` octets du fichier (240 par défaut).
  - `upload` attend chaque acquittement : `ack=complete` (par défaut : un Command Complete ou Command Status de l'opcode avec le statut 0) ou `ack=event:<code>[:<bytes>]`.
  - Un statut d'erreur interrompt l'envoi.
- Le script s'arrête à la première ligne qui échoue (pas de réponse, une erreur, un fichier manquant) et indique laquelle.
- Les événements qui ne répondent à aucune ligne figurent aussi dans le rapport.

### Sécurité {#safety}

- **S'exécutent sans confirmation** : uniquement les requêtes connues pour être en lecture seule. Ce sont les lectures HCI standard (paramètres d'information et d'état, Read Local Name, les lectures LE), les requêtes USB standard de descripteur, `wait`, `expect` et `bootloader`.
- **Ne s'exécutent que si vous l'autorisez** : les scripts contenant toute autre ligne. Cliquez sur **Les exécuter** sous la liste de ces lignes, ou utilisez `--allow-writes` en ligne de commande.
- **Ne s'exécutent jamais** : les commandes constructeur qui peuvent écrire une mémoire que la puce conserve après une coupure d'alimentation, quoi que vous autorisiez. Elles sont listées dans `denied_opcodes` dans `crates/transport/bt-chips/src/chips.rs` (le BCCMD de CSR pour l'instant).
- Le mode bootloader est activé dès le départ : la fermeture de l'adaptateur n'envoie donc ensuite aucun HCI Reset.
- Un firmware chargé dans la RAM d'une puce disparaît après un rebranchement.

## Étape 4 : écrire le chargeur {#step-4-write-the-loader}

À partir d'ici, les chemins sont relatifs à la racine du dépôt. Ces crates sont concernées :

| Crate (paquet) | Dossier | Contenu |
|:--|:--|:--|
| `bt-chips` | `crates/transport/bt-chips` | La mise en route des puces : les chargeurs, la sonde, la détection des puces |
| `bt-config` | `crates/stack/bt-config` | `HostConfig`, qui indique à une pile quel chargeur exécuter |
| `bt-host` | `crates/stack/bt-host` | L'hôte Bluetooth sous Windows (BTstack) : exécute un chargeur sur le thread de la pile |
| `bt-stack-host` | `crates/stack/bt-stack-host` | L'hôte Bluetooth sous Linux et macOS (la pile propre à BlueCaster) : exécute les mêmes chargeurs |
| `bluecaster-core` (bibliothèque) | `crates/app/core` | Paramètres et adaptateurs : quel chargeur s'exécute |
| `bluecaster-core-exe` | `app/src/core` | Le programme du cœur (`bluecaster-core.exe`) : les requêtes de la fenêtre, les notes des adaptateurs |

Les deux dernières ont toutes deux « core » dans leur nom. `cargo -p` attend les noms de paquet ci-dessus.

Un chargeur est une machine à états sans E/S propre :

```mermaid
sequenceDiagram
    participant L as Chargeur
    participant A as Application
    participant C as Puce
    A->>L: start()
    loop Jusqu'à Done
        L-->>A: Actions<br>(Command, UsbControl, Timer)
        A->>C: Commande HCI ou requête USB
        C-->>A: Événement ou résultat USB
        A->>L: on_event / on_control / on_timeout
    end
    L-->>A: Done (Ok / Err)
```

Le chargeur peut ainsi être testé sans la puce, et les détails liés à l'USB et aux threads restent en dehors de son code.

1. Copiez `crates/transport/bt-chips/src/bringup/sample.rs` vers `crates/transport/bt-chips/src/<vendor>.rs` (par exemple `mediatek.rs`). L'exemple est un chargeur complet pour une puce imaginaire, avec ses tests.
2. Ajoutez `pub mod <vendor>;` à `crates/transport/bt-chips/src/lib.rs`, dans l'ordre alphabétique avec les autres modules. Ajoutez ensuite `<vendor>` à la liste `pub use bt_chips::{...}` de `crates/stack/bt-host/src/lib.rs`. Le reste du code accède au module par cette liste, sous le nom `bt_host::<vendor>`.
3. Gardez les noms : le type s'appelle `Loader` (utilisé comme `<vendor>::Loader`), et `vendor()` renvoie le nom du fabricant. Gardez les tests dans le fichier, comme le fait l'exemple. Gardez la cible de journal sous la forme de l'exemple : `LOG_TARGET` vaut `"bt_host::<vendor>"`. Les diagnostics du cœur s'appuient sur ce nom.
4. Remplacez tout ce que l'exemple marque « made up » par ce que les étapes 2 et 3 ont montré : la vérification de version, la requête USB, le nom du fichier, la commande de téléchargement et la façon dont elle est acquittée, la façon dont le firmware est démarré.
5. Réécrivez le commentaire de module en tête du fichier : ce dont la puce a besoin, les étapes dans l'ordre, et d'où vient chaque information (votre capture du pilote de Windows, la documentation du fabricant, les rapports de sonde). Ne citez pas le code source d'autres pilotes comme source d'une étape.

### L'interface {#the-interface}

Tout se trouve dans `crates/transport/bt-chips/src/bringup.rs`.

| Méthode de `ChipLoader` | Appelée |
|:--|:--|
| `vendor()` | Pour les lignes du journal (« MediaTek ») |
| `start()` | Une fois, sur l'adaptateur ouvert, avant l'initialisation HCI |
| `on_event(event)` | Pour chaque événement HCI : code, longueur, paramètres |
| `on_control(result)` | Avec le résultat du dernier `UsbControl` : les octets lus, ou la raison de l'échec |
| `on_timeout()` | Quand le minuteur du dernier `Timer` expire |
| `missing_file_hint(file)` | Pour le journal quand le chargeur s'est terminé par `MissingFile` : quoi mettre où ("x.bin from linux-firmware (mediatek/)") |
| `missing_files(file)` | Pour l'erreur affichée dans la fenêtre quand un fichier manque : les noms de tous les fichiers qui vont ensemble |
| `step()`, `progress()` | Après chaque lot d'actions : le nom de l'étape (« download ») et son avancement (commandes envoyées sur le total), pour l'écran **Adaptateur** pendant le démarrage de l'adaptateur |

Après `Done`, l'application abandonne le chargeur : une réponse tardive ne l'atteint jamais.

| `Action` | Effet |
|:--|:--|
| `Command(bytes)` | Envoie une commande HCI (opcode, longueur, paramètres) sur le canal de contrôle ; enregistrée dans la capture HCI |
| `BulkCommand(bytes)` | Envoie une commande, avec les mêmes octets que pour `Command`, sur le canal bulk OUT, où certains bootloaders reçoivent le firmware |
| `UsbControl(request)` | Un transfert de contrôle sur le canal par défaut (registres constructeur) ; effectué aussitôt, `on_control` reçoit le résultat avant l'action suivante. Enregistré dans la capture HCI sous forme de note |
| `Bootloader(on)` | Pour une puce dont le chargeur répond sur le canal bulk IN, ou qui ne doit pas recevoir de HCI Reset (certaines se bloquent) ; voir les modèles. Une puce en ROM qui répond normalement en HCI n'en a pas besoin |
| `Timer(ms)` | Démarre ou relance l'unique minuteur du chargeur |
| `Done(Ok(outcome))` | Terminé : l'initialisation HCI suit. `AlreadyRunning`, `Loaded { firmware, detail }`, `Rom` (`Probed` est propre à la sonde) |
| `Done(Err(error))` | L'adaptateur ne peut pas être utilisé : `MissingFile(name)`, `BadFile { file, why }`, `Command { opcode, status }`, `Timeout(step)`, `Rejected(code)`, `BadVersion`, `UnsupportedVariant(v)`, `Unsupported(why)`, `Host(why)`, `Replug(error)` (il faut couper l'alimentation de l'adaptateur) |

Des fonctions utilitaires évitent au chargeur d'analyser les octets à la main :

- `hci_command(opcode, params)` construit une commande.
- `parse_event(event)` renvoie l'un de ces cas :
  - `HciEvent::Complete { opcode, status, ret }` (paramètres de retour après le statut)
  - `Status { opcode, status }`
  - `Vendor(params)` (événement 0xFF)
  - `Other { code, params }` (tout autre code, y compris un code propre au fabricant comme 0xE4)

**Fichiers de firmware** : le chargeur reçoit un `FileReader` et lui demande un fichier par son **nom, sans dossier** (`"BT_RAM_CODE_MT7961_1_2_hdr.bin"`). `firmware_pick`, dans `bt-chips`, cherche à ces endroits, dans cet ordre :

1. le dossier du firmware (`%APPDATA%\BlueCaster\firmware` ; sous [Linux et macOS](#linux-macos), un autre chemin), puis le sous-dossier du fabricant qui s'y trouve (`firmware\mediatek\`)
2. le pilote Windows du fabricant, s'il est installé
3. sous Linux, `/lib/firmware`

Le `SOURCE` de votre chargeur (un `firmware_pick::Source`) nomme le sous-dossier et les fichiers du pilote, et vérifie chaque fichier. Voir `SOURCE` dans `mediatek.rs`.

### Modèles {#patterns}

L'exemple montre chacun de ces cas ; retirez ce dont votre puce n'a pas besoin.

#### Acquittements {#acknowledgments}

- **Une commande, un acquittement** : envoyez, démarrez le minuteur et, dans l'état d'attente, n'acceptez que l'acquittement de cet opcode. C'est un Command Complete, ou un Command Status de statut 0 pour une commande dont le résultat arrive plus tard. Tout le reste est ignoré, pour qu'une réponse tardive ne fasse pas avancer le chargeur.
- **Acquittement par un événement constructeur** : certaines puces répondent à chaque partie du firmware par leur propre événement au lieu d'un Command Complete.
  - N'attendez que cet événement (son code et les paramètres qui l'identifient).
  - Dans cet état, ignorez un Command Complete ou un Command Status de statut 0 de cette commande, mais terminez quand même sur un statut d'erreur dans l'un ou l'autre.
  - L'exemple traite un Command Complete et un Command Status comme le même acquittement. Pour ce cas, son `on_event` a donc besoin d'un `match` portant à la fois sur l'état et sur l'événement.
- **Une commande à deux réponses** (un acquittement, puis un événement constructeur comme « firmware démarré ») : utilisez deux états, le second avec son propre minuteur. Les états `Launching` et `Starting` de l'exemple font cela. Quand l'événement porte un code de résultat, un code d'échec termine le chargeur par `Rejected(code)`.
- **Un statut d'erreur** dans un Command Complete ou un Command Status termine le chargeur par `Command { opcode, status }`.

#### Fichiers {#files}

- **Plusieurs fichiers** (un correctif, puis une configuration) : chargez-les et vérifiez-les tous avant d'en envoyer un seul, et envoyez-les dans l'ordre. Nommez le dernier dans `Loaded { firmware, .. }` ; les lignes du journal nomment les autres.
- **Vérifiez d'abord le fichier** : analysez et vérifiez le fichier entier avant d'en envoyer quoi que ce soit (`BadFile` avec la raison), et nommez exactement le fichier manquant.

#### Délais et état {#timing-and-state}

- **Une pause volontaire** (le pilote attend 100 ms avant l'étape suivante) : ajoutez un état pour cette pause et envoyez `Timer(100)`. Dans cet état, `on_timeout` envoie l'étape suivante au lieu d'échouer. Dans les tests, `SimRun::timeouts` compte aussi ces pauses.
- **Mode bootloader** : envoyez `Bootloader(true)` avant la première commande, même avant la vérification de version.
  - En cas de succès (`Loaded`, et aussi `AlreadyRunning`), envoyez `Bootloader(false)` juste avant `Done`, pour que l'initialisation HCI se déroule normalement.
  - Après un échec, laissez le mode bootloader actif, car la puce est encore dans son bootloader.
  - La fonction `finish()` de l'exemple fait cela.
- **Déjà en cours d'exécution** : quand la version ou un registre montre le firmware opérationnel, terminez aussitôt par `AlreadyRunning`. L'adaptateur garde son firmware tant qu'il reste alimenté, et un second téléchargement peut échouer.
- **Uniquement votre puce** : quand le chargeur ne couvre qu'une partie des puces d'un fabricant, vérifiez que l'adaptateur en fait partie avant d'envoyer quoi que ce soit. Utilisez le registre d'ID de la puce, ou les ID USB avec `ControlRequest::device_descriptor()`. Sinon, terminez par `Unsupported`.

#### Journal et limites {#logging-and-limits}

- **Journalisez** au niveau `info` ce que vous apprenez de la puce (ID de puce, version de la ROM, fichier choisi). Ce sont ces lignes qui apparaissent dans les rapports.
- N'écrivez jamais dans la mémoire flash ou OTP de la puce, et ne lisez des fichiers qu'au travers du `FileReader`.

## Étape 5 : le tester avec un contrôleur simulé {#step-5-test-it-against-a-simulated-controller}

Les tests utilisent `crates/transport/bt-chips/src/bringup/sim.rs`.

1. Écrivez une petite puce simulée (`impl SimController`). La puce simulée répond aux commandes et aux transferts de contrôle comme la vraie l'a fait dans votre capture. Répondez aux commandes bulk dans `bulk_command`.
2. `sim::run(&mut loader, &mut chip)` pilote le chargeur exactement comme le fait l'application, minuteur compris.
3. Vérifiez le résultat (`SimRun`). Il contient :
   - l'issue
   - chaque commande envoyée, avec son canal (`commands[i].bulk`)
   - chaque transfert de contrôle
   - le mode bootloader à la fin (`bootloader`)
   - le nombre d'expirations du minuteur

`sim::command_complete`, `command_status`, `vendor_event`, `event` (n'importe quel code), `opcode` et `params` construisent et lisent les octets.

Couvrez au minimum, comme le fait l'exemple :

- le téléchargement complet, en vérifiant les commandes envoyées (nombre, ordre, tailles, canal)
- le mode bootloader à la fin de chaque cas, si le chargeur l'utilise
- le firmware déjà en cours d'exécution
- un fichier manquant, et un fichier endommagé (dont rien n'est envoyé)
- une commande refusée (statut d'erreur), un contrôleur muet (expiration) et chaque attente qui peut expirer
- un transfert USB en échec, si le chargeur en utilise un

Les octets copiés de votre capture font les meilleures données de test. Lancez les tests avec :

```bat
cargo test -p bt-chips
```

## Étape 6 : l'intégrer à l'application {#step-6-hook-it-into-the-app}

Voici les fichiers à modifier, pour d'autres puces d'un fabricant que BlueCaster connaît déjà (MediaTek, Qualcomm) ou pour un nouveau fabricant.

- Pour un nouveau fabricant, le compilateur signale les `match` qui ont besoin de sa variante.
- Pour tout le reste, seule cette liste vous guide.
- Si le chargeur existant du fabricant fonctionne aussi pour la nouvelle puce, suivez uniquement les étapes des sections [Détection](#detection) et [Documentation](#docs).

### Une puce ou tout le fabricant ? {#one-chip-or-the-whole-vendor}

Un chargeur ne couvre généralement qu'une partie des puces d'un fabricant (le MT7925 mais pas le MT7935). Seules ces puces peuvent alors perdre le statut « non pris en charge » :

- Listez leurs VID:PID dans `LOADER_CHIPS` dans `crates/transport/bt-chips/src/chips.rs`, et laissez le fabricant dans `listed_chips_only()`.
- `chips::chip_supported(vendor, vid, pid)` et `chip_support_tag()` répondent alors adaptateur par adaptateur.
- En découlent : l'étiquette sur le nom de l'adaptateur, sa note sur l'écran **Adaptateur**, la proposition de WinUSB sur cet écran et l'avertissement « not implemented ».

Ne retirez un fabricant de `listed_chips_only()` que pour un chargeur qui couvre toutes ses puces (comme celui d'Intel).

{: .note }
Conservez les fins de ligne de chaque fichier : certains fichiers source utilisent CRLF, d'autres LF. Certains éditeurs et `sed -i` dans Git Bash les réécrivent sans le dire, et `cargo fmt` ne les rétablit pas. `git diff --stat` le révèle : un fichier modifié à quelques endroits apparaît avec toutes ses lignes modifiées. Reconvertissez alors le fichier (par exemple avec le sélecteur de fin de ligne de la barre d'état de VS Code) avant de valider.

### Détection {#detection}

Dans `crates/transport/bt-chips/src/chips.rs` :

1. `ChipVendor` : un nouveau fabricant reçoit une variante (avec une ligne de doc) et une branche dans `name()`. Pour tout fabricant, mettez à jour le commentaire de doc de l'enum (quels fabricants ont un chargeur) et la ligne de doc de la variante (« not supported »).
2. Certaines puces : leurs VID:PID dans `LOADER_CHIPS`, et un test dans le module du chargeur vérifiant que sa propre vérification de puce (ID de puce, version) accepte exactement ce que décrivent ces entrées. Tout le fabricant : retirez-le de `listed_chips_only()`.
3. `vendor_for_usb()` : les VID USB du fabricant.
   - Un VID utilisé aussi par d'autres fabricants doit être reconnu sous la forme `VID if pid == PID`, jamais en entier. Cela concerne les modules de portables sous le VID du fabricant du module (AzureWave 0x13D3, Foxconn 0x0489) et les VID partagés comme pid.codes 0x1209.
   - Avec chaque VID listé ici, `is_bluetooth_vendor_vid` traite aussi les périphériques de ce fabricant comme des adaptateurs Bluetooth.
   - Un VID:PID présent dans la table Realtek de BTstack ou dans `OEM_TABLE` (toutes deux dans `resolve_realtek_pid` de ce fichier) est pris pour du Realtek avant que `vendor_for_usb` soit interrogé. Vérifiez que le vôtre ne figure dans aucune des deux.
4. `company_name()` : le company ID du Bluetooth SIG renvoyé par Read Local Version, s'il n'y est pas encore.
5. Tests : `crates/transport/bt-chips/tests/chips.rs` (les VID:PID et l'étiquette).

### Ouverture de l'adaptateur {#opening-the-adapter}

- Les périphériques de classe Bluetooth (classe E0/01/01) s'ouvrent tels quels.
- Une puce qui annonce une classe constructeur (FF) dans sa ROM a aussi besoin de ses VID:PID dans `BUILTIN_VENDOR_CLASS` dans `crates/app/core/src/adapter.rs`. La ligne `usb.interfaces` du rapport de sonde indique la classe.

### Démarrage du chargeur {#starting-the-loader}

Faites comme Intel (cherchez `intel_loader`) :

6. `crates/stack/bt-host/src/lib.rs` :
   - Ajoutez un champ de `HostConfig` comme `intel_loader` dans `crates/stack/bt-config/src/lib.rs`, avec sa valeur par défaut dans `HostConfig::new`. Dans `bt-host`, ajoutez le champ à la déstructuration dans `BtHost::launch` et à la ligne de débogage.
   - Ajoutez le chargeur à `FirmwareLoader` et à `firmware_loader()` dans `crates/stack/bt-host/src/chip_setup.rs`, puis lancez-le dans `start_firmware_loader` (`app.rs`). Il s'exécute alors pour l'audio ordinaire comme pour le partage avec Windows, mais jamais sur le contrôleur de l'émulateur, qui n'est pas une vraie puce.
   - Un seul chargeur s'exécute par démarrage. Quand les indicateurs de deux fabricants sont activés (deux adaptateurs sous WinUSB), la première branche l'emporte : indiquez donc votre adaptateur avec `-u`, ou testez avec votre seul adaptateur sous WinUSB.
7. La fonction de démarrage, une pour chaque pile :
   - `crates/stack/bt-host/src/app.rs` : une fonction `start_<vendor>_loader` comme `start_mediatek_loader` (ajoutez `<vendor>` à la ligne `use crate::{...}` qui liste les chargeurs). Elle donne au chargeur `firmware_pick::reader(dir, adapter, <vendor>::SOURCE)` et appelle `start_loader`.
   - `crates/stack/bt-stack-host/src/firmware.rs` : une variante de `ChipFirmware` et sa branche dans `Firmware::loader`. `chip_firmware()`, dans `crates/app/core/src/stack.rs`, choisit la variante d'après le nouveau champ de `HostConfig`.
   - `family()`, dans `crates/transport/bt-chips/src/firmware_pick.rs` : une branche, pour que l'écran **Adaptateur** indique si le firmware est présent.
8. `crates/app/core/src/adapter.rs`, `configure()` :
   - Activez le champ quand un adaptateur du fabricant pour lequel `chips::chip_supported(a.vendor, a.device.vid, a.device.pid)` est vrai est sous WinUSB et n'est pas utilisé (comme `config.intel_loader`, avec le message de journal d'Intel « in use by another program » pour les autres).
   - Ajoutez le champ à `firmware_adapter()` et à la ligne de débogage `adapter:`.
   - L'avertissement « firmware loading for this chip is not implemented » juste en dessous suit déjà `chip_supported`.
9. `crates/app/core/src/service.rs`, `host_config()` : ajoutez le champ à la ligne de débogage.

### Ce qu'affiche la fenêtre {#what-the-window-shows}

10. `app/src/core/src/state.rs`, `vendor_note()` : une branche avec une nouvelle clé `firmware.vendor_<vendor>`, et son test.
    - Avant cette branche, la fonction renvoie `firmware.vendor_unsupported` pour les puces que `chip_supported` refuse : les autres puces du fabricant gardent ainsi cette note.
    - L'écran **Adaptateur** propose WinUSB à tout adaptateur dont la note n'est pas `firmware.vendor_unsupported`.
11. `app/lang/*.json` (les 12 langues, à la même ligne dans chacune) : la nouvelle clé, sur le modèle de celle d'Intel ("Intel adapter. …").
    - Quand le texte nomme un bouton ou un dossier, reprenez les termes de cette langue dans le même fichier (le bouton du dossier du firmware est `firmware.open_folder`).
12. `crates/app/ui-model/src/links.rs` : la page de firmware du fabricant (dans `LINKS`, `firmware_url()` et `vendor_firmware_url()`, comme le dossier linux-firmware d'Intel), pour que l'écran **Adaptateur** indique où trouver les fichiers. Ajoutez des tests dans le même fichier.
    - L'écran **Adaptateur** n'affiche la page que pour les adaptateurs dont la note n'est pas `firmware.vendor_unsupported` : les autres puces du fabricant ne la reçoivent donc pas.

### Documentation {#docs}

13. Le tableau de la section [Adaptateurs recommandés](setup#adapters) dans `docs/setup.md` et `docs/*/setup.md` (toutes les langues) : ajoutez une ligne comme celle de MediaTek.
    - La ligne nomme les puces couvertes, les fichiers de firmware et leur emplacement : le dossier du firmware (`%APPDATA%\BlueCaster\firmware`) ou son sous-dossier `<vendor>`.
    - Nommez les boutons de la fenêtre comme les nomme le `app/lang/*.json` de chaque langue : `ui.nav.adapter` pour l'écran **Adaptateur**, `firmware.open_folder` pour le bouton qui ouvre ce dossier.
    - Retirez ces puces de la ligne « Non pris en charge ».
    - Pour un nouveau fabricant, ajoutez aussi une ligne au tableau des étiquettes de la section [Autres fabricants](setup#other-vendors).
14. [Verified Hardware](hardware) (`docs/hardware.md`) une fois que quelqu'un a utilisé l'adaptateur.
15. Le tableau en haut de cette page (`docs/chip-support.md`, toutes les langues).

## Étape 7 : l'essayer sur l'adaptateur {#step-7-try-it-on-the-adapter}

1. Compilez à la racine du dépôt : `cargo build --release -p bluecaster-core-exe`.
2. Quittez l'application installée (depuis son icône de la zone de notification).
3. Lancez le cœur en ligne de commande avec une capture HCI :

   ```bat
   target\release\bluecaster-core.exe --cli -u 0e8d:7961 --scan 5 --hci-capture loader.pklg
   ```

4. Lisez le journal : il montre chaque étape. `loader.pklg` s'ouvre dans Wireshark avec chaque commande, événement et transfert de contrôle dans l'ordre.
5. Débranchez l'adaptateur (ou éteignez le PC) et recommencez. Le téléchargement doit fonctionner sur une puce à froid, et ne rien faire quand le firmware est déjà en cours d'exécution.

{: .note }
Avec plusieurs adaptateurs sous WinUSB, BlueCaster privilégie un adaptateur Realtek et applique la configuration de sa puce. En ligne de commande, `-u` limite BlueCaster à l'adaptateur indiqué. Dans la fenêtre, cliquez sur **Utiliser cet adaptateur** sur la carte de votre adaptateur.

Testez ensuite avec la fenêtre :

- Diffusez un moment vers un casque.
- Vérifiez que **Redémarrer le Bluetooth** et un rebranchement remettent tous deux l'adaptateur en marche.
- Pendant le démarrage de l'adaptateur, l'écran **Adaptateur** affiche l'état du chargeur sous l'état du Bluetooth (« chargement 42 % », ou un échec). En mode développeur, cet état reste affiché une fois l'adaptateur prêt, avec les noms de vos `step()` et le résultat.

## Étape 8 : ouvrir la pull request {#step-8-open-the-pull-request}

Avant de l'ouvrir, lancez ces vérifications à la racine du dépôt (voir [Compilation](building) pour l'installation). `cargo test` vérifie aussi votre modification de `links.rs` à l'étape 6 (point 12).

```bat
cargo fmt --all
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
python tools/check_lang.py
```

`pwsh ./build.ps1 -Test` compile BlueCaster et lance toutes ces vérifications.

- Clippy vérifie aussi les noms : une variante de `State` appelée `PatchState` échoue sur `enum_variant_names` ; appelez-la `Patch`.
- `check_lang.py` peut signaler des « long hints left » qui existaient avant votre modification. Seules les erreurs et les clés manquantes sont à corriger de votre côté.
- Les tests de la fenêtre utilisent des adaptateurs MediaTek et Qualcomm fictifs non pris en charge. Laissez-les tels quels.

Dans la pull request :

- Basez-la sur la branche `develop-v*` actuelle.
- Indiquez les adaptateurs testés (produit, VID:PID, puce), à froid et à chaud, et joignez un rapport de sonde et la capture HCI d'un téléchargement.
- Indiquez d'où viennent les informations du chargeur.
