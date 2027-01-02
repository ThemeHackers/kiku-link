---
title: Installation
layout: default
parent: Accueil
nav_order: 1
---

# Installation
{: .no_toc }

## Table des matières
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Prérequis {#prerequisites}

- **Windows 10 / 11** (x64 ou ARM64)
- **Un adaptateur Bluetooth USB pour BlueCaster.** Un dongle séparé est l'idéal. Un adaptateur USB intégré convient aussi, mais Windows perd alors son propre Bluetooth (voir l'[étape 2](#winusb)).

BlueCaster attribue lui-même le pilote WinUSB : [Zadig](#zadig) n'est donc pas nécessaire.

Vous utilisez Linux ou un Mac ? Consultez [Linux](#linux) ou [macOS](#macos). Leur prise en charge est expérimentale.

## Installer BlueCaster {#installing-bluecaster}

Chaque [version](https://github.com/SeiyaFunaokaJP/BlueCaster/releases) est proposée sous deux formes contenant les mêmes fichiers.

| | Programme d'installation | Portable |
|:--|:--|:--|
| Fichier (x64) | `BlueCaster-<version>-win64-setup.exe` | `BlueCaster-<version>-win64-portable.zip` |
| Fichier (ARM64) | `BlueCaster-<version>-arm64-setup.exe` | `BlueCaster-<version>-arm64-portable.zip` |
| Lancement | Entrée **BlueCaster** du menu Démarrer | Extrayez-le où vous voulez et lancez `bluecaster.exe` |
| Mises à jour | **Paramètres > Mises à jour > Mettre à jour maintenant** | L'application se contente de vous les signaler |
| Emplacement des programmes | `%LOCALAPPDATA%\BlueCaster\` | Là où vous l'avez extrait |

- Le programme d'installation ne demande pas de droits administrateur et ajoute un programme de désinstallation.
- La version portable a besoin de `bluecaster.exe`, `bluecaster-core.exe` et `bluecaster-driver.exe` dans un même dossier.
- Les deux formes enregistrent les paramètres, les profils, les clés de liaison et le firmware dans `%APPDATA%\BlueCaster`. Vous pouvez donc passer de l'une à l'autre.

{: .warning }
La désinstallation supprime `%APPDATA%\BlueCaster`, sauf si vous désactivez **Supprimer les données utilisateur**.

Vous passez de la v1 ou de la 2.0.x (A2DP Windows Bridge) à BlueCaster ? Lancez le programme d'installation par-dessus l'ancienne version. Vos paramètres et vos associations sont repris ([détails](upgrading#from-v1)).

## Étape 1 : configuration au premier lancement {#first-run}

Branchez l'adaptateur Bluetooth USB et lancez BlueCaster. L'**Assistant de configuration** vous mène à une première connexion en quatre étapes.

- L'assistant s'ouvre quand il n'y a encore aucun appareil audio, ou aucun adaptateur avec WinUSB.
- **Configurer plus tard** ignore la suite. **Paramètres > Avancé > Lancer la configuration** rouvre l'assistant.

### 1. Choisir l'adaptateur {#1-choose-the-adapter}

- Si votre adaptateur n'apparaît pas, branchez-le et cliquez sur **Actualiser**.
- Les adaptateurs marqués **Non pris en charge** ne peuvent pas être sélectionnés.

### 2. Pilote et firmware {#2-driver-and-firmware}

**Configurer cet adaptateur** remplace le pilote de l'adaptateur par WinUSB ([étape 2](#winusb)) et télécharge le firmware Realtek dont il a besoin ([Firmware](#firmware)). Windows demande l'autorisation de l'administrateur.

{: .warning }
Les appareils que Windows a associés par cet adaptateur, comme un clavier ou une souris, cessent de fonctionner dans Windows tant que BlueCaster utilise l'adaptateur. **Configurer cet adaptateur** les liste d'abord, et **Annuler** permet de les garder. Les appareils dotés de leur propre récepteur USB ne sont pas concernés.

### 3. Trouver vos appareils audio {#3-find-your-audio-devices}

1. Mettez l'appareil audio en mode d'association. La recherche démarre automatiquement.
2. Cliquez sur **Connecter** à côté de l'appareil, ou saisissez son adresse et cliquez sur **Utiliser**.
3. BlueCaster enregistre l'appareil avec le codec réglé sur Auto (le meilleur qu'il prend en charge) et s'y connecte.

- **Ajouter un appareil** déconnecte l'appareil actuel et en recherche un autre.
- **Importer les associations de Windows** reprend les appareils que Windows a associés par cet adaptateur ([étape 3](#headphones)).
- **Suivant** fonctionne aussi sans appareil. Vous pourrez ajouter des appareils plus tard dans **Périphériques audio**.

#### Câbles virtuels {#virtual-cables}

BlueCaster choisit la source de sortie et le câble du micro d'un nouvel appareil selon les câbles installés ([détails](usage#microphone-cables)).

| Câble | Recommandé pour | Dans l'assistant |
|:--|:--|:--|
| Hi-Fi Cable | Le son (ajoute le moins de latence) | **Télécharger** ouvre la page de VB-Audio |
| VB-CABLE | Le micro du casque | **Installer** télécharge et installe le paquet de VB-Audio (1,3 Mo) |

- Si la demande d'autorisation administrateur pour VB-CABLE n'apparaît pas, redémarrez Windows.
- Quand vous installez un câble plus tard, BlueCaster configure de nouveau les appareils qu'il a configurés automatiquement.

{: .note }
Les deux câbles sont des donationwares de VB-Audio ([vb-cable.com](https://vb-cable.com/)). BlueCaster n'inclut pas VB-CABLE, et les dons vont à VB-Audio. Les entreprises et autres organisations ont besoin d'une licence par installation ([licences](https://vb-audio.com/Services/licensing.htm)).

### 4. Paramètres généraux {#4-general-settings}

Les mêmes options se trouvent dans Paramètres. La première configuration active **Démarrer avec Windows** et **Démarrer dans la zone de notification**.

## Étape 2 : attribuer WinUSB à l'adaptateur {#winusb}

BlueCaster pilote directement l'adaptateur via WinUSB, le pilote USB générique inclus dans Windows.

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 60
---
flowchart LR
    win["Pilote Windows<br>L'adaptateur fonctionne dans Windows"] -->|"Configurer cet adaptateur"| usb["WinUSB<br>L'adaptateur fonctionne dans BlueCaster"]
    usb -->|"Restaurer le pilote d'origine"| win
```

**Configurer cet adaptateur**, dans l'assistant, s'en charge pour vous. Pour le faire à la main, cliquez sur **Remplacer par le pilote WinUSB** sur l'écran **Adaptateur**.

Si la ligne du pilote indique **Rebranchez ou redémarrez Windows**, débranchez l'adaptateur et rebranchez-le (pour un adaptateur intégré, redémarrez Windows). D'ici là, la connexion échoue avec `failed to initialize WinUSB (error 50)`.

{: .warning }
Tant que l'adaptateur a WinUSB, le Bluetooth de Windows ne peut pas l'utiliser. Si vous confiez à BlueCaster un adaptateur intégré, **le PC n'a plus du tout de Bluetooth Windows** (ni souris, ni clavier, ni autre appareil audio) jusqu'à la restauration de son pilote.

### Rendre l'adaptateur à Windows {#giving-the-adapter-back-to-windows}

**Restaurer le pilote d'origine**, sur l'écran **Adaptateur**, rend l'adaptateur au Bluetooth de Windows.

- Windows n'utilise qu'un adaptateur Bluetooth à la fois. Si un autre adaptateur est actif, désactivez-le dans le Gestionnaire de périphériques, puis débranchez et rebranchez celui-ci.
- Les casques que Windows avait associés par cet adaptateur se connectent dans Windows sans nouvelle association. BlueCaster transmet la nouvelle clé à Windows.
- Les appareils LE (LE Audio) doivent être associés de nouveau dans Windows. Le mode développeur permet d'essayer de transmettre aussi les clés LE ([Avancé](advanced#developer-debug)).

### Lors de la désinstallation {#when-you-uninstall}

| Option | Effet | Par défaut |
|:--|:--|:--|
| **Rétablir le pilote Bluetooth d'origine** | Restaure chaque adaptateur que BlueCaster a passé sous WinUSB | Activée |
| **Supprimer les données utilisateur** | Supprime les paramètres, codecs, associations et firmware dans `%APPDATA%\BlueCaster` | Activée |
| **Supprimer VB-CABLE**, **Supprimer Hi-Fi Cable** | Désinstalle le câble virtuel | Désactivée, car d'autres applications peuvent l'utiliser |

- Pour les adaptateurs configurés avec Zadig, **Rétablir le pilote Bluetooth d'origine** est désactivée par défaut. Si vous l'activez, Windows choisit leur pilote.
- Les mises à jour et une désinstallation silencieuse (`/S`) conservent WinUSB et vos données utilisateur.

### Utiliser Zadig à la place {#zadig}

Un pilote WinUSB installé avec [Zadig](https://zadig.akeo.ie/) fonctionne tout aussi bien :

1. Dans Zadig, choisissez **Options > List All Devices**.
2. Sélectionnez votre adaptateur Bluetooth USB.
3. Sélectionnez **WinUSB** et cliquez sur **Replace Driver**.

### À la main dans le Gestionnaire de périphériques {#device-manager}

Utilisez le Gestionnaire de périphériques (clic droit sur **Démarrer**) si l'adaptateur n'apparaît pas dans la liste de BlueCaster ou si un bouton de l'écran **Adaptateur** échoue. Ces deux opérations demandent des droits d'administrateur.

**Remplacer par le pilote WinUSB**

1. Trouvez l'adaptateur sous **Bluetooth**. **Affichage > Périphériques par connexion** aide à le distinguer du Bluetooth intégré.
2. Clic droit sur l'adaptateur > **Mettre à jour le pilote** > **Parcourir mon poste de travail pour rechercher des pilotes** > **Choisir parmi une liste de pilotes disponibles sur mon ordinateur**.
3. Si Windows demande un type de périphérique, choisissez **Périphériques USB**.
4. Décochez **Afficher les matériels compatibles**, choisissez **Périphérique WinUsb** comme fabricant et comme modèle, cliquez sur **Suivant** et confirmez.
5. Redémarrez BlueCaster, ou rouvrez l'écran **Adaptateur**.

**Restaurer le pilote d'origine**

1. Sous **Périphériques USB**, clic droit sur l'adaptateur > **Désinstaller l'appareil**. Si le pilote vient de Zadig, cochez aussi **Tenter de supprimer le pilote de ce périphérique**.
2. Débranchez l'adaptateur et rebranchez-le. Windows installe son propre pilote.
3. Si l'adaptateur porte alors une marque jaune (par exemple code 31), choisissez **Mettre à jour le pilote** > **Parcourir mon poste de travail pour rechercher des pilotes** > **Choisir parmi une liste de pilotes disponibles sur mon ordinateur** > **Adaptateur Bluetooth générique**.

## Étape 3 : trouver votre casque {#headphones}

Mettez le casque en mode d'association, puis cliquez sur **Ajouter un appareil > Rechercher** dans **Périphériques audio**. La recherche dure 30 secondes. Dans l'assistant, la recherche continue jusqu'à ce qu'un appareil se connecte.

### Saisir l'adresse à la main {#entering-the-address-by-hand}

Si la recherche ne trouve pas le casque, saisissez son adresse Bluetooth sous **Manuel :** et cliquez sur **Utiliser**. Tous les formats courants fonctionnent, comme `AA:BB:CC:DD:EE:FF` ou `AABBCCDDEEFF`.

Pour trouver l'adresse d'un casque associé à Windows, ouvrez **Paramètres > Bluetooth et appareils**, cliquez sur l'appareil, puis sur **Propriétés**.

### Importer les associations de Windows {#importing-pairings-from-windows}

Les casques que Windows a associés par cet adaptateur peuvent garder cette association.

- **Importer les associations de Windows**, dans l'assistant, les liste. Les appareils importés se connectent sans passer par le mode d'association.
- **Ajouter quand même** associe de nouveau un tel appareil comme un nouvel appareil.

Voir [Utilisation](usage) pour tout le reste.

---

## Firmware (adaptateurs Realtek) {#firmware}

Les adaptateurs à puce Realtek (comme le TP-Link UB500) ont besoin du firmware de Realtek. Les adaptateurs CSR n'en ont pas besoin. Pour les autres puces, voir [Adaptateurs recommandés](#adapters).

{: .note }
Sans le firmware, un adaptateur Realtek s'ouvre quand même et semble fonctionner, mais la connexion ou la diffusion échoue. Un adaptateur garde le firmware chargé tant qu'il reste alimenté : la suppression des fichiers n'a donc d'effet qu'après un redémarrage ou un rebranchement.

### Dans l'application (téléchargement guidé) {#in-the-app-guided-download}

L'écran **Adaptateur** et l'assistant indiquent l'état du firmware. **Firmware introuvable** précise aussi quels fichiers manquent. **Aucun fichier Realtek requis** signifie que la puce est réglée sur **Pas Realtek**.

**Télécharger le firmware** télécharge les fichiers depuis linux-firmware (kernel.org), les vérifie et les enregistre dans le dossier du firmware. Les fichiers ne font pas partie de BlueCaster et ne sont téléchargés que si vous le demandez.

### Téléchargement manuel {#manual-download}

1. **Ouvrir la page de téléchargement** ouvre [linux-firmware/rtl_bt](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/rtl_bt). Téléchargez les fichiers `.bin` de firmware et de configuration de votre puce (comme `rtl8761bu_fw.bin` et `rtl8761bu_config.bin`).
2. **Ouvrir le dossier du firmware** ouvre `%APPDATA%\BlueCaster\firmware`. Placez-y les deux fichiers.

{: .note }
Ces fichiers propriétaires de Realtek proviennent du projet linux-firmware. Voir [WHENCE](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/WHENCE) pour les conditions de redistribution.

### RTL8761B avec le pilote Windows de Realtek {#rtl8761b-with-realteks-windows-driver}

Si le pilote Windows de Realtek est installé, un adaptateur RTL8761B (comme le TP-Link UB500) n'a besoin d'aucun téléchargement. BlueCaster utilise le firmware du pilote.

Pour charger plutôt les fichiers du dossier du firmware, sélectionnez **Utiliser un firmware personnalisé** dans le cadre Firmware de l'adaptateur. **Utiliser le firmware du pilote** permet de revenir en arrière.

### Autres fabricants {#other-vendors}

Pour les autres fabricants, une étiquette indique d'où vient le firmware :

| Étiquette | Fabricant | Remarques |
|:--|:--|:--|
| **Du pilote de MediaTek** | MediaTek | Gardez le pilote Windows du fabricant installé |
| **Du pilote de Qualcomm** | Qualcomm | Gardez le pilote Windows du fabricant installé |
| **Du pilote Wi-Fi** | Marvell | Laissez le Wi-Fi activé |
| **Du dossier du firmware** | Intel | Voir [Détails Intel](#intel-details) |
| **Facultatif** | Broadcom | Voir [Détails Broadcom](#broadcom-details) |
| **Inutile** | CSR, Barrot, Actions, Realtek RTL8761C | |

Après le chargement, l'étiquette indique **Chargé** ou **Non chargé**.

### Réglage Puce Bluetooth {#bluetooth-chip-setting}

La liste **Puce Bluetooth** de l'écran **Adaptateur** détermine si BlueCaster envoie le firmware Realtek :

| Choix | Signification |
|:-------|:--------|
| **Auto** (par défaut) | Choisit la puce des adaptateurs Realtek connus. Les autres adaptateurs ne reçoivent pas de firmware Realtek |
| **Pas Realtek** | N'envoie jamais de firmware Realtek |
| **RTL8761BU**, **RTL8822CU**, ... | Pour un adaptateur Realtek qu'Auto ne reconnaît pas, comme un produit OEM |
| **Custom** | Envoie `custom_fw.bin` et `custom_config.bin` du dossier du firmware à la place des fichiers propres à la puce. Uniquement pour les adaptateurs Realtek que reconnaît Auto |

{: .warning }
Ne choisissez pas une puce Realtek ni **Custom** pour un adaptateur non Realtek. L'adaptateur pourrait ne pas démarrer.

---

## Adaptateurs recommandés {#adapters}

Les adaptateurs Bluetooth USB 5.0+ donnent les meilleurs résultats avec les débits élevés comme LDAC. La page [Matériel vérifié](hardware) liste les adaptateurs et casques essayés par des utilisateurs.

| Puce | Exemples de produits | Firmware | Remarques |
|:--------|:-----------------|:---------|:------|
| Realtek | TP-Link UB500, RTL8761BU | Celui du pilote de Realtek, ou [téléchargez-le](#firmware) | Le mieux testé |
| Realtek | RTL8852BD (`0BDA:B853`), RTL8852BT | Celui du pilote Windows de Realtek, ou le fichier indiqué dans le journal | Pas encore testé sur le matériel |
| Realtek | RTL8922A (`0BDA:D922`) | Celui du pilote Windows de Realtek, ou le fichier indiqué dans le journal | Fonctionne, y compris en LE Audio |
| Realtek | Dongles RTL8761C (ASUS USB-BT540, USB-BT600, Edimax `7392:F611`) | Aucun | Fonctionne d'emblée |
| Realtek | RTL8922D | – | Non pris en charge ([aider à en ajouter](chip-support)) |
| CSR | Dongles CSR8510 | Aucun | Fonctionne d'emblée |
| Barrot | Dongles Bluetooth 5.3 / 5.4 / 6.0 (`33FA:0001`, `33FA:0010`, `33FA:0012`) | Aucun | Deux retours d'utilisateurs pour l'instant |
| Barrot | Dongles Bluetooth 6.0 (`33FA:0013`, `33FA:0014`) | Aucun | Pas encore testé sur le matériel |
| Marvell | Microsoft Surface Pro / Surface Book (88W8897) | Celui du pilote Wi-Fi : laissez le Wi-Fi activé | Pas encore testé sur le matériel |
| Actions | Dongles ATS2851 (`10D7:B012`) | Aucun | Pas encore testé sur le matériel |
| Broadcom | ASUS BT400 (BCM20702), autres BCM20702 / BCM20703 / BCM43142 | Correctif facultatif ([détails](#broadcom-details)) | Fonctionne sans le correctif |
| Intel | 7260 / 3160 / 7265 / 3165 / 3168 / 8260 / 8265 / 9260 / 9560 / AX200 / AX201 / AX210 / AX211 | `ibt-*.sfi` + `ibt-*.ddc` ([détails](#intel-details)) | La lecture des fichiers depuis le pilote Intel n'est pas encore testée sur le matériel |
| MediaTek | MT7925, MT7927, MT7922, MT7921, MT7920, MT7902 (AMD RZ717, RZ738, RZ616, RZ608) | `BT_RAM_CODE_MT*_hdr.bin` du pilote de MediaTek, ou `mediatek/` dans linux-firmware | Les MT7927, MT7920 et MT7902 ne sont pas encore testés sur le matériel |
| MediaTek | MT7663 | Fichier de correctif du pilote de MediaTek, ou le fichier indiqué dans le journal | Pas encore testé sur le matériel |
| Qualcomm | WCN785x (FastConnect 7800) | Celui du pilote de Qualcomm, ou `qca/` dans linux-firmware | Fonctionne, micro compris. Un seul rapport d'utilisateur pour l'instant |
| Qualcomm | QCA61x4, QCA9377, WCN6855 (FastConnect 6900) | Celui du pilote de Qualcomm, ou `qca/` dans linux-firmware | Pas encore testé sur le matériel |
| Qualcomm Atheros | AR3012 et autres AR30xx (anciens portables) | Celui du pilote de Qualcomm Atheros, ou les fichiers indiqués dans le journal | Pas encore testé sur le matériel |
| MediaTek, Qualcomm | MT7935, MT7630, MT7650, QCA6290 | – | Non pris en charge ([aider à en ajouter](chip-support)) |

Les fichiers issus de linux-firmware ou indiqués dans le journal vont dans le dossier du firmware.

### Choisir parmi plusieurs adaptateurs {#choosing-between-several-adapters}

Si vous avez choisi un adaptateur parmi plusieurs dans l'**Assistant de configuration**, BlueCaster l'utilise. Sinon, il utilise le premier adaptateur avec WinUSB qu'il trouve. Pour en utiliser un autre, cliquez sur **Utiliser cet adaptateur** sur sa carte, sur l'écran **Adaptateur**.

### Détails Broadcom {#broadcom-details}

- BlueCaster envoie le correctif du pilote Windows de Broadcom, s'il est installé. Un fichier PatchRAM `.hcd` placé dans le dossier du firmware est prioritaire.
- Si le correctif échoue, BlueCaster vous demande de rebrancher l'adaptateur, puis n'envoie plus le correctif.
- Le correctif du pilote n'est pas encore testé sur le matériel.

### Détails Intel {#intel-details}

- Après un démarrage à froid, l'adaptateur a besoin des fichiers `ibt-*.sfi` et `ibt-*.ddc` indiqués dans le journal.
- BlueCaster les lit dans le pilote Windows d'Intel, s'il est installé. Sinon, placez dans le dossier du firmware les fichiers de `intel/` dans linux-firmware.
- Les 7260 / 3160 / 7265 / 3165 / 3168 n'ont besoin d'aucun fichier.

---

## Linux (expérimental) {#linux}

Il n'existe pas encore de version pour Linux, mais vous pouvez compiler BlueCaster [à partir des sources](building#linux). BlueCaster n'a pas encore été testé sous Linux avec de vrais adaptateurs USB, et sa fenêtre n'a pas été testée sur un vrai bureau Linux. Ce guide utilise `bluecaster-core`, le programme en ligne de commande de BlueCaster.

Sous Linux, vous n'avez aucun pilote à installer. BlueCaster peut utiliser un adaptateur de deux façons et en choisit une automatiquement :

| | Via le pilote du système | Directement |
|:--|:--|:--|
| Adaptateurs | Tous les adaptateurs Bluetooth pris en charge par Linux, y compris les adaptateurs intégrés | Certains adaptateurs USB seulement |
| Micro du casque | Non pris en charge | Pris en charge, pas encore testé sur du matériel |
| Préparation | Installer un petit programme d'aide | Installer une règle udev |
| Option pour toujours l'utiliser | `--adapter-way system` | `--adapter-way direct` |

Commencez par le pilote du système, qui fonctionne avec le plus grand nombre d'adaptateurs. Si vous préparez les deux façons, BlueCaster choisit en fonction de la puce de l'adaptateur :

- **La puce n'a pas besoin de firmware :** BlueCaster utilise l'adaptateur directement.
- **La puce a besoin d'un firmware :** BlueCaster passe par le pilote du système, qui a déjà chargé le firmware. Pour utiliser le micro du casque avec un tel adaptateur, réglez **Adaptateur > Accès à l'adaptateur** sur **Direct** ou ajoutez `--adapter-way direct`.

Aucune des deux façons n'a encore été testée avec LE Audio sur de vrais adaptateurs.

{: .warning }
Tant que BlueCaster utilise un adaptateur, le Bluetooth du système ne peut pas utiliser cet adaptateur. Les claviers, souris et autres appareils connectés via cet adaptateur sont déconnectés.

### Installer les paquets Debian {#linux-package}

Sous Debian et Ubuntu, deux paquets installent BlueCaster et préparent les deux façons en une seule fois. Vous pouvez alors ignorer les étapes manuelles ci-dessous.

- **`bluecaster` :** La fenêtre de BlueCaster.
- **`bluecaster-core` :** Le programme qui lit le son, ainsi que la configuration de l'adaptateur. La fenêtre a besoin de ce paquet.

Il n'y a pas encore de paquets à télécharger, mais vous pouvez les créer :

1. Installez les [prérequis de compilation](building#linux) et cargo-about :

   ```bash
   cargo install cargo-about --locked
   ```

2. Compilez BlueCaster, puis créez les paquets :

   ```bash
   cargo build --release --locked -p bluecaster-core-exe -p bluecaster-hci-open
   cargo build --release --locked -p bluecaster-ui
   sh packaging/linux/build-deb.sh
   ```

3. Installez les paquets :

   ```bash
   sudo apt install ./target/dist/bluecaster_*.deb ./target/dist/bluecaster-core_*.deb
   ```

4. Si votre adaptateur était déjà branché, débranchez-le, puis rebranchez-le.

Vous pouvez maintenant ouvrir BlueCaster depuis le menu des applications. Pour utiliser la ligne de commande, lancez `bluecaster-core` depuis n'importe quel dossier.

- **Sans bureau :** Installez uniquement le paquet `bluecaster-core`. BlueCaster s'exécute alors en arrière-plan ou en ligne de commande.
- **Mises à jour :** Créez et installez les nouveaux paquets. Vous n'avez aucun script à exécuter ensuite.
- **Désinstallation :** Exécutez `sudo apt remove bluecaster bluecaster-core`. Vos paramètres et vos associations sont conservés.
- **Installation manuelle antérieure :** Supprimez les anciens fichiers avec `sudo rm -rf /usr/local/libexec/bluecaster /etc/udev/rules.d/60-bluecaster.rules`.

### Démarrer BlueCaster à l'ouverture de session {#linux-autostart}

Si vous avez installé les paquets, BlueCaster peut s'exécuter en arrière-plan dès l'ouverture de votre session. Choisissez l'une de ces méthodes :

- **Depuis la fenêtre de BlueCaster :** Activez **Paramètres > Général > Lancer à l'ouverture de session**. Si **Démarrer dans la zone de notification** est aussi activé, seule l'icône de la zone de notification apparaît. Sur un bureau sans zone de notification, la fenêtre s'ouvre à la place.

- **Avec systemd :** BlueCaster redémarre aussi automatiquement après un plantage.

  ```bash
  systemctl --user enable --now bluecaster.service
  ```

  Pour désactiver ce démarrage, exécutez `systemctl --user disable --now bluecaster.service`.

- **Avec le démarrage automatique de votre bureau :** Utilisez cette méthode si vous n'avez pas installé la fenêtre et que votre système n'a pas systemd.

  ```bash
  mkdir -p ~/.config/autostart
  cp /usr/share/doc/bluecaster-core/examples/BlueCaster.desktop ~/.config/autostart/
  ```

  Pour désactiver ce démarrage, supprimez `BlueCaster.desktop` de ce dossier.

Quand BlueCaster s'exécute en arrière-plan, d'autres programmes peuvent le contrôler via son [socket](integration#socket). Pour quitter BlueCaster, exécutez `bluecaster-core --quit`.

### Utiliser le pilote du système {#linux-system-driver}

1. Compilez BlueCaster et son programme d'aide :

   ```bash
   cargo build --release -p bluecaster-core-exe -p bluecaster-hci-open
   ```

2. Installez le programme d'aide. Le script a besoin de `setcap` (paquet `libcap2-bin` sous Debian et Ubuntu, `libcap` sous Fedora).

   ```bash
   sudo sh packaging/linux/install-helper.sh
   ```

3. Démarrez BlueCaster avec l'adresse Bluetooth de votre casque :

   ```bash
   target/release/bluecaster-core --cli -d XX:XX:XX:XX:XX:XX
   ```

   Si vous avez aussi installé la règle udev et que la puce de votre adaptateur n'a pas besoin de firmware, ajoutez `--adapter-way system`.

   Si votre casque est déjà associé dans les paramètres Bluetooth du système, vous pouvez omettre `-d` : BlueCaster se connecte au premier appareil audio associé. `target/release/bluecaster-core -l` affiche les appareils associés avec leurs adresses. Vous devez tout de même associer le casque à BlueCaster : mettez-le en mode d'association la première fois.

- **Autorisations :** Le programme d'aide ouvre l'adaptateur pour BlueCaster. Vous pouvez donc exécuter BlueCaster sans `sudo`. Tous les utilisateurs de cet ordinateur peuvent utiliser le programme d'aide.
- **Mises à jour :** Relancez le script d'installation après chaque mise à jour de BlueCaster.
- **Adaptateur en cours d'utilisation :** Si BlueCaster indique que l'adaptateur est en cours d'utilisation, désactivez le Bluetooth dans les paramètres du système, puis réessayez.
- **Bluetooth désactivé :** Si BlueCaster indique que le Bluetooth est désactivé, désactivez le mode avion ou activez le Bluetooth dans les paramètres du système, puis réessayez.
- **Rendre l'adaptateur au système :** Quittez BlueCaster. Si le Bluetooth reste désactivé, activez-le dans les paramètres du système.

### Utiliser l'adaptateur directement {#linux-direct}

1. Installez la règle udev depuis le dossier des sources :

   ```bash
   sudo cp packaging/linux/60-bluecaster.rules /etc/udev/rules.d/
   sudo udevadm control --reload
   ```

2. Débranchez l'adaptateur, puis rebranchez-le.

- **Rendre l'adaptateur au système :** Quittez BlueCaster. Si le Bluetooth du système ne peut toujours pas utiliser l'adaptateur, débranchez l'adaptateur, puis rebranchez-le.
- **Firmware :** BlueCaster cherche d'abord dans son propre dossier du firmware, puis dans `/lib/firmware`. Les fichiers compressés (`.zst`, `.xz`) de `/lib/firmware` fonctionnent aussi.
- **Adaptateurs Realtek :** Le chargeur de firmware pour des adaptateurs comme le TP-Link UB500 est nouveau et n'a pas encore été testé sur du vrai matériel. Voir [Puces Realtek sous Linux](chip-support#realtek-chips-on-linux).

### Choisir l'adaptateur {#linux-choose-adapter}

Si votre ordinateur a plusieurs adaptateurs, choisissez-en un avec `-u`. Pour choisir comment BlueCaster utilise l'adaptateur, ajoutez `--adapter-way` ou, dans la fenêtre, modifiez **Adaptateur > Accès à l'adaptateur**. Les deux options de ligne de commande fonctionnent avec `--cli` et quand BlueCaster [s'exécute en arrière-plan](integration#socket).

| Option | Effet |
|:--|:--|
| `-u 0bda:8771` | Utilise l'adaptateur USB portant ces identifiants de fabricant et de produit |
| `-u hci0` | Utilise l'adaptateur que le système appelle `hci0`. `ls /sys/class/bluetooth` affiche les noms |
| `--adapter-way auto` | Choisit automatiquement comment utiliser l'adaptateur (par défaut) |
| `--adapter-way direct` | Utilise toujours l'adaptateur directement |
| `--adapter-way system` | Utilise toujours le pilote du système |

Si vous débranchez l'adaptateur, rebranchez-le sur le même port USB. BlueCaster le retrouve alors, même si son nom `hci` a changé.

### Choisir ce qui est envoyé {#linux-sound}

Pour capturer le son, BlueCaster a besoin de [PipeWire](https://pipewire.org) avec le gestionnaire de session WirePlumber. Les éditions de bureau actuelles d'Ubuntu, de Fedora et de Debian (avec GNOME) utilisent PipeWire par défaut. Sur un système qui utilise PulseAudio, passez d'abord à PipeWire.

| Option | Envoie | Vos haut-parleurs |
|:-------|:------|:--------------|
| Aucune | Le son du périphérique de sortie par défaut | Restent actifs |
| `-m virtual` | Tout ce que les applications lisent sur le périphérique de sortie **BlueCaster** | Muets |
| `-m virtual --audio-device <name>` | Le son du périphérique de sortie dont le nœud PipeWire porte ce nom | Muets, sauf si vous choisissez le périphérique des haut-parleurs eux-mêmes |
| `-m app --app <name>` | Le son d'une seule application, par exemple `firefox` | Restent actifs |

- **Pour n'entendre le son que dans votre casque**, utilisez `-m virtual`. BlueCaster ajoute un périphérique de sortie nommé **BlueCaster** et le définit comme périphérique par défaut pendant la diffusion. À la fin de la diffusion, BlueCaster rétablit votre périphérique de sortie par défaut précédent.
- **Sans option**, vos haut-parleurs restent actifs eux aussi. Si vous coupez le son des haut-parleurs, le son continue dans le casque.
- Si vous changez de périphérique de sortie par défaut pendant la diffusion, BlueCaster passe au nouveau périphérique.
- **Volume :** Quand BlueCaster [s'exécute en arrière-plan](integration#socket), le curseur de volume de vos haut-parleurs règle aussi le volume du casque, et les boutons de volume du casque déplacent ce curseur. À la fin de la diffusion, vos haut-parleurs retrouvent leur volume précédent. Avec `--cli`, les deux volumes sont indépendants.
- **Volume avec `-m virtual` :** Le curseur de volume du périphérique de sortie **BlueCaster** modifie le niveau du son envoyé au casque. Le volume propre au casque ne change pas.
- **Une seule application :** `<name>` est le nom du fichier du programme, par exemple `firefox`. Si l'application n'est pas encore lancée, BlueCaster attend son démarrage.
- **Si le son se coupe lorsque votre ordinateur est très sollicité**, recherchez `normal priority` dans le journal de BlueCaster. Si vous y trouvez ce texte, installez le paquet `rtkit` et redémarrez BlueCaster.

### Utiliser le micro du casque {#linux-microphone}

Pour utiliser le micro du casque, BlueCaster a besoin d'un [accès direct à l'adaptateur](#linux-direct).

Tant que votre casque est connecté, votre système dispose d'un périphérique d'entrée nommé **BlueCaster Microphone**. Choisissez ce périphérique comme micro dans votre application ou dans les paramètres de son du système. Le micro du casque s'active dès qu'une application enregistre, puis se désactive à la fin de l'enregistrement. Vous n'avez pas besoin de câble virtuel.

Dans la fenêtre de BlueCaster, ce réglage est déjà choisi pour tout nouveau casque. En ligne de commande, ajoutez `--headset-mic auto` :

```bash
target/release/bluecaster-core --cli -d XX:XX:XX:XX:XX:XX --headset-mic auto
```

| Option | Destination du son du micro |
|:-------|:------|
| Aucune | Le périphérique d'entrée **BlueCaster Microphone** |
| `--mic-output <name>` | Le périphérique de sortie portant ce nom |
| `--mic-output <file>.wav` | Un fichier WAV |

- Pour garder le micro activé tant que le casque est connecté, utilisez `--headset-mic` sans `auto`.
- L'utilisation du micro avec BlueCaster sous Linux n'a pas encore été testée avec un vrai casque.

### Déverrouiller le trousseau de clés {#linux-keyring}

BlueCaster utilise une clé pour chiffrer vos associations enregistrées. Cette clé est conservée dans le trousseau de votre bureau, comme GNOME Keyring ou KWallet.

- **Si votre bureau vous demande de déverrouiller le trousseau**, saisissez son mot de passe. C'est souvent celui de votre session.
- **Si vous ne déverrouillez pas le trousseau dans la minute**, BlueCaster ne peut ni lire vos associations enregistrées ni en enregistrer de nouvelles. Pour que la demande s'affiche à nouveau, redémarrez BlueCaster.
- **Si votre système n'a pas de trousseau**, BlueCaster enregistre les associations sans chiffrement dans `~/.config/bluecaster/pairing`. Seul votre compte utilisateur peut lire ces fichiers.

### Boutons multimédias, notifications et mise en veille {#linux-desktop}

- **Boutons multimédias :** Les boutons de lecture, de pause, d'arrêt et de changement de piste du casque contrôlent le lecteur multimédia en cours de lecture, ou le dernier utilisé. Le lecteur doit prendre en charge les commandes multimédias de votre bureau.
- **Informations sur la piste :** Les casques LE Audio peuvent aussi récupérer le titre, la durée et la position de la piste en cours.
- **Notifications :** Quand BlueCaster [s'exécute en arrière-plan](integration#socket), votre bureau affiche une notification lorsque le casque se connecte ou que sa batterie est faible.
- **Mise en veille :** BlueCaster se reconnecte au casque quand votre ordinateur sort de veille. Cette fonction nécessite systemd ou elogind.
- **Zone de notification :** Si votre bureau possède une zone de notification, BlueCaster y affiche une icône. Le menu de l'icône permet de connecter ou de déconnecter un appareil et de quitter BlueCaster. Sous GNOME, ces icônes nécessitent une extension.

Ces fonctions n'ont pas encore été testées avec un vrai casque ni sur un vrai bureau.

## macOS (expérimental) {#macos}

BlueCaster pour macOS est récent et n'a pas encore été testé avec de vrais adaptateurs Bluetooth ni de vrais casques. Il n'existe pas encore de version pour macOS, mais vous pouvez [compiler l'application à partir des sources](building#macos).

Il vous faut :

- **macOS 14.6 ou ultérieur**
- **Un adaptateur Bluetooth USB pour BlueCaster**

Sous macOS, vous n'avez aucun pilote à installer.

### Ouvrir BlueCaster pour la première fois {#macos-first-start}

macOS bloque les copies téléchargées de BlueCaster, comme les versions de test, car l'application n'est pas signée avec un certificat Apple. Pour autoriser l'application :

1. Ouvrez le fichier `.dmg` et faites glisser BlueCaster dans le dossier **Applications**.
2. Ouvrez BlueCaster, puis fermez le message de macOS.
3. Allez dans **Réglages Système > Confidentialité et sécurité** et cliquez sur **Ouvrir quand même**.

Sous macOS 14, vous pouvez aussi cliquer sur l'application en maintenant la touche Contrôle enfoncée, puis choisir **Ouvrir**.

### Autorisations {#macos-permissions}

macOS peut vous demander les autorisations suivantes :

| Autorisation | Utilisation par BlueCaster |
|:--|:--|
| Enregistrement de l'audio du système | Envoyer le son de votre Mac vers votre casque |
| Micro | Envoyer le son d'un micro ou d'une autre entrée audio |
| Réseau local | Partager le son avec d'autres ordinateurs de votre réseau |
| Trousseau | Protéger vos associations enregistrées |
| Notifications | Vous avertir lorsqu'un appareil se connecte ou que sa batterie est faible |

- **Si vous n'entendez rien dans le casque**, vérifiez dans **Réglages Système > Confidentialité et sécurité** que BlueCaster est autorisé à enregistrer l'audio du système.
- **Après une mise à jour**, macOS redemande l'accès au trousseau. Cliquez sur **Toujours autoriser**. macOS peut aussi redemander l'autorisation pour l'audio du système et le micro.

### Utiliser le micro du casque {#macos-microphone}

BlueCaster ne peut pas ajouter son propre micro à macOS. Pour utiliser le micro du casque dans vos applications, il vous faut un périphérique audio virtuel doté à la fois d'une sortie et d'une entrée, comme VB-CABLE.

1. Installez le périphérique audio virtuel.
2. Dans BlueCaster, ouvrez **Périphériques audio** et sélectionnez votre casque.
3. Sous **Source d'entrée**, choisissez **Auto**, puis le périphérique audio virtuel dans la liste.
4. Dans votre application, choisissez ce même périphérique audio virtuel comme micro.

- Le micro du casque s'active dès qu'une application enregistre, puis se désactive à la fin de l'enregistrement.
- Tant que votre casque est connecté, le périphérique audio virtuel est l'entrée par défaut de votre Mac. Quand le casque se déconnecte, BlueCaster rétablit l'entrée par défaut précédente.
- Ne choisissez pas ce même périphérique audio virtuel comme sortie audio de votre Mac ni comme **Source de sortie** dans BlueCaster. Sinon, les applications risquent d'enregistrer aussi le son en cours de lecture.
- Pour écouter le son de votre Mac dans le casque, vous n'avez pas besoin de périphérique audio virtuel.
- L'utilisation du micro du casque n'a pas encore été testée sur un Mac.

### Si l'adaptateur est déjà utilisé {#macos-adapter}

Quand vous branchez un adaptateur Bluetooth USB, macOS peut se l'attribuer pour son propre Bluetooth. BlueCaster signale alors que l'adaptateur est en cours d'utilisation. Désactivez le Bluetooth dans **Réglages Système > Bluetooth**, puis réessayez.

{: .warning }
Désactiver le Bluetooth déconnecte tous les appareils Bluetooth de votre Mac, y compris les claviers et les souris.

### Différences avec Windows {#macos-differences}

- **Barre des menus :** BlueCaster a une icône dans la barre des menus au lieu de l'icône de zone de notification. Le menu affiche l'état de la connexion et le niveau de batterie. Il permet aussi de connecter ou déconnecter un appareil, de changer de mode de contrôle du bruit, d'ouvrir BlueCaster et de le quitter.
- **Fermeture de la fenêtre :** Le son continue et BlueCaster reste dans le Dock. Pour arrêter BlueCaster, choisissez **Quitter BlueCaster** ou appuyez sur Cmd+Q.
- **Mises à jour :** BlueCaster vous signale les nouvelles versions, mais ne peut pas les installer. Téléchargez la nouvelle version sur la page des versions ou, s'il n'y en a pas pour macOS, [compilez-la](building#macos). Ensuite, remplacez l'ancienne application.
- **Boutons du casque :** Pour contrôler la lecture avec les boutons de lecture/pause et de changement de piste du casque, activez **Développeur > Fonctionnalités > Contrôler la lecture avec les boutons de l'appareil audio** en mode développeur. Cette fonctionnalité n'a pas encore été testée sur un Mac.
