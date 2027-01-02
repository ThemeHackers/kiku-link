---
title: Architecture
layout: default
parent: Accueil
nav_order: 4
---

# Architecture
{: .no_toc }

## Table des matières
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Vue d'ensemble {#overview}

BlueCaster apporte à Windows des codecs Bluetooth de haute qualité. Par défaut, BlueCaster utilise le pilote WinUSB fourni avec Windows. Vous n'avez donc pas besoin d'installer un pilote noyau à part.

- **Codecs** : LHDC V5, LDAC, aptX Adaptive, aptX HD, aptX Low Latency, aptX, Opus, AAC, SBC XQ et SBC, ainsi que LC3 via LE Audio.
- **Pile Bluetooth de Windows** : ne prend en charge que SBC, l'aptX classique et AAC (Windows 11 uniquement) pour A2DP. BlueCaster ajoute les autres.
- **Transport** : **BTstack + WinUSB** par défaut. Tout le code de BlueCaster s'exécute alors en mode utilisateur, sans signature de pilote.
  - Un pilote noyau propre à BlueCaster pour l'adaptateur est en cours de développement, comme option expérimentale du mode développeur. Ce pilote remplace WinUSB. Consultez la [note pour les développeurs](../driver-method-dev).
- **Langage** : BlueCaster est écrit en Rust depuis la version 2.0.
  - Les bibliothèques C qui ne peuvent pas être remplacées (BTstack et les encodeurs des codecs) sont compilées depuis les sources et appelées via de petites crates FFI.
  - Tout le reste est en Rust, y compris l'encodeur SBC.

## Processus {#processes}

BlueCaster s'exécute sous la forme de trois programmes au plus :

| Programme | S'exécute | Rôle |
|:--------|:-----|:-----|
| `bluecaster-core.exe` | Tant que BlueCaster fonctionne (démarré par la fenêtre, le menu Démarrer ou **Démarrer avec Windows**) | Bluetooth, capture et encodage audio, profils et paramètres, icône de la zone de notification et son menu, serveur IPC. `--cli` exécute ce même cœur depuis une console |
| `bluecaster.exe` | Uniquement tant qu'une fenêtre est ouverte (se termine 3 minutes après la fermeture de la dernière) | La fenêtre principale et le volet de la zone de notification (Rust, GPUI). Ne conserve aucun état propre |
| `bluecaster-driver.exe` | Le temps d'un changement de pilote ou d'une importation de clés, avec les droits administrateur (UAC) | Attribue WinUSB (ou le pilote propre à BlueCaster, expérimental) à un adaptateur, restaure le pilote précédent de l'adaptateur, ou lit les clés de liaison que le Bluetooth de Windows conserve pour un adaptateur (`windows-keys`), puis se termine. Gère aussi les câbles du pilote audio virtuel propre à BlueCaster ([`audio-cable`](../virtual-audio-driver-dev#commands-of-bluecasters-helper), expérimental) |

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
    ui["bluecaster.exe :<br>fenêtre et volet de la<br>zone de notification<br>(GPUI)"]
    src["Audio Windows :<br>bouclage système /<br>périphérique virtuel /<br>une application"]
    subgraph core["bluecaster-core.exe"]
        ctl["Menu de la zone de notification /<br>serveur IPC / CLI (--cli)"] --> svc["Service du cœur :<br>machine à états de la connexion,<br>choix du codec, profils,<br>reconnexion"]
        svc --> cap["Capture WASAPI"]
        cap -- PCM --> enc["Pipeline d'encodage"]
        enc --> bt["BTstack"]
    end
    ui <-->|"canal nommé<br>par utilisateur"| ctl
    src --> cap
    bt -->|"WinUSB (nusb)"| usb["Adaptateur Bluetooth USB<br>(pilote WinUSB)"]
    usb -. Bluetooth .-> hp["Casque / enceintes"]
    svc -->|UAC| drv["bluecaster-driver.exe (élevé) :<br>attribuer / restaurer le pilote de l'adaptateur,<br>lire les clés de liaison de Windows"]
    drv -->|SetupAPI| usb
```

- **Le cœur n'est pas un service Windows.**
  - Le cœur s'exécute comme un processus ordinaire de l'utilisateur connecté, car le bouclage WASAPI capture l'audio de la session de cet utilisateur.
  - Un mutex par session limite le cœur à une seule instance. Relancer le cœur ouvre la fenêtre.
  - Seule exception : le [service BlueCaster](integration#the-service-pipe), un prototype du mode développeur pour les claviers et souris Bluetooth sur l'écran de connexion. Le service exécute le cœur, et un agent dans la session de l'utilisateur capture et lit l'audio.
- **La zone de notification appartient au cœur.**
  - Le menu du clic droit sur l'icône (ouvrir, appareils, actions sur la diffusion et l'adaptateur, quitter) s'ouvre immédiatement, sans démarrer la fenêtre.
  - Un clic gauche ouvre le volet ou la fenêtre principale, selon les Paramètres.
- **La fenêtre ne fait qu'afficher l'état.**
  - La fenêtre reçoit un instantané de l'état du cœur, puis chaque modification.
  - La fermeture de la fenêtre, ou son plantage, n'arrête pas l'audio.
  - Fermer la fenêtre ne fait que la masquer : la rouvrir depuis la zone de notification est donc instantané.
- **Linux et macOS diffèrent de Windows.**
  - Sous Linux, le cœur n'affiche son icône que si le bureau possède une zone de notification. Un clic sur l'icône ouvre la fenêtre. Ni l'icône ni la fenêtre n'ont encore été testées sur un vrai bureau Linux.
  - Sous Wayland, c'est le bureau qui décide si une fenêtre peut passer au premier plan. Lors d'un clic sur l'icône, le cœur transmet à la fenêtre l'autorisation du bureau (un jeton d'activation). Si le bureau ne fournit pas de jeton, la fenêtre peut rester derrière les autres.
  - Sous macOS, la fenêtre a une icône dans la barre des menus au lieu de l'icône de zone de notification. Sur ce système, quitter BlueCaster arrête aussi le cœur.
  - Sous macOS, le processus de la fenêtre affiche les notifications du cœur et enregistre les raccourcis clavier, car macOS réserve ces deux fonctions aux applications. Le lancement à l'ouverture de session, les notifications et les raccourcis clavier n'ont pas encore été testés sur un Mac.
  - Sans `--cli`, `bluecaster-core` reste en cours d'exécution, et d'autres programmes le contrôlent par son socket.
  - Un seul cœur peut détenir le socket. Si vous démarrez un second cœur, il signale que BlueCaster est déjà en cours d'exécution.
  - `bluecaster-core --quit`, Ctrl+C et `SIGTERM` arrêtent le flux, libèrent l'adaptateur et suppriment le socket.
- **La ligne de commande utilise le même cœur.** `bluecaster-core.exe --cli` exécute le cœur sans zone de notification ni IPC. Le test avec l'émulateur utilise ce mode.

## Transport : BTstack + WinUSB {#transport-btstack--winusb}

BlueCaster contourne entièrement la pile Bluetooth de Windows et communique directement avec un adaptateur Bluetooth USB.

- **WinUSB** : le pilote USB générique signé par Microsoft.
- **BTstack** : une pile Bluetooth à code source disponible (licence non commerciale). BTstack implémente HCI, L2CAP, AVDTP et A2DP en mode utilisateur.

**Avantages** :
- Aucun coût de signature de pilote
- Pas besoin du mode de signature de test
- Pas besoin de désactiver le Secure Boot
- Tout le code s'exécute en mode utilisateur (débogage plus facile)

**Contreparties** :
- Nécessite un adaptateur Bluetooth USB dédié (distinct du Bluetooth intégré de Windows)
- Tant que l'adaptateur utilise WinUSB, le Bluetooth de Windows ne peut pas s'en servir, sauf via le [partage avec Windows](../shared-radio-dev) (expérimental, mode développeur)
- L'adaptateur USB trouve les appareils par une recherche (GAP inquiry), ou l'utilisateur saisit l'adresse d'un appareil à la main

**Fonctionnement** :
1. L'utilisateur attribue WinUSB à un adaptateur Bluetooth USB, dans l'application (**Adaptateur > Remplacer par le pilote WinUSB**, voir [Attribution du pilote](#driver-assignment)) ou avec Zadig
2. La crate `hci-transport` ouvre l'adaptateur via WinUSB avec `nusb` et le connecte à BTstack comme transport HCI

```mermaid
sequenceDiagram
    participant App as BlueCaster (BTstack)
    participant Ad as Adaptateur USB
    participant Sink as Casque
    App->>Ad: Ouverture via WinUSB,<br>reset / init HCI
    opt L'adaptateur a besoin d'un firmware
        App->>Ad: Envoi du firmware
    end
    App->>Sink: Connexion ACL
    Note over App,Sink: SSP Just Works à la première connexion<br>(clé de liaison enregistrée)
    App->>Sink: Canal L2CAP, PSM 0x0019<br>(signalisation AVDTP)
    App->>Sink: AVDTP DISCOVER / GET_CAPABILITIES
    Sink-->>App: Stream endpoints et codecs
    App->>Sink: SET_CONFIGURATION<br>(codec choisi), OPEN, START
    loop Pendant la diffusion
        App->>Sink: Paquets média AVDTP sur L2CAP
    end
```

### Étapes de récupération USB {#usb-recovery-steps}

Le transport USB conserve les étapes de récupération dont les vrais adaptateurs avaient besoin en v1. La session suivante trouve ainsi un contrôleur au repos :

- Réinitialise les pipes d'événements et ACL à l'ouverture de l'adaptateur
- Retente une lecture d'événement échouée
- Applique un délai d'expiration aux commandes HCI
- Envoie HCI Reset à la fermeture de l'adaptateur, sauf à un contrôleur encore dans son bootloader

### La pile propre à BlueCaster sur USB {#bluecasters-own-stack-on-usb}

La pile propre à BlueCaster (`bt-stack-host`) utilise le même transport USB. C'est la seule pile disponible hors de Windows. Sous Windows, la variable d'environnement `BLUECASTER_STACK=rust` sélectionne cette pile pour le développement.

- **Linux** : Le transport reprend l'adaptateur au pilote Bluetooth du noyau via usbfs, et rend l'adaptateur à ce pilote à la fermeture. Le micro du casque utilise des transferts isochrones. La copie de `nusb` incluse dans BlueCaster en ajoute la prise en charge.
- **macOS** : Le transport accède à l'adaptateur via IOKit. Le micro du casque utilise des transferts isochrones, comme sous Linux. Le micro n'a pas encore été testé avec un adaptateur.
- **Firmware** : `bt-stack` exécute les chargeurs de puce de `bt-chips` avant de configurer le contrôleur. `realtek_common` couvre la plupart des puces Realtek (RTL8761B et autres). `bt-stack` refuse les puces Realtek qui n'ont pas de chargeur.
- **Ordre des paquets** : Les événements et les données ACL arrivent sur des endpoints USB différents. Ils peuvent donc arriver dans le désordre. `bt-engine` retient les données d'une nouvelle liaison jusqu'à l'arrivée de l'événement qui annonce cette liaison.
- **LE Audio** : `bt-stack-host` prend aussi en charge la lecture en LE Audio, les diffusions Auracast et les appareils auditifs (ASHA). L'outil Récepteur LE Audio y fonctionne aussi. Pour l'instant, cette partie n'a fonctionné qu'avec l'émulateur. `bt-engine` reconnaît les données ISO reçues sur le pipe bulk au handle de leur flux.

### La pile propre à BlueCaster via le pilote Bluetooth du noyau (Linux) {#bluecasters-own-stack-over-the-kernels-bluetooth-driver-linux}

Sur ce chemin, le pilote Bluetooth du noyau garde l'adaptateur et charge son firmware. BlueCaster échange des paquets HCI avec le contrôleur par un socket HCI brut en mode canal utilisateur. Ce mode donne à un seul programme l'usage exclusif du contrôleur.

- **Programme d'aide** : L'ouverture du canal exige `CAP_NET_ADMIN`. Seul `bluecaster-hci-open` possède cette capacité. Le cœur démarre le programme d'aide avec une extrémité d'une paire de sockets comme entrée standard. Le programme d'aide éteint le contrôleur, ouvre le canal, abandonne la capacité, transmet le socket au cœur, puis se termine. `hci-open-proto` définit les arguments du programme d'aide et ses réponses au cœur.
- **Firmware** : `bt-stack` n'exécute pas les chargeurs de puce. Les puces Realtek fonctionnent donc aussi.
- **Paquets** : Chaque lecture et chaque écriture transporte un paquet entier. Le socket refuse les paquets ACL de plus de 1023 octets de données. `bt-engine` maintient donc les paquets sous cette limite.
- **Non pris en charge** : Les liaisons vocales. Le noyau accepte les paquets, mais ne les envoie pas à l'adaptateur.
- **Restitution** : À la fermeture du socket, même après un plantage, le noyau rend le contrôleur au système, éteint. Lors d'une sortie normale, BlueCaster réinitialise d'abord le contrôleur. Après un plantage, les casques connectés restent connectés jusqu'à ce que le contrôleur soit rallumé.

Le groupe de tests `hci-socket` de `bluecaster-emu-test` vérifie ce chemin avec un adaptateur USB virtuel dans le noyau. Le groupe `usb` utilise le même adaptateur virtuel pour tester les liaisons vocales sur usbfs.

### Choix entre les deux chemins (Linux) {#choosing-between-the-two-paths-linux}

Dans `bluecaster-core`, `adapter_way` répertorie chaque adaptateur physique une seule fois et décide comment l'ouvrir. L'ID d'instance permet de rapprocher un contrôleur du noyau de son périphérique USB. Un contrôleur intégré qui n'est pas relié en USB ne peut utiliser que le pilote du noyau.

- **Automatique** : BlueCaster ouvre l'adaptateur directement s'il a accès au périphérique USB et que la puce n'a pas besoin de firmware. Si la puce a besoin d'un firmware, BlueCaster passe par le pilote du noyau, qui l'a déjà chargé. Les chargeurs de BlueCaster n'ont pas encore été testés sur du matériel réel. Si un seul chemin fonctionne, BlueCaster utilise celui-ci.
- **Imposé** : Le paramètre `adapter_way` (`direct` ou `system`) ou l'option `--adapter-way` impose un chemin. `--hci-socket hci0` ignore ce choix et ouvre ce contrôleur par le pilote du noyau.
- **Aucun chemin utilisable** : La liste des adaptateurs en affiche la raison, et le démarrage d'un flux échoue avec le même message.
- **Rebranchement** : BlueCaster refait ce choix à chaque démarrage de la pile. L'adaptateur est mémorisé par son ID d'instance, car le noyau peut attribuer un autre numéro au contrôleur.
- **Échec du chargement du firmware** : BlueCaster vérifie la présence des fichiers de firmware avant de choisir un chemin. Si le chargement échoue ensuite, BlueCaster ne passe pas à l'autre chemin.

## Structure des crates {#crate-structure}

Le code forme un seul workspace Cargo (`Cargo.toml` à la racine du dépôt).

- **Bibliothèques** : `crates/<layer>/<crate>`, un dossier par couche.
- **Programmes** : `app/src/core`, `app/src/ui`, `app/src/driver` et `app/src/hci-open`.
- La crate `aptx-adaptive`, intégrée au dépôt, est une dépendance par chemin de `codec-aptx-adaptive` et reste hors du workspace.
- Seules les crates `*-sys` (y compris `win-sys`) et les crates tierces de `crates/vendored` peuvent contenir du code `unsafe`. La CI vérifie cette règle.

Le son traverse les couches dans cet ordre : audio → codecs → processing → profiles → stack → transport. Aujourd'hui, `cargo tree` confirme ces règles :

- Les crates de transport ne dépendent pas de la pile (`btstack-sys`, `bt-host`).
- Les crates de processing ne dépendent pas non plus de la pile.
- `vendor-control` ne dépend pas non plus de la pile. Il ne communique avec un appareil connecté qu'à travers les traits de `link-api`, que les deux piles implémentent.
- `bluecaster-core` n'appelle lui aussi la pile en cours d'exécution qu'à travers `bt-api`. `bt-config` contient la configuration avec laquelle une pile démarre. Seul `stack.rs` nomme une pile : `bt-host` sous Windows, ou `bt-stack-host`, la pile propre à BlueCaster. Les fichiers de clés viennent de `bt-store` et la capture HCI de `bt-hci`.
- La pile ne dépend d'aucun encodeur et ne connaît aucun codec. Une pile reçoit ses stream endpoints et chaque configuration par `bt-api`, sous forme d'informations de codec brutes, et transmet de la même façon les capacités d'un appareil.
- La pile ne dépend d'aucune crate qui appelle le système d'exploitation, même indirectement. Au démarrage, le cœur fournit à la pile son transport sous la forme du trait `TransportSource` de `bt-hci`.

Les flèches pleines vont d'une crate vers les crates qu'elle utilise.

```mermaid
flowchart LR
    core["bluecaster-core"] --> api["bt-api / link-api<br>(traits)"]
    vendor["vendor-control"] --> api
    host["bt-host<br>(BTstack)"] -.->|"implémente"| api
    own["bt-stack-host<br>(pile propre)"] -.->|"implémente"| api
    own --> run["bt-stack"]
    run --> eng["bt-engine"] --> proto["bt-proto"]
    host --> mq["media-queue"]
    run --> mq
    pipe["pipeline"] --> mq
    host --> hci["bt-hci<br>(TransportSource)"]
    run --> hci
    usb["hci-transport"] -.->|"implémente"| hci
```

D'autres dépendances ne suivent pas encore cet ordre. Par exemple, `auracast` utilise `bt-api`, de `stack`.

Le code qui appelle le système d'exploitation reste dans la couche dont il relève :

- la couche platform
- les crates de périphériques de la couche audio (`audio-capture`, `audio-render`, `audio-devices`)
- `pcm-link`, la mémoire que deux processus partagent pour l'audio
- `hci-transport`, la connexion à l'adaptateur
- `input-helper`, qui transmet à Windows les saisies du clavier et de la souris
- les programmes de `app/src`, et `ui-host`, qui fait partie du programme de la fenêtre

Les autres crates obtiennent ce dont elles ont besoin du système d'exploitation par un hook ou un trait. Une crate chargée de cette partie du système en fournit l'implémentation. Au démarrage, `bluecaster-core.exe` transmet au cœur une implémentation de `os-api`, avec laquelle le cœur installe la plupart des hooks (`os_hooks`).

`python tools/check_layers.py` vérifie ces règles, y compris dans la CI. Le script indique chaque exception et sa raison.

| Dossier | Crate | Rôle |
|:--|:--|:--|
| `crates/audio` | `audio-capture` | Capture WASAPI (crate `wasapi`) : bouclage système, périphérique virtuel, une application (bouclage de processus), câble virtuel propre à BlueCaster ; sous Linux, capture PipeWire (crate `pipewire`) : périphérique de sortie par défaut, périphérique de sortie propre à BlueCaster, une application ; sous macOS, capture Core Audio (crate `cpal`) : un périphérique de sortie ou d'entrée, une application ; liste des applications, signal de test, réouverture d'une source qui s'est arrêtée (`supervise`) |
| `crates/audio` | `audio-render` | Lecture : le micro du casque et la musique de l'outil récepteur A2DP sur un périphérique de sortie (WASAPI, Core Audio ou PipeWire), le périphérique micro propre à BlueCaster sous Linux, fichiers WAV, signaux de test sur une deuxième sortie |
| `crates/audio` | `audio-devices` | Les périphériques audio du système : listes des périphériques, périphérique par défaut, volume de sortie, volume par application (Mélangeur de volume, Windows et Linux uniquement) |
| `crates/audio` | `audio-driver-proto` | Les messages entre l'application et le pilote audio virtuel de BlueCaster |
| `crates/audio` | `pcm-link` | PCM entre deux processus : un anneau sans verrou en mémoire partagée et un événement de réveil |
| `crates/audio` | `resample` | Convertit la fréquence d'échantillonnage du son en continu sur les systèmes dont l'API audio ne le fait pas. La conversion est à bande limitée et peut s'exécuter sans risque dans un callback audio |
| `crates/audio` | `test-signal` | Signaux de test pour les mesures (tonalité, balayage, bruit, clics) et leurs fichiers WAV |
| `crates/codecs` | `ldac-sys`, `openaptx-sys`, `fdkaac-sys`, `lhdcv5-sys`, `opus-sys`, `ssc-sys`, `lc3-sys` | Compilent les encodeurs C et les exposent ; une crate par bibliothèque, pour que chaque licence reste séparée |
| `crates/codecs` | `ldacdec-sys`, `lhdcv5-dec-sys` | Compilent les décodeurs LDAC et LHDC V5 de l'outil récepteur A2DP et les exposent |
| `crates/codecs` | `sbc-voice-sys` | Compile les codecs fournis avec BTstack, à part de la pile : le décodeur SBC, l'encodeur et le décodeur mSBC, le masquage des paquets CVSD perdus |
| `crates/codecs` | `a2dp-caps` | Les codecs A2DP et les types de leur négociation, sans encodeur : la table des codecs (`CodecKind`), le format des Codec Information de SBC et AAC, le trait `Negotiate` avec l'`Offer` qu'il lit, la configuration, les réglages du mode développeur |
| `crates/codecs` | `codec-api` | Le contrat des encodeurs : le trait `Encoder` avec ses types de configuration et d'erreur, et le trait `Codec` des descripteurs ; rien de propre à un seul codec |
| `crates/codecs` | `codec-sbc`, `codec-aac`, `codec-aptx`, `codec-aptx-adaptive`, `codec-ldac`, `codec-lhdcv5`, `codec-opus`, `codec-ssc`, `codec-lc3`, `codec-g722` | Une crate par famille de codecs : son encodeur et, pour une famille A2DP, aussi le code qui lit ses Codec Information (toujours inclus) et les descripteurs de ses codecs (`Codec`). L'encodeur SBC est un portage en Rust de celui de Bluedroid, aussi pour SBC XQ et FastStream ; G.722 est écrit en Rust ; les autres encodeurs sont des enveloppes sûres |
| `crates/codecs` | `codec` | Le registre : fournit la négociation et le descripteur de chaque codec (`codec::negotiation`, `codec::descriptor`), crée son encodeur, garde ce qu'un appareil propose (`codec::caps::RemoteCaps`) et choisit le codec. Chaque famille de codecs a une feature qui inclut son encodeur. Sans cette feature, BlueCaster reconnaît toujours le codec dans ce que propose un appareil, mais ne l'utilise jamais |
| `crates/codecs` | `aptx-adaptive` | L'encodeur aptX Adaptive en Rust (intégré au dépôt depuis AKS-Logic/aptx-adaptive-linux, MIT) |
| `crates/codecs` | `le-game-codec` | Mode jeu : le codec de jeu des dongles LE Audio pour le jeu, avec un encodeur et un décodeur |
| `crates/codecs` | `a2dp-sink` | La partie réception de l'outil récepteur A2DP : dépaquette et décode ce qu'envoie une source |
| `crates/processing` | `pipeline` | Anneaux PCM, conversion de format, downmix, encodage, charges utiles média, cadencement, ABR |
| `crates/processing` | `media-queue` | Transmet le son encodé des threads d'encodage à la pile : l'anneau des paquets média, les files de SDU LE Audio, les statistiques de la liaison |
| `crates/processing` | `le-stream` | Ce que partagent les threads d'encodage et le code LE Audio : la configuration d'un flux (canaux, codec et timing) et la file du son encodé entre les deux |
| `crates/processing` | `multi-output` | Envoie une capture vers plusieurs sorties : les délais qui gardent les sorties synchronisées, une paire avec une sortie par oreille, le partage du débit |
| `crates/processing` | `chain-api` | Le contrat des modules de traitement audio : un trait pour le traitement spatial avant la répartition de l'audio entre les sorties, un autre pour le traitement d'une seule sortie, et un moyen de changer les réglages pendant la lecture |
| `crates/processing` | `spatial-matrix` | Le mélangeur matriciel (mode développeur), premier module spatial : mélange les canaux de la source pour chaque sortie et applique le retard, la polarité, l'égaliseur et le crossover de cette sortie |
| `crates/processing` | `dsp`, `speaker-layout` | Égaliseur, noise gate et limiteur ; le haut-parleur de chaque canal et le mixage en stéréo |
| `crates/profiles` | `le-audio` | LE Audio : la logique sans BTstack ni Windows (assigned numbers, LTV, PDU PACS / ASCS, préréglages, modèles CSIP / VCP / MCP / CCP) |
| `crates/profiles` | `auracast` | Diffusions Auracast : la configuration et le volume d'une diffusion, le 5.1 envoyé par deux adaptateurs, l'assistant qui demande aux récepteurs de lire la diffusion |
| `crates/profiles` | `voice-link` | Le son du micro du casque : la capture mixée en mono pour le sens montant et les codecs vocaux CVSD / mSBC / LC3-SWB sur les charges SCO. `audio-render` joue le micro sur le périphérique de sortie choisi ou, sous Linux, le propose aux applications comme périphérique d'entrée |
| `crates/profiles` | `lan-audio` | Liaison audio entre PC : du PCM d'un PC à un autre sur le réseau local, appairé et chiffré |
| `crates/profiles` | `hid-types`, `hid-input`, `hid-bridge`, `input-helper` | Claviers et souris : les rapports HID sont décodés en événements de touche et de souris. Un processus d'aide dans la session de l'utilisateur les transmet à Windows. `hid-types` contient les types d'entrée que `bt-api` utilise. `hid-bridge` présente à Windows les manettes de jeu et les pavés tactiles comme des périphériques USB. |
| `crates/profiles` | `link-api` | Comment le code situé au-dessus de la pile communique avec un appareil connecté : un trait chacun pour RFCOMM, L2CAP, GATT et SDP, et leurs types de données. `bt-api` contient aussi tout cela |
| `crates/profiles` | `vendor-control` | Les protocoles de contrôle propres aux fabricants de casques (contrôle du bruit, égaliseur, multipoint, batterie, réglages du codec) sur RFCOMM, L2CAP classique et GATT |
| `crates/stack` | `btstack-sys` | Compile BTstack avec `cc` (MSVC), déclarations FFI écrites à la main et enveloppes sûres, `btstack_config.h`. BTstack ne peut être appelé que sur le thread de sa boucle d'exécution : le jeton `Stack`, `!Send`, l'impose |
| `crates/stack` | `bt-host` | Exécute BTstack sur son propre thread, piloté par des commandes et des événements typés : GAP, A2DP Source, AVRCP, SDP, canaux RFCOMM pour le relais (`rfcomm.*`), services SDP d'un appareil, AFH, exécution des chargeurs de puce, de la sonde de puce et des scripts de puce de `bt-chips`, LE Audio (`le/`) |
| `crates/stack` | `bt-config` | Ce qui sert à démarrer une pile, sans la pile : `HostConfig`, le nom de l'adaptateur, la politique de canaux AFH, le délai d'abandon des paquets média |
| `crates/stack` | `bt-api` | L'API indépendante de la pile pour le code situé au-dessus : un trait par rôle (le flux A2DP, le volume et les boutons, la liaison vocale, LE Audio, les diffusions, les appareils auditifs, les claviers et souris, l'appairage, la recherche d'appareils, RFCOMM, L2CAP, GATT, SDP), leurs types de données, et les stream endpoints A2DP sous forme d'informations de codec brutes. `bt-host` (`BtHost`) et `bt-stack-host` (`StackHost`) implémentent ces traits |
| `crates/stack` | `bt-store` | Les fichiers d'appairage : clés de liaison, liaisons LE, clés LE reprises de Windows, ensembles coordonnés, cache GATT et descripteurs HID. La pile les utilise pendant qu'elle fonctionne, et le cœur les modifie lorsque la pile est arrêtée |
| `crates/stack` | `bt-stack-host` | La pile propre à BlueCaster derrière `bt-api` : la politique de connexion, les clés de liaison, les événements et les lignes du journal |
| `crates/stack` | `bt-stack` | Exécute `bt-engine` sur son propre thread, avec le transport, la capture HCI, les minuteurs et la file média. Exécute d'abord les chargeurs de puce de `bt-chips`. Exécute aussi la sonde de puce et les scripts de puce |
| `crates/stack` | `bt-engine` | Les machines à états de la pile propre à BlueCaster, sans E/S, ni threads, ni horloge : HCI, liaisons ACL, L2CAP, SDP, source et récepteur AVDTP, AVRCP, RFCOMM, HFP, hôte HID, et LE avec un client GATT, l'appairage et les flux ISO |
| `crates/stack` | `bt-proto` | Encode et analyse les paquets Bluetooth pour `bt-engine` : HCI, L2CAP, SDP, AVDTP, AVRCP, RFCOMM, HFP, ATT, SMP, RTP. Ne conserve aucun état |
| `crates/transport` | `bt-hci` | Le contrat entre la pile et ses transports HCI : les paquets, les requêtes de contrôle USB, le retour vers la pile ; la capture HCI (`.pklg`) |
| `crates/transport` | `hci-transport` | HCI sur USB (« H2 ») avec `nusb` (WinUSB, IOKit sous macOS, usbfs sous Linux) ou via le pilote Windows propre à BlueCaster, H4 sur TCP vers un contrôleur virtuel (`tools/bluecaster-emu`) et, sous Linux, HCI sur le socket brut qu'ouvre `bluecaster-hci-open`. Partage aussi un adaptateur avec la pile Bluetooth du système (`shared`, expérimental) |
| `crates/transport` | `bt-chips` | La mise en route du contrôleur avant l'initialisation HCI : les chargeurs de puce (`bringup`), la recherche du firmware, la sonde de puce et les scripts de puce, la détection des puces |
| `crates/transport` | `hci-socket-sys` | Les appels système Linux qui reprennent un contrôleur au pilote Bluetooth du noyau : ouvrir le socket, éteindre le contrôleur, lier le socket. Utilisé par `bluecaster-hci-open` et par le récepteur de test `bluecaster-sink` |
| `crates/transport` | `hci-open-proto` | Les arguments que le cœur passe à `bluecaster-hci-open`, et les réponses du programme d'aide |
| `crates/transport` | `driver-proto` | Les messages entre l'application et le pilote USB propre à BlueCaster |
| `crates/transport` | `driver-logic` | Ce que le pilote USB propre à BlueCaster décide sans appeler Windows, afin de pouvoir le tester sans le kit de développement de pilotes. Seul le pilote l'utilise |
| `crates/transport` | `driver-info` | Ce que Windows sait d'un adaptateur USB et de son pilote, sous forme de simples données : le périphérique avec ses identifiants et son état, les INF des paquets de pilotes, les paquets générés par un outil comme Zadig, le pilote installé. `win-sys` lit ces données ; `bt-chips` et le cœur les exploitent |
| `crates/platform` | `win-sys` | API Win32 sans bibliothèque Rust : MMCSS, le périphérique audio par défaut (IPolicyConfig), l'API WLAN (AFH), les notifications d'alimentation, la clé Run, les touches multimédias, la DACL du canal nommé, l'élévation, l'attribution du pilote WinUSB (SetupAPI) et le Bluetooth propre à Windows (ses radios, ses appareils associés et ses clés de liaison) |
| `crates/platform` | `mac-sys` | API macOS sans bibliothèque Rust sûre : l'ordonnancement des threads audio, le mode de connexion d'un périphérique audio, son volume, le périphérique par défaut, les notifications de changement de périphériques, l'horloge partagée, la veille et la reprise, la source d'alimentation, la version de macOS, le temps processeur et les threads du processus, la désactivation d'App Nap pour le processus, les canaux Wi-Fi, l'icône de la barre des menus, la couleur d'accentuation, les applications qui enregistrent, les taps qui enregistrent le son d'une application ou d'un périphérique, les notifications de l'application, les raccourcis clavier actifs dans toutes les applications, ainsi que l'appui sur les touches multimédias. Vide sur les autres systèmes |
| `crates/platform` | `linux-sys` | Services Linux sans bibliothèque Rust sûre : augmente la priorité des threads audio (avec RealtimeKit via D-Bus ou par des appels directs au noyau) et utilise D-Bus pour la veille et la reprise, les appareils associés au système, les lecteurs multimédias, les notifications du bureau, l'icône de la zone de notification et les fréquences Wi-Fi (auprès de NetworkManager). Vide sur les autres systèmes |
| `crates/platform` | `os-api` | Ce dont le cœur a besoin de la part du système d'exploitation, avec un trait par rôle (fichiers chiffrés, adaptateurs USB, Bluetooth de Windows, Wi-Fi, alimentation, informations système, processus, saisie, noms), et les types de données associés |
| `crates/platform` | `os-host` | Implémente les traits de `os-api` : avec `win-sys` sous Windows, avec `mac-sys` sous macOS, et avec `linux-sys`, le noyau et D-Bus sous Linux |
| `crates/platform` | `ipc` | Les types du protocole partagés par le cœur et la fenêtre (serde ; types TypeScript générés avec `ts-rs`), le découpage des messages en trames, et le socket de domaine Unix pour Linux et macOS |
| `crates/platform` | `service-trust` | Interroge Windows sur le service BlueCaster et vérifie qu'un canal appartient bien au service |
| `crates/platform` | `session-host` | Exécute le travail lié à la session (listes de périphériques, capture, lecture) derrière une seule façade, `SessionHost`, soit dans le processus du cœur, soit dans l'agent de session (`--session-agent`) via un canal nommé |
| `crates/platform` | `extern-version` | Vérifie à la compilation que chaque bibliothèque de `extern/` est au commit indiqué dans `extern/versions.txt` |
| `crates/app` | `bluecaster-core` (répertoire `core`) | La machine à états, les reconnexions, la veille / reprise, les profils, les paramètres et la migration depuis la v1, la synchro du volume, la coupure de la sortie, la recherche de mises à jour, le téléchargement du firmware Realtek, le client du test avec récepteur, les statistiques |
| `crates/app` | `ui-model` | La logique de la fenêtre sans la fenêtre : l'état du cœur tel que la fenêtre le voit, les traductions, la mise en forme et les règles des écrans. Un simple `cargo test` couvre l'ensemble |
| `crates/app` | `ui-host` | Le travail du processus de la fenêtre hors interface : la connexion au cœur, les mises à jour depuis l'application (signatures vérifiées avec `minisign-verify`), le module complémentaire de service, la gestion de l'instance unique et le journal. Hors de Windows, il n'y a pas de module complémentaire de service, et les mises à jour sont annoncées mais pas installées |
| `crates/vendored` | `nusb`, `gpui-pre-windows`, `accesskit-windows` | Crates tierces modifiées par BlueCaster, utilisées à la place de leurs versions de crates.io |
| `app/src` | `bluecaster-core-exe` (`app/src/core`) | `bluecaster-core.exe` : cœur, zone de notification (`tray-icon` sur une boucle d'événements `tao`, D-Bus sous Linux), serveur IPC, `--cli` |
| `app/src` | `bluecaster-ui` (`app/src/ui`) | `bluecaster.exe` : les écrans, les contrôles et le thème, construits sur GPUI (`gpui-kit`), et la fenêtre du volet de la zone de notification. Sous macOS, la fenêtre a une icône dans la barre des menus (`os/macos`) et il n'y a pas de volet ; `os/windows` et `os/portable` contiennent le code qui diffère |
| `app/src` | `bluecaster-driver` (`app/src/driver`) | `bluecaster-driver.exe` : le programme d'aide exécuté avec élévation. Ses commandes `audio-cable` utilisent le crate `audio-cables` de l'espace de travail du pilote audio (`drivers/bluecaster-audio/cables`) |
| `app/src` | `bluecaster-hci-open` (`app/src/hci-open`) | Le programme d'aide Linux qui reprend un contrôleur au pilote Bluetooth du noyau pour le cœur. Pour un adaptateur partagé, il ouvre aussi le nœud de périphérique du noyau destiné aux contrôleurs virtuels |

## Trajet audio et threads {#audio-path-and-threads}

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    out["Sortie audio du système<br>(bouclage / périphérique virtuel / une application)"]
    out --> cap["thread capture :<br>WASAPI, piloté par événements<br>(généralement float32, 44.1–96 kHz)"]
    cap -->|"anneau sans verrou (PCM)"| enc["thread encode :<br>conversion, downmix, encodeur,<br>charge utile média + en-tête RTP, ABR"]
    enc -->|"anneau sans<br>verrou (paquets)"| stack["thread bt-runloop : BTstack → AVDTP → L2CAP → HCI"]
    stack --> usb["hci-transport → WinUSB → adaptateur Bluetooth USB → radio"]
    usb -.-> hp["Casque / enceintes"]
```

| Thread | Priorité | Travail |
|:-------|:---------|:-----|
| capture | MMCSS « Audio » | Lit WASAPI ; comble les passages silencieux par du silence |
| encode | MMCSS « Pro Audio » | Convertit le PCM dans le format d'entrée de l'encodeur, encode des blocs d'encodeur complets (le reste attend le tour suivant) et regroupe les trames en charges utiles média, par tours d'environ 10 ms, pour que les paquets partent régulièrement |
| bt-runloop | -- | La boucle d'exécution de BTstack ; envoie un paquet en file d'attente dès que L2CAP le permet. À chaque mise en file d'un paquet, la file d'envoi (64 paquets) abandonne les paquets qui ont attendu 100 ms (350 ms quand l'adaptateur n'abandonne pas de paquets), les plus anciens d'abord. Seuls les paquets du canal média sont abandonnables (flushable) : l'adaptateur abandonne celui qu'il n'a pas pu livrer en 100 ms |
| USB | -- | Transferts WinUSB : trois lectures en cours sur chaque pipe IN (événements, données ACL), un écrivain pour les commandes et un pour les données ACL (jusqu'à 8 transferts en cours) |
| core | Normale | Machine à états, IPC (tokio ; les files du relais RFCOMM par connexion), paramètres, statistiques (4 Hz), recherche de mises à jour |

- **Ni allocation ni verrou** : une fois un flux lancé, le trajet audio n'alloue aucune mémoire et ne prend aucun verrou.
- **Statistiques** : des compteurs atomiques que le cœur lit quatre fois par seconde.
- **Accès à BTstack** : BTstack n'est pas thread-safe. Les autres threads lui envoient donc des commandes, qui s'exécutent sur le thread bt-runloop.

### Priorité des threads sous Linux {#thread-priority-on-linux}

Le tableau ci-dessus indique les priorités sous Windows. Sous Linux, chaque thread audio demande une priorité plus élevée à son démarrage. `linux-sys` essaie ces méthodes dans l'ordre et utilise la première qui fonctionne :

1. Une priorité temps réel accordée par RealtimeKit, un service système présent sur la plupart des environnements de bureau. RealtimeKit ne fonctionne que pour les utilisateurs connectés directement sur l'ordinateur, pas via SSH.
2. Une priorité temps réel définie directement. Cette méthode fonctionne pour root et pour les utilisateurs dont la limite (`ulimit -r`) le permet.
3. Une valeur nice de -11 accordée par RealtimeKit.
4. La même valeur nice définie directement, si la limite de l'utilisateur (`ulimit -e`) le permet.

Si toutes les méthodes échouent, le thread garde sa priorité normale. Le journal indique chaque résultat une seule fois.

| Threads | Priorité temps réel |
|:--------|:-------------------|
| Encode, pile Bluetooth, transferts USB, socket HCI | 20 |
| Capture (comble seulement les passages silencieux), signal de test, son reçu d'un autre PC | 15 |
| Threads réseau de la liaison audio entre PC | Aucune, seulement une valeur nice |

- **Le son capturé** arrive sur un thread de PipeWire. PipeWire définit la priorité de ce thread.
- **Threads incontrôlés** : si un thread temps réel occupe le processeur pendant 150 ms sans pause, `linux-sys` ramène tous les threads audio de BlueCaster à la priorité normale. Le son continue et le reste du système reste réactif.

## Cœur et IPC {#core-and-ipc}

La fenêtre communique avec le cœur via le canal nommé de l'utilisateur `\\.\pipe\bluecaster-<user SID>`. La DACL du canal n'admet que cet utilisateur. Les messages sont des trames JSON préfixées par leur longueur.

Sous Linux et macOS, le cœur échange les mêmes messages sur un socket de domaine Unix que seul l'utilisateur peut ouvrir. Son chemin est indiqué dans [Intégration (IPC)](integration#socket).

### Séquence de connexion {#connection-sequence}

La fenêtre se connecte comme n'importe quel autre client. La négociation, les événements et les requêtes sont décrits dans [Intégration (IPC)](integration#handshake).

- Si le cœur répond `reject`, la fenêtre indique que les deux programmes proviennent de versions différentes.
- Si la fenêtre manque une révision, elle récupère un nouvel instantané.

### Erreurs, abonnements et autres clients {#errors-subscriptions-and-other-clients}

- **Autres programmes** : ils utilisent le même canal ou socket ; voir [Intégration (IPC)](integration).
- **Erreurs** : ce sont des codes avec paramètres (par exemple `adapter.driver_missing`), et non des textes. La fenêtre les traduit et affiche la correction à côté du message.
- **Données à haut débit** (qualité de liaison, journal) : envoyées uniquement tant qu'un écran y est abonné.

### Machine à états de la connexion {#connection-state-machine}

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Connecting: Démarrer
    Connecting --> Streaming: flux démarré
    Connecting --> Idle: arrêté
    Connecting --> Error: échec init /<br>connexion / codec
    Streaming --> Reconnecting: connexion perdue
    Reconnecting --> Streaming: reconnecté
    Reconnecting --> Error: échec de la reconnexion
    Reconnecting --> Idle: Arrêter
    Streaming --> Idle: Arrêter
    Error --> Connecting: Relancer
```

| Situation | Tentatives |
|:----------|:-----------|
| Connexion échouée | Jusqu'à 3 |
| Liaison perdue : casque hors de portée | 3 immédiatement, puis 10 autres sur environ 9 minutes. Un réglage du mode développeur modifie ces tentatives ultérieures |
| Liaison perdue : casque éteint, puis reconnecté | Jusqu'à 3 |
| Liaison perdue après un redémarrage de la pile (après une veille, ou après qu'un adaptateur a cessé de fonctionner) | Jusqu'à 10 |

BlueCaster n'essaie pas de joindre un casque éteint ou passé sur un autre appareil, car cette tentative pourrait enlever le casque à un téléphone. BlueCaster attend plutôt que le casque se reconnecte.

Lorsque le PC se met en veille, le cœur arrête BTstack sans compter la liaison perdue comme un échec. Le cœur se reconnecte à la sortie de veille.

## Attribution du pilote {#driver-assignment}

Windows 8 et ultérieur incluent le pilote WinUSB signé par Microsoft (`winusb.inf`). `bluecaster-driver.exe` fait, via SetupAPI, ce que fait « Mettre à jour le pilote > Choisir parmi une liste > WinUsb Device » dans le Gestionnaire de périphériques :

1. Ouvrir l'adaptateur par son identifiant d'instance de périphérique.
2. Écrire une valeur `DeviceInterfaceGUIDs` dans ses `Device Parameters`, afin que WinUSB enregistre une interface de périphérique pour lui.
3. Sélectionner le modèle « WinUsb Device » de `%SystemRoot%\INF\winusb.inf` et l'installer avec `DiInstallDevice`.
   - Le pilote intégré à Windows est signé : aucun certificat n'est donc installé.
   - Zadig / libwdi, au contraire, signent un INF généré avec un certificat auto-signé.
4. **Restauration** : supprimer le périphérique (`DiUninstallDevice`) et le réénumérer.
   - Windows choisit alors de nouveau le pilote le mieux classé (normalement `BthUSB` ou le pilote du fabricant).
   - Le pilote précédent de l'adaptateur est consigné dans le dossier des paramètres (`adapters\driver\`) et comparé au résultat après la restauration.
   - `restore --records <folder>` restaure tous les adaptateurs consignés en une seule exécution élevée. Le programme de désinstallation l'utilise après avoir demandé l'accord de l'utilisateur.

**Élévation** :
- Le cœur ne s'exécute jamais en administrateur.
- Pour une attribution ou une restauration, le cœur démarre le programme d'aide avec une invite UAC (`ShellExecuteEx` "runas") et lit le résultat JSON du programme d'aide.
- Lister les adaptateurs et leur pilote ne nécessite aucune élévation.

**Pilote propre à BlueCaster** (expérimental, mode développeur) :
- `assign --method driver` installe sur l'adaptateur le pilote propre à BlueCaster au lieu de WinUSB. Sans `--method`, le programme d'aide attribue WinUSB.
- Le paquet du pilote doit se trouver dans le dossier `driver`, à côté de `bluecaster-driver.exe`. Aucune version n'inclut encore ce paquet. L'attribution échoue donc avec `driver_package_missing`.
- La **restauration** fonctionne de la même façon pour les deux pilotes.
- La [note pour les développeurs](../driver-method-dev) décrit le pilote et son état actuel.

```mermaid
sequenceDiagram
    participant Core as bluecaster-core
    participant Drv as bluecaster-driver (élevé)
    participant Win as Windows (SetupAPI)
    Core->>Drv: lancement avec une invite UAC
    alt Attribuer
        Drv->>Win: DeviceInterfaceGUIDs<br>dans Device Parameters
        Drv->>Win: installer winusb.inf<br>(WinUsb Device)
    else Restaurer
        Drv->>Win: supprimer le périphérique<br>et le réénumérer
        Win->>Win: choisit de nouveau<br>son meilleur pilote
    end
    Drv-->>Core: résultat (JSON)
```

## Modules principaux {#key-modules}

### Choix du codec (`codec::caps`) {#codec-choice-codeccaps}

`codec::caps` lit ce que propose l'appareil distant et décide du codec, de la fréquence d'échantillonnage et de la qualité de la diffusion.

```mermaid
flowchart TD
    mode{"Codec du profil"} -->|"Auto"| pick["Diffuser avec le codec<br>que choisit Auto"]
    mode -->|"Un codec précis"| offers{"L'appareil propose-t-il<br>ce codec ?"}
    offers -->|"Oui"| use["Diffuser avec<br>le codec choisi"]
    offers -->|"Non"| forced{"Choisi quand même<br>sur sa carte ?<br>(codec_forced)"}
    forced -->|"Oui"| use
    forced -->|"Non (profil ou --fallback)"| pick
    forced -->|"Non (ligne de commande)"| err["Signaler une erreur"]
```

- **Capacités de l'appareil distant** : analyse les éléments standard SBC et AAC et les codecs constructeur.
  - L'aptX LL est reconnu sous ses deux Vendor IDs.
  - L'aptX Adaptive est reconnu pour les récepteurs R1 et R2, et n'est utilisable qu'en 48 kHz stéréo.
- **Choix du codec** : Auto prend le codec de meilleure qualité sonore que propose l'appareil distant.
  - Un codec choisi sur sa carte alors que l'appareil distant ne le propose pas (le `codec_forced` du profil) est demandé quand même, sans repli (`RemoteCaps::forcing`).
  - Un codec dont la carte propose plus que ce qu'annonce l'appareil distant (`unlisted_options`) est configuré à partir de `RemoteCaps::unlisted`.
- **Réglage de sélection automatique** (`auto_codec`, Codecs > Sélectionner automatiquement le codec pris en charge de meilleure qualité) : tant que ce réglage est activé, chaque profil A2DP diffuse en Auto, avec les réglages par défaut d'Auto.
  - Un seul réglage pour tous les appareils depuis le schéma 5.
  - Le profil de l'appareil garde le codec choisi pour le moment où ce réglage sera désactivé.
- **Ordre des codecs** : suit l'ordre que l'utilisateur a défini en faisant glisser les cartes de l'appareil (le `codec_order` du profil ; `codec::AutoOrder`, vide pour la meilleure qualité sonore d'abord).
  - L'ordre s'applique au choix d'Auto et au repli d'un codec choisi, y compris avec la sélection automatique.
  - FastStream, Opus 05 et SSC ne sont jamais choisis par Auto ni utilisés comme repli.
- **Fréquence d'échantillonnage de la famille aptX** : 44,1 ou 48 kHz, parmi les fréquences annoncées par l'appareil distant. WASAPI rééchantillonne la capture.
  - L'aptX Adaptive utilise 48 kHz. Il utilise 96 kHz quand 96 kHz est choisi, que la qualité est Haute et que le récepteur est R2 et annonce 96 kHz.
- **Fréquence d'échantillonnage réglée sur Auto** (sélection automatique comprise) : demande 48 kHz. Si le récepteur n'annonce pas 48 kHz, le sélecteur de chaque codec prend la meilleure fréquence annoncée (issue #86 : ni la plus élevée annoncée, ni la fréquence de mixage de Windows).
- **Qualité** : la qualité du profil correspond aux niveaux que propose le codec (`Quality::for_codec`, issue #86) :

  | Codec | Qualités |
  |:------|:---------|
  | LDAC | Haute / Moyenne (`sq`) / Basse (`mq`) |
  | LHDC V5 | Haute / Moyenne-haute (`mhq`) / Moyenne (`sq`) / Basse (`mq`) |
  | aptX Adaptive | Haute / Faible latence |
  | Tous les autres codecs | Haute (le débit le plus élevé que l'appareil accepte) |

  Une qualité que le codec n'a plus (Standard / Mobile d'aptX Adaptive, niveaux inférieurs d'AAC) fonctionne comme Haute.
- **Capacités consignées** : pour chaque codec proposé par l'appareil, `codec::caps` consigne ce que l'appareil annonce (`KnownCodecs.caps` : fréquences d'échantillonnage, profondeurs de bits, débit maximal ; `RemoteCaps::listed_*`). Les réglages du codec ne proposent alors que ces valeurs. La plage de bitpool de SBC était déjà consignée.

<details markdown="1">
<summary>Mise à niveau depuis les bêtas de la 2.0.2</summary>

Les bêtas de la 2.0.2 avaient un seul ordre des codecs pour tous les appareils, l'`auto_order` de settings.json. Ce réglage est désormais ignoré.

</details>

### Hôte Bluetooth (`bt-host`) {#bluetooth-host-bt-host}

**Responsabilités** :

- **Pile**
  - Exécuter BTstack avec le transport HCI USB (ou TCP) sur son propre thread
  - Enregistrer les stream endpoints : codecs constructeur (LDAC, aptX HD, aptX, aptX LL, LHDC V5, FastStream, Opus, Opus 05, aptX Adaptive, SSC) plus SBC (également utilisé par SBC XQ) et AAC : 12 en tout. La limite de BTstack (`MAX_NR_AVDTP_STREAM_ENDPOINTS`) est plus élevée, pour l'outil récepteur A2DP et l'utilisation de plusieurs casques à la fois
  - Enregistrer les enregistrements SDP : A2DP Source, AVRCP Controller, AVRCP Target et HFP Audio Gateway (uniquement pour le niveau de batterie, tant que ce réglage est activé)
- **Connexions**
  - Gérer l'association SSP (Just Works, General Bonding ; clés de liaison conservées)
  - Fermer une connexion à moitié ouverte après un dépassement du délai de connexion, pour que les nouvelles tentatives fonctionnent
  - Retenter une connexion échouée (jusqu'à 3 tentatives) et distinguer les causes : pas de réponse, liaison muette, liaison fermée par l'appareil distant, authentification
  - Supprimer une clé de liaison que l'appareil ne connaît plus et refaire l'association
  - GAP inquiry pour la recherche d'appareils
- **Contrôle audio et qualité de liaison**
  - Volume absolu AVRCP et boutons du casque
  - Classification des canaux AFH par l'hôte et lectures RSSI / AFH pour la vue Qualité de liaison
- **Chargement du firmware**
  - Les pilotes de chipset de BTstack chargent la plupart des puces Realtek, ainsi qu'un fichier Broadcom `.hcd` du dossier du firmware
  - Les chargeurs de `bt-chips` couvrent Intel, MediaTek, Qualcomm (AR30xx compris), le correctif du pilote Windows de Broadcom, et les puces Realtek dont le firmware ne se trouve que dans le pilote Windows de Realtek (`realtek_btnic`). `bt-host` les exécute sur son propre thread
  - L'écran Adaptateur affiche la progression du chargement pendant le démarrage de l'adaptateur
- **Mode développeur**
  - La sonde de puce : ce qu'un adaptateur répond à des commandes de lecture standard, sous forme de rapport JSON dans `logs\probe\`
  - Les scripts de puce : des requêtes écrites sous forme de texte, exécutées sur un adaptateur sous WinUSB
  - Les services SDP qu'annonce un appareil connecté
- **Capture HCI** (`.pklg`), y compris l'établissement de la connexion lorsque la capture démarre en cours de connexion

**Principales API BTstack utilisées** :
- `a2dp_source_create_stream_endpoint()` — Enregistrer les endpoints des codecs
- `a2dp_source_establish_stream()` — Se connecter au récepteur A2DP
- `a2dp_source_set_config_other()` — Configurer un codec propre à un constructeur
- `a2dp_source_stream_send_media_payload_rtp()` — Envoyer l'audio encodé avec un en-tête RTP (LDAC, aptX HD, AAC, SBC, SBC XQ, LHDC V5, Opus)
- `a2dp_source_stream_send_media_packet()` — Envoyer des paquets média bruts sans en-tête RTP (aptX, aptX LL, FastStream), ou avec l'en-tête RTP propre à BlueCaster (aptX Adaptive)

### Capture audio (`audio-capture`) {#audio-capture-audio-capture}

Sous Windows, `audio-capture` utilise Windows Audio Session API (WASAPI) :

- **Sources** : bouclage système du périphérique de sortie par défaut, bouclage d'un périphérique (virtuel) choisi, ou bouclage de processus d'une application et de ses processus enfants (Windows 10 build 19041 ou ultérieur)
- **Format** : fournit le format de mixage du mode partagé du périphérique (généralement float32). Le pipeline le convertit pour l'encodeur.
- **Mode Application** : attend le démarrage de l'application et reprend sa capture après un redémarrage
- **Sous macOS** (`src/macos/`), capture via Core Audio (crate `cpal`). La capture d'un périphérique de sortie ou d'une application nécessite macOS 14.6 ou une version ultérieure.
  - Le mode Application enregistre le son des processus de l'application au moyen d'un tap Core Audio et s'adapte lorsqu'ils démarrent ou s'arrêtent. Les programmes auxiliaires contenus dans le bundle de l'application en font partie.
  - Un périphérique de sortie qui possède aussi une entrée est enregistré au moyen d'un tap de `mac-sys`, car `cpal` enregistrerait le micro à la place.
  - Aucun de ces deux types de tap n'a encore été testé sur un Mac.
- **Sous Linux** (`src/linux/`), capture via PipeWire (crate `pipewire`).
  - Le mode application relie tous les flux PipeWire de l'application à la capture. Le son de l'application reste audible sur son propre périphérique de sortie.
  - Le bouclage système enregistre le périphérique de sortie par défaut et suit le nouveau périphérique quand le périphérique par défaut change.
  - Le périphérique virtuel est le périphérique audio virtuel propre à BlueCaster (haut-parleur uniquement). Ce périphérique est le flux de capture lui-même. Il n'existe donc que pendant une capture et n'a besoin d'aucun pilote. Le [pilote Windows](../virtual-audio-driver-dev) destiné au même usage est en cours de développement.
  - PipeWire convertit le son à la fréquence demandée et fournit du float32 sur son thread temps réel.
- **Volume des applications** (`audio-devices`) : règle le volume et la coupure du son d'une application sur la sortie par défaut, comme le fait le mélangeur de volume de Windows. Sous Linux, règle le volume des flux PipeWire de l'application sur toutes les sorties.
  - Le volume d'une session se répercute sur la capture en bouclage.
  - C'est vrai même pendant que le cœur coupe cette sortie lors d'un flux en Bouclage système (`bluecaster-core::mute_output`).

### Lecture audio (`audio-render`) {#audio-playback-audio-render}

- **Sous Windows**, lecture via WASAPI en mode partagé. Windows convertit la fréquence d'échantillonnage.
- **Sous macOS** (`src/macos/`), lecture via Core Audio (crate `cpal`) à la fréquence actuelle du périphérique. BlueCaster convertit la fréquence d'échantillonnage.
- **Sous Linux** (`src/linux/`), lecture via PipeWire (crate `pipewire`), qui convertit la fréquence d'échantillonnage.
  - Si aucun périphérique n'est choisi, la lecture suit le périphérique de sortie par défaut.
  - Le micro du casque dispose de son propre périphérique d'entrée, **BlueCaster Microphone**. Ce périphérique est le flux de lecture lui-même. Il n'existe donc que lorsque le micro est activé et n'a besoin d'aucun pilote.
  - Tant qu'aucune application n'enregistre depuis ce périphérique, BlueCaster continue de récupérer le son du micro, mais ne le conserve pas. Une application qui commence à enregistrer reçoit donc le son en cours.
  - La lecture n'a été testée que dans une session PipeWire avec des périphériques muets, pas encore sur un bureau équipé d'une carte son.

### Protocoles des fabricants (`vendor-control`) {#vendor-protocols-bluecaster-corevendor}

Certains écouteurs ne proposent un codec ou un débit qu'une fois que l'application du fabricant a activé un mode via le propre service RFCOMM des écouteurs. Chaque module de fabricant fait de même par la liaison de BlueCaster.

Les modules se trouvent dans la crate `vendor-control`, que `bluecaster-core` réexporte sous le nom `vendor`. La crate contient aussi des modules qui n'activent aucun codec. Ces modules gèrent le contrôle du bruit, l'égaliseur, le multipoint ou le niveau de batterie pour AirPods, Samsung, Bose, Sennheiser, Pixel Buds, realme, Xiaomi, 1MORE, TOZO, Jabra, Jieli, Baseus, Haylou, Shokz, JBL et Bowers & Wilkins.

Comment un module reconnaît ses écouteurs :

- **Enregistrement Device ID** : l'identifiant du fabricant dans cet enregistrement est déterminant.
- **Pas d'enregistrement** : les écouteurs sont attribués au fabricant quand ils annoncent un service que seuls les écouteurs de ce fabricant proposent.
- **Identifiant du fabricant de la puce dans l'enregistrement** : pour vivo, Sony, Nothing, Soundcore, Edifier, Sennheiser, realme et Xiaomi, le service propre au fabricant suffit, quel que soit le fabricant qu'indique le Device ID (`Vendor::service_over_device_id`, `Vendor::claim`). Pour OPPO, le Device ID l'emporte dès qu'il existe.
- **Aucun identifiant connu** : pour SoundPEATS, QCY et Moondrop, seul **Toujours** dans Développeur > Flux > Fabricants active le changement de codec. Leurs modules vérifient alors les réponses de l'appareil avant toute écriture.
- **Sonde** : quand ni le Device ID ni un service ne désigne un fabricant, le contrôle du bruit interroge tour à tour les modules de certains fabricants (`probe.rs`). Chaque module envoie une seule lecture, qui ne modifie rien, et ne continue que si la réponse est au format de son fabricant.
- **Jamais le nom de l'appareil**, car l'utilisateur peut le modifier.

À chaque connexion, le cœur consigne dans le journal le Device ID (`vendor::device_id_text`, qui signale l'identifiant d'un fabricant de puces) et les fabricants dont l'appareil annonce les services propres (`vendor::makers_by_service`). Le mode développeur affiche le Device ID sur la carte de l'appareil, dans l'onglet Radio (`RemoteChip.device_id`). Les utilisateurs peuvent ainsi signaler les identifiants encore inconnus.

Dans le tableau, tous les modules à partir de Sony :

- ne s'exécutent qu'en mode développeur et n'ont pas été essayés avec un vrai casque
- utilisent le mécanisme générique de changement de codec décrit sous le tableau

Ces modules et celui de Huawei ne s'exécutent que pour un codec choisi dans le profil, jamais pour Auto.

| Fabricant | S'exécute quand | Ce que fait le module |
|:-------|:----------|:---------------------|
| **Huawei / Honor** | Un profil demande LDAC et les écouteurs ne l'annoncent pas | Active le mode « priorité à la qualité sonore » des écouteurs, puis se reconnecte. Si LDAC n'apparaît toujours pas, le module désactive de nouveau ce mode sur les écouteurs où il l'était |
| **OPPO** | LHDC V5 diffuse (choisi ou par Auto) | Demande une fois le Hi-Res aux écouteurs et se reconnecte une fois pour lire ce qu'ils annoncent alors. Le résultat est enregistré avec les codecs de l'appareil (`device_codecs.json`) jusqu'à ce que `device.forget_codecs` l'efface. Si le Hi-Res n'apporte rien, le module le désactive de nouveau sur les écouteurs où il l'était |
| **vivo / iQOO** | Avant la [vérification LE Audio](#le-audio-check), quand l'adaptateur peut diffuser en LE Audio. Le service propre à vivo suffit même quand le Device ID désigne un autre fabricant (celui des TWS 5 Pro désigne le fabricant de leur puce, Bestechnic) | Active le mode jeu, car les écouteurs ne proposent LE Audio que dans ce mode. Si la vérification ne trouve pas LE Audio, le module désactive de nouveau le mode jeu sur les écouteurs où il l'était. Si les écouteurs utilisent LE Audio dans BlueCaster, le module laisse le mode jeu activé |
| **Sony** | Un profil demande LDAC et le casque ne l'annonce pas | Règle le mode de connexion sur la priorité à la qualité sonore et se reconnecte, pendant 15 s au plus, car le casque peut redémarrer pour ce changement. Si LDAC n'apparaît toujours pas, le module rétablit le mode précédent |
| **Nothing / CMF** | Un profil demande LDAC ou LHDC V5 et les écouteurs ne l'annoncent pas | Règle le codec haute résolution sur ce codec et se reconnecte, pendant 15 s au plus, car les écouteurs peuvent redémarrer pour ce changement. Le module ne touche pas aux modèles connus pour ne pas avoir ce codec. Si le codec n'apparaît toujours pas, le module rétablit la valeur précédente |
| **Soundcore** | Un profil demande LDAC et les écouteurs ne l'annoncent pas | Active le réglage LDAC des écouteurs et se reconnecte, comme le module Sony. Si LDAC n'apparaît toujours pas, le module désactive de nouveau ce réglage. Les derniers chiffres de l'UUID du service varient selon le modèle. Le module ne compare donc que le préfixe de l'UUID et ouvre l'UUID indiqué dans les enregistrements SDP des écouteurs |
| **EarFun** | Un profil demande LDAC, aptX, aptX HD ou aptX Adaptive et les écouteurs ne l'annoncent pas | Lit le réglage de codec des écouteurs via leur service de port série et écrit la valeur qui leur fait proposer ce codec (LDAC, ou la famille aptX). Les écouteurs redémarrent pour ce changement. Comme pour Sony, le flux se reconnecte, et le module rétablit la valeur précédente si le codec n'apparaît toujours pas. De nombreux appareils ont un service de port série : le module n'écrit donc rien sur un appareil qui ne répond pas à la lecture au format d'EarFun |
| **Technics** | Un profil demande LDAC et les écouteurs ne l'annoncent pas | Lit le modèle qu'indiquent les écouteurs et ne continue que pour les modèles Technics connus. Le service de contrôle est celui du fabricant de la puce, et les écouteurs d'autres marques utilisent les mêmes commandes pour autre chose. Le module choisit ensuite un mode de connexion avec LDAC. Le réglage multipoint est seulement lu : si trois appareils sont autorisés, le module n'écrit rien |
| **Edifier** | Un profil demande LDAC et le casque ne l'annonce pas | Active le réglage LDAC via le service propre à Edifier (ou le service de port série), dans l'un des deux formats de paquets d'Edifier. Le casque peut alors n'accepter que LDAC. Le module désactive donc de nouveau ce réglage si LDAC n'apparaît pas |
| **Audio-Technica** | Un profil demande LDAC et le casque ne l'annonce pas | Règle la préférence de codec sur LDAC pour les modèles équipés d'une puce Realtek. Si LDAC n'apparaît toujours pas, le module rétablit la préférence précédente. Sur les modèles équipés d'autres puces, le module se contente de lire |
| **UGREEN** | Un profil demande LDAC et le casque ne l'annonce pas | Active le réglage Hi-Res via le service de port série, mais seulement après une lecture de l'état dont la somme de contrôle est valide. Quand le module rétablit ce réglage, il réactive aussi la double connexion et le mode jeu si le casque les avait désactivés |
| **Cambridge Audio** | Un profil demande LDAC et les écouteurs ne l'annoncent pas | Lit la liste des codecs activés des écouteurs, puis y ajoute LDAC sous l'identifiant de fabricant GAIA propre à Cambridge Audio. Ne retire jamais un codec déjà présent. Sur ces écouteurs, l'activation de LDAC désactive le multipoint ; le module n'écrit pas le réglage multipoint. Si LDAC n'apparaît pas, le module ne retire que LDAC |
| **FiiO** | Un profil demande LDAC, aptX, aptX HD ou AAC et le récepteur ne l'annonce pas | FiiO Control désactive tous les codecs qui ne sont pas cochés. Le module ajoute donc le codec à la liste des codecs du récepteur. Il ne retire jamais un codec, et rétablit la liste précédente si le codec n'apparaît toujours pas. Le module ne modifie que les récepteurs dont il connaît le type ; les autres sont seulement lus |
| **SoundPEATS** | Un profil demande LDAC et les écouteurs ne l'annoncent pas. Aucun identifiant connu : **Toujours** uniquement | Active le réglage LDAC via le service de port série, mais seulement si la chaîne de version du firmware des écouteurs a la forme utilisée par SoundPEATS. Si le multipoint est activé, le module n'écrit rien |
| **QCY** | Un profil demande LDAC et les écouteurs ne l'annoncent pas. Aucun identifiant connu : **Toujours** uniquement. Nécessite le côté LE de l'adaptateur (LE Audio ou appareils auditifs activés) | Trouve les écouteurs grâce à leur annonce LE, qui contient leur adresse Classic, et active le réglage LDAC via GATT |
| **Moondrop** | Un profil demande LDAC et les écouteurs ne l'annoncent pas. Aucun identifiant connu : **Toujours** uniquement | Active LDAC avec le réglage de codec de l'application, mais seulement si la liste des fonctions des écouteurs contient la fonction de codec de Moondrop |

Développeur > Flux > Fabricants détermine quand chaque module s'exécute (Automatique, Toujours, Jamais) et propose les options propres au fabricant.

Les modules récents n'ont pas de code propre dans le flux : ils s'insèrent dans une étape générique, sous la forme d'une entrée `Vendor` avec un `CodecSwitch` (les codecs qu'apporte son réglage, `ask`, `set_back`). Le flux s'adresse au premier fabricant dont le `CodecSwitch` couvre le codec choisi dans le profil. Il enregistre les codecs que le réglage n'a pas apportés, ou que ce réglage activait déjà (`switch_asked` dans `device_codecs.json`), pour ne pas refaire la demande au casque à chaque connexion. Un module marqué `untested` ne s'exécute qu'en mode développeur.

#### Vérification LE Audio des appareils Classic (`le_gatt_check`) {#le-audio-check}

Certains écouteurs prennent en charge LE Audio sans l'annoncer. Si l'association d'un appareil Classic a aussi fourni des clés LE à BlueCaster, BlueCaster recherche LE Audio avant le démarrage du premier flux :

- BlueCaster se connecte en LE et lit les services GATT. Un appareil qui annonce PACS et ASCS reçoit un côté LE Audio, enregistré avec le côté Classic comme un seul appareil.
- Le résultat est enregistré dans `device_codecs.json` : la vérification n'a donc lieu qu'une fois par association. Une vérification qui échoue est refaite lors des connexions suivantes, jusqu'à 3 fois en tout.

Il arrive que le codec choisi soit remplacé par un codec de repli alors que le Device ID ou le service propre au fabricant désigne un fabricant dont l'application peut masquer ce codec (`vendor::APP_HINTS`). L'Accueil indique alors quelle application vérifier pendant la diffusion de ce flux. Sur les autres pages, le symbole d'avertissement du codec nomme l'application. Cette indication ne nécessite aucun protocole de fabricant et fonctionne pour tous les utilisateurs.

### Associations (`link_keys`, `win-sys::bt_keys`) {#pairings-link_keys-win-sysbt_keys}

- **Clés de liaison** : enregistrées dans `link_keys.txt`.
- **Importation depuis Windows** : lors de l'ajout d'appareils, le cœur peut importer les clés que le Bluetooth de Windows a enregistrées pour l'adaptateur qu'utilise désormais BlueCaster.
  - `bluecaster-driver.exe windows-keys` les lit (une seule invite UAC).
  - Les clés que BlueCaster possède déjà sont conservées.
  - Les appareils audio importés sont enregistrés sous leur nom dans Windows.
- **Mode développeur** : affiche la clé de liaison d'un appareil et les services SDP que l'appareil annonce.

#### Chiffrement des fichiers de clés {#key-file-encryption}

- Les fichiers de clés de `pairing\` (clés de liaison, liaisons LE, ensembles coordonnés, clés LE reprises de Windows, clés de Windows remplacées) sont chiffrés avec DPAPI pour l'utilisateur Windows (`win-sys::dpapi`).
- Les autres utilisateurs ne peuvent pas les lire, pas plus qu'un autre PC si les fichiers y sont copiés.
- Les fichiers en clair des versions précédentes sont lus puis réécrits chiffrés.
- Sous Linux et macOS, BlueCaster chiffre ces fichiers avec une clé conservée dans le trousseau du bureau ou dans celui de macOS (`os-host::secret_store`). Si le système Linux n'a pas de trousseau, les fichiers restent en clair, mais seul l'utilisateur peut les lire.
- Un fichier impossible à déchiffrer est conservé sous `<name>.undecryptable`, et ses appareils sont associés de nouveau.
- BlueCaster gère lui-même le TLV LE de BTstack (le `TlvFile` de `bt-store`, avec le contenu qu'écrivait `btstack_tlv_windows`).
- `keys_for_windows.json`, que le programme d'aide lancé en administrateur lit pendant une restauration, reste en clair, car ce programme peut s'exécuter sous un autre compte administrateur. Le fichier est supprimé quand le programme d'aide se termine.

### Encodeurs audio {#audio-encoders}

| Encodeur | Bibliothèque | Débit | Caractéristiques |
|---------|---------|---------|----------|
| LHDC V5 | lhdcv5-enc (portage en C de l'encodeur AOSP) | 400/500/900/1000 kbps (Basse/Moyenne/Moyenne-haute/Haute), au plus le maximum annoncé par le récepteur, ABR 160–400 kbps | 16/24 bits, trames de 5 ms, en-tête de charge utile média de 2 octets, en-tête RTP ; faible latence si le récepteur l'annonce (encode toutes les 10 ms au lieu de 20 ; avec ABR désactivé, ajoute la protection de file ci-dessous) |
| LDAC | libldac (AOSP) | 330/660/990 kbps | Modes Haute/Moyenne/Basse (HQ/SQ/MQ), ABR |
| aptX Adaptive | aptx-adaptive (encodeur en Rust pur d'AKS-Logic/aptx-adaptive-linux, MIT) | 427 kbps en Haute, 265 kbps en Faible latence (récepteurs R2 : 270) ; l'ABR descend à 364/318 (R2 : 270/204) | 48 kHz stéréo (96 kHz en Haute si vous le choisissez, vers un récepteur R2 qui l'annonce : 646/340/255 kbps), 24 bits ; un paquet codec par paquet média derrière l'en-tête RTP propre à BlueCaster ; ABR en Haute ; Auto le classe après LHDC V5 et LDAC |
| Opus | libopus 1.6.1 | 256 kbps (stéréo ; mono : moitié) | Opus A2DP d'Android : 48 kHz, trames de 20 ms (10 ms si le récepteur ne propose que cela), VBR contraint plafonné à la charge utile média, une trame par paquet, en-tête de charge utile média de 1 octet, en-tête RTP |
| SSC | ssc-enc (encodeur SSC open source, basé sur le CELT de libopus 1.1) | 192 kbps (96 kHz : 584) ; l'ABR descend à 128/88 (96 kHz : 291/152) ; 128 au plus vers un récepteur sans l'indicateur de débit illimité | Samsung Scalable / Seamless Codec : 44.1/48 kHz 16 bits, 48 kHz 24 bits, 96 kHz 24 bits, stéréo ; trames de 864 échantillons avec un en-tête de 4 octets qui indique le débit ; une trame par paquet (deux à 291 et 152 kbps), sans en-tête de charge utile média, en-tête RTP dont l'horodatage compte les paquets |
| aptX HD | libopenaptx | 529/576 kbps | Entrée 24 bits, débit fixe, en-tête RTP |
| aptX | libopenaptx | 352/384 kbps (44.1/48 kHz) | Stéréo 16 bits, sans en-tête RTP |
| aptX LL | libopenaptx | 352/384 kbps | Latence ~32 ms, sans en-tête RTP, paquets ≤ ~7,5 ms |
| AAC | fdk-aac | jusqu'à 256 kbps (au plus le débit annoncé par le récepteur) | AAC-LC, transport LATM |
| SBC XQ | le même encodeur SBC | ~385/505/552 kbps | Dual channel, bitpool 47 / 43 à 44,1 / 48 kHz (Haute) ; uniquement si le SBC du récepteur autorise le dual channel et un bitpool d'au moins 29 (le bitpool est alors plafonné au maximum du récepteur, comme PipeWire) ; partage le stream endpoint, l'en-tête de charge utile média et l'en-tête RTP de SBC |
| SBC | Portage en Rust de l'encodeur Bluedroid | jusqu'à ~345 kbps | Base A2DP obligatoire ; identique bit à bit à l'encodeur C (testé sur toutes les configurations) |
| FastStream | le même encodeur SBC | 198/216 kbps (44.1/48 kHz) | Codec constructeur CSR, sens musique uniquement (pas de voie retour vocale) : SBC joint stereo bitpool 29, trames complétées à 72 octets, 3 par paquet, sans en-tête de charge utile média ni en-tête RTP (comme PipeWire) ; jamais choisi par Auto |
| LC3 | liblc3 | 32–124 kbps par canal | LE Audio : 16/24/32/48 kHz, 16 bits, trames de 7,5 ou 10 ms, une trame par canal, envoyées sur des canaux isochrones sans en-tête RTP |
| LC3 LL | le même encodeur LC3 | 64–124 kbps par canal | Les préréglages à faible latence en 32/48 kHz : ceux de GMAP si le casque prend en charge GMAP, sinon ceux de BAP |
| Mode jeu | le-game-codec | 328 kbps en stéréo, ou 138 kbps par écouteur | LE Audio, 48 kHz : trames stéréo de 5 ms, ou trames de 6,25 ms pour chaque écouteur ; mode développeur uniquement, jamais choisi par Auto |

#### Protection de file LHDC V5 {#lhdc-v5-queue-guard}

S'applique quand la faible latence est activée et l'ABR désactivé.

- **Démarrage** : l'encodeur commence à 500 kbps et monte d'un niveau toutes les 10 secondes calmes, jusqu'à la première descente.
- **Descente** : tant que la file d'envoi contient en moyenne 12 paquets ou plus sur une seconde, l'encodeur descend d'un niveau (1000, 900, puis 500 kbps), à au moins 2 s d'intervalle.
- **Remontée** : après une descente, l'encodeur attend 20 secondes calmes, puis remonte d'un niveau.
- **Temporisation** : si une remontée ne tient pas 30 s, l'attente double, jusqu'à 10 minutes. Dès qu'une remontée tient, l'attente revient à 20 s.

#### ABR LHDC V5 {#lhdc-v5-abr}

- **Paliers** : ceux d'Android, de 160 à 400 kbps (de 256 à 400 à 96 et 192 kHz).
- **Baisse** : comme Android. Tous les 4 paquets envoyés, si la file d'envoi moyenne dépasse 0, le débit tombe au palier le plus bas.
- **Début du flux** : pendant les 3 premières secondes d'un flux, le débit ne baisse que si la file contient en moyenne 4 paquets ou plus.
- **Montée** : propre à BlueCaster. Android attend 3000 paquets par palier (environ une minute). BlueCaster monte d'un palier toutes les 5 s de file vide.
- **Nouvel essai** : un palier où la file s'est engorgée est retenté après la même attente que pour SBC : 10 s, doublées à chaque nouveau blocage à ce palier, jusqu'à 2 minutes.

#### ABR étendu {#extended-abr}

Mode développeur, `abr_extended`.

- **LHDC V5** :
  - Obtient des paliers supplémentaires au-dessus de 400 kbps, aux débits de l'encodeur (480 / 500, 900, 1000 kbps), plafonnés par le maximum du récepteur et la MTU.
  - L'ABR démarre toujours à 400 kbps.
  - Au-dessus de 400 kbps, une file qui contient en moyenne 12 paquets ou plus sur une seconde fait descendre d'un palier, et la baisse suivante attend 1 s.
  - Au-dessus de 400 kbps, une montée tolère jusqu'à 3 paquets en file.
  - À ces débits, des rafales plus courtes sont normales et ne comptent pas comme un blocage.
  - À 400 kbps et en dessous, la chute d'Android au palier le plus bas s'applique toujours.
- **LDAC** : garde l'ABR de libldac et y ajoute sa propre montée.
  - Un échelon de plus sur l'échelle (MQ, 396, 492 kbps, SQ, HQ) pour chaque seconde où la file reste vide.
  - Retient les blocages de la même façon que SBC.

#### Interface des encodeurs {#encoder-interface}

- Tous les encodeurs implémentent le trait `codec::Encoder`. Un encodeur indique le format PCM et le nombre de trames consommées par appel, et renvoie des trames codec. Pour ajouter un codec, consultez la [note pour les développeurs](../codec-dev).
- libopenaptx attend des groupes de 4 échantillons stéréo en PCM 24 bits little-endian compacté.
  - Les enveloppes aptX convertissent les échantillons 16 bits ou 32 bits dans ce format.
  - Une entrée mono est dupliquée sur les deux canaux.

## Information Elements des codecs constructeur {#vendor-codec-information-elements}

Les codecs non standard sont enregistrés comme Vendor Specific dans AVDTP :

| Codec | Vendor ID | Codec ID |
|-------|-----------|----------|
| LHDC V5 | Savitech (0x0000053A) | 0x4C35 |
| LDAC | Sony (0x0000012D) | 0x00AA |
| aptX Adaptive | Qualcomm (0x000000D7) | 0x00AD |
| Opus | Google (0x000000E0) | 0x0001 |
| aptX HD | Qualcomm (0x000000D7) | 0x0024 |
| aptX | APT (0x0000004F) | 0x0001 |
| aptX Low Latency | CSR (0x0000000A) ou Qualcomm (0x000000D7) | 0x0002 |
| FastStream | CSR (0x0000000A) | 0x0001 |
| Opus 05 | The Linux Foundation (0x000005F1, PipeWire) | 0x1005 |
| SSC | Samsung (0x00000075) | 0x0103 |

AAC et SBC utilisent les Codec IDs A2DP standard définis dans la spécification A2DP.

### Tailles et structure des éléments {#element-sizes-and-layout}

Tailles des Information Elements des codecs (y compris les 6 octets de Vendor ID/Codec ID) :

- **aptX** : 7 octets (octet 6 = fréquence d'échantillonnage / mode de canal)
- **aptX HD** : 11 octets (octet 6 comme pour l'aptX, plus 4 octets réservés) ; la stéréo est obligatoire
- **aptX LL** : 8 octets, ou 17 octets lorsque le récepteur active l'indicateur étendu (« new caps »).
  - BlueCaster enregistre un seul endpoint aptX LL et configure le flux avec le Vendor ID utilisé par le récepteur.
- **LHDC V5** : 11 octets (Android `a2dp_vendor_lhdcv5_constants.h`). Stéréo uniquement.
  - Octet 6 : fréquences d'échantillonnage (0x20 44.1k, 0x10 48k, 0x04 96k, 0x01 192k)
  - Octet 7 : profondeur de bits (0x04 16 bits, 0x02 24 bits) et limites de débit min/max du récepteur
  - Octet 8 : sous-version du codec (0x01 = V5 ver.1) et 0x10 = trames de 5 ms
  - Octets 9-10 : fonctions optionnelles (low latency, lossless, JAS, AR, META)
  - BlueCaster demande la faible latence (octet 9, 0x40) quand Faible latence est activé dans les réglages LHDC V5 et que le récepteur l'annonce. BlueCaster ne propose aucune des autres fonctions.
  - Les limites de débit du récepteur sont renvoyées dans la configuration et appliquées à l'encodeur, comme le fait Android.
  - Les paquets média portent un en-tête de charge utile de 2 octets : nombre de trames << 2 (bits de latence à 0) et un numéro de séquence.
- **FastStream** : 8 octets (PipeWire `a2dp_faststream_t`).
  - Octet 6 : sens (0x01 sink = musique, 0x02 source = voix)
  - Octet 7 : quartet bas les fréquences du récepteur (0x2 44.1k, 0x1 48k), quartet haut la fréquence de la source (0x2 16k)
  - BlueCaster ne propose et ne configure que le sens musique.
- **Opus** : 7 octets (Android `a2dp_vendor_opus_constants.h`).
  - Octet 6 : bits 2..0 mode de canal (0x01 mono, 0x02 stéréo, 0x04 dual mono), bits 4..3 durée de trame (0x08 10 ms, 0x10 20 ms), bit 7 48 kHz
  - BlueCaster propose mono et stéréo, 10 et 20 ms, et configure 20 ms en stéréo (mono uniquement pour une entrée mono vers un récepteur qui le propose).
  - Les paquets média portent un paquet Opus derrière un en-tête de charge utile de 1 octet (nombre de trames 1 dans les 4 bits de poids faible).
- **aptX Adaptive** : 40 octets.
  - L'événement de capacités de BTstack tronque les informations de codec du récepteur à 30 octets, qui contiennent encore tout ce que BlueCaster utilise.
  - SET_CONFIGURATION : 48 kHz avec le type de source 2 (encodeur hôte : le récepteur cadence lui-même la lecture), stéréo.
  - Un récepteur R1 reçoit en retour ses propres octets de latence cible, avec LL0 porté à au moins 80 ms et une latence HQ nulle remplacée par 200 ms.
  - Un récepteur R2 reçoit le bloc R2 propre à la source.

### En-tête RTP {#rtp-header}

**RTP ou non** :

| En-tête RTP | Codecs |
|:-----------|:-------|
| En-tête RTP de 12 octets | LDAC, aptX HD, AAC, SBC, SBC XQ, LHDC V5, Opus |
| **Sans** en-tête RTP (comme le font Android et PipeWire), si bien que toute la MTU L2CAP est disponible pour les trames aptX | aptX, aptX LL, FastStream |
| En-tête RTP de 12 octets propre à BlueCaster (BTstack n'en ajoute pas) | aptX Adaptive |

**aptX Adaptive** envoie un paquet codec par paquet média derrière l'en-tête RTP propre à BlueCaster :

- Type de charge utile 96
- Numéro de séquence +1 par paquet
- Horodatage = nombre d'échantillons par canal dans le paquet (pas une horloge)
- SSRC = mode de latence du récepteur (0x000000A3 HQ, 0x000000A1 LL)
- La charge utile est permutée octet par octet par mots de 16 bits.
- Les paquets HQ font 656 octets (12 ms), les paquets LL 348 octets (10 ms).

## Paramètres et fichiers {#settings-and-files}

Tout est enregistré dans le dossier des paramètres : `%APPDATA%\BlueCaster` sous Windows, `~/.config/bluecaster` sous Linux (ou `$XDG_CONFIG_HOME/bluecaster`) et `~/Library/Application Support/BlueCaster` sous macOS. La variable d'environnement `BLUECASTER_CONFIG_DIR` permet d'indiquer un autre dossier.

| Chemin | Contenu |
|:-----|:---------|
| `settings.json` | Paramètres de l'application, avec un `schema_version` ; les clés inconnues sont conservées |
| `ui-state.json` | État de la fenêtre conservé d'un démarrage à l'autre : la mise à jour reportée avec **Plus tard**, le choix **Afficher uniquement les codecs pris en charge** et un avis masqué |
| `profiles.json` | Profils |
| `eq_presets.json` | Préréglages enregistrés de l'égaliseur, communs à tous les appareils |
| `devices\devices.txt` | Appareils connus |
| `devices\le_audio_devices.txt` | LE Audio : les entrées LE Audio de la liste des appareils |
| `devices\play_record.json` | Durée de lecture sans problème de chaque appareil, par codec et modèle d'adaptateur, pour la question sur le rapport d'appareil ; reste sur le PC |
| `devices\le_audio_sets.txt` | LE Audio : les ensembles coordonnés des appareils enregistrés (seulement les adresses des membres ; les deux écouteurs d'une paire forment un seul appareil) |
| `devices\device_codecs.json` | Ce que chaque appareil classique a proposé lors de sa dernière connexion (et si le Hi-Res a été demandé à des écouteurs OPPO, si LE Audio a été recherché sur l'appareil, et quels codecs le réglage d'un fabricant n'a pas apportés) |
| `pairing\link_keys.txt` | Clés de liaison : les casques associés avec la v1 ou la 2.0.x se reconnectent sans nouvelle association |
| `pairing\le_audio_bonds.tlv`, `pairing\le_audio_csip.txt` | LE Audio : les liaisons LE (avec les valeurs CCC persistantes du serveur GATT) et les ensembles coordonnés |
| `pairing\windows_le_keys.txt`, `pairing\replaced_windows_keys.json` | Clés LE reprises de Windows, jusqu'à ce qu'une pile les ajoute ; les clés de Windows que **Restaurer le pilote d'origine** a remplacées |
| `adapters\adapter_caps.json` | Ce que la pile a appris de chaque adaptateur (prise en charge de LE Audio, adresse, version HCI, nom que lui donne Windows et, sous Linux et macOS, son numéro de série USB) |
| `adapters\driver\<instance id>.json` | Le pilote précédent de chaque adaptateur dont BlueCaster a changé le pilote |
| `firmware\` | Fichiers de firmware (`*.bin`, `*.hcd`, `ibt-*` ; ceux d'Intel aussi dans `firmware\intel\`, selon l'organisation de linux-firmware) ; les fichiers que les versions précédentes gardaient en vrac dans le dossier des paramètres y sont déplacés |
| `logs\<YYYY-MM-DD>\core.log`, `ui.log`, `driver.log` | Les journaux du cœur, de la fenêtre et du programme d'aide pour le pilote, un dossier par jour (UTC) ; non masqués |
| `hci_<date>_<time>.pklg` | Captures HCI que vous lancez vous-même (Diagnostic). Les paquets de diagnostic n'incluent que les captures masquées : sans audio, adresses, noms, clés ni saisies au clavier ou à la souris |
| `logs\hci\*.pklg` | Captures HCI : celles de l'enregistreur HCI permanent, écrites quand un flux échoue ou qu'une connexion est perdue (les 10 plus récentes) |
| `logs\probe\` | Rapports de la sonde de puce et des scripts de puce (les 10 plus récents) |
| `logs\crash\` | Rapports de plantage : un fichier texte par plantage et, sous Windows, un minidump (`*.dmp`) (les 5 plus récents par programme) |
| `logs\bundles\*.zip` | Paquets de diagnostic (les 3 plus récents) |
| `backup\v1\` | Une copie des paramètres de la v1, faite une seule fois au premier démarrage de la v2 |
| `backup\v2\` | Une copie des paramètres et des associations de la 2.0.x, faite une seule fois au premier démarrage de la 3.0.0 |
| `backup\profiles-before-codecs.json` | `profiles.json` tel qu'il était avant que l'écran Codecs ne fusionne plusieurs profils d'un même appareil en un seul (écrit une seule fois) |

### Autres dossiers {#other-folders}

- **Dossier du programme** : `%LOCALAPPDATA%\BlueCaster\`. Contient les trois programmes, le programme de désinstallation et `licenses\` (`licenses\README.txt`, `licenses\bluecaster\LICENSE...`, `licenses\third-party\...`).
- **Cache des téléchargements de firmware** : `%TEMP%\bluecaster-cache`.

### Mise à niveau depuis les versions précédentes {#upgrading-from-earlier-versions}

- Les fichiers de la v1 et de la 2.0.x gardent leurs formats.
- La 2.0.x utilisait `%APPDATA%\A2DPWB`. La 3.0.0 renomme ce dossier à son premier démarrage et range les fichiers dans les dossiers ci-dessus.

## Système de compilation {#build-system}

- **Cargo** compile les programmes ; ils n'ont pas besoin de CMake.
  - Chaque crate `-sys` compile sa bibliothèque C depuis le sous-module git dans `extern/` avec MSVC dans `build.rs`.
  - Seul l'outil de développement `tools/a2dp_decode` est compilé avec CMake.
- **Types TypeScript** pour les outils tiers : `cargo test -p ipc export_bindings` génère les types TypeScript du protocole IPC à partir des types Rust dans `crates/platform/ipc/bindings`.
- **Fichiers de langue** (`app/lang/*.json`) : utilisés par la fenêtre et par le menu de la zone de notification du cœur.
- **Publication** : `installer/build-release.ps1` produit le programme d'installation (Inno Setup, `installer/BlueCaster.iss`), le zip portable, le zip des symboles et le manifeste de mise à jour. Sous macOS, `packaging/macos/build-bundle.sh` produit le bundle de l'application et le `.dmg`. Sous Linux, `packaging/linux/build-deb.sh` produit deux paquets Debian : `bluecaster-core`, avec le cœur et son programme d'aide, et `bluecaster`, avec la fenêtre. Un ordinateur sans bureau n'a besoin que de `bluecaster-core`. Voir [Compilation](building).

## Points importants {#important-considerations}

- **Compatibilité des adaptateurs** : Realtek (les mieux testés), CSR, Intel, Broadcom, MediaTek et d'autres ([Matériel vérifié](hardware)).
  - Les adaptateurs Realtek, ainsi que les adaptateurs Intel en mode bootloader, nécessitent l'envoi du firmware au démarrage.
  - Le firmware de certains adaptateurs limite le débit atteignable.
  - Les adaptateurs Bluetooth USB 5.0+ fonctionnent généralement bien pour LDAC.
- **Second adaptateur recommandé** : gardez le Bluetooth intégré pour Windows et utilisez un adaptateur USB dédié pour BlueCaster.
- **Priorité du choix automatique du codec** (par qualité sonore, issue #86) : LHDC V5 > LDAC > aptX Adaptive > Opus > aptX HD > aptX > aptX LL > AAC > SBC XQ > SBC.
  - FastStream, Opus 05 et SSC ne sont utilisés que s'ils sont choisis.
