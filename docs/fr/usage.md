---
title: Utilisation
layout: default
parent: Accueil
nav_order: 2
---

# Utilisation
{: .no_toc }

## Table des matières
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## La fenêtre

Lancez **BlueCaster** depuis le menu Démarrer, ou exécutez `bluecaster.exe`.

Cette page décrit BlueCaster sous Windows. Certaines choses fonctionnent différemment sous [Linux](#linux) et [macOS](#macos).

Le mode développeur ajoute d'autres écrans (voir [Options avancées et mode développeur](advanced)).

{: .note }
Par défaut, quand vous fermez la fenêtre, BlueCaster reste dans la zone de notification et la diffusion continue (voir [Réduire et fermer](#tray-minimize)). La fenêtre n'est qu'une vue de `bluecaster-core.exe`.

### Accueil {#home}

L'Accueil affiche une carte par appareil audio enregistré, avec son état et sa batterie.

- **Connecter** / **Déconnecter** : un seul appareil peut être connecté à la fois. **Connecter** sur un autre appareil bascule vers cet appareil.
- **Volume** : le volume du casque (voir [Volume](#volume)). Cliquez sur le haut-parleur pour couper ou rétablir le son.
- **Codec** : changez rapidement de codec, par exemple entre un codec pour les jeux et un autre pour la musique. L'appareil se reconnecte avec le nouveau codec.
  - Choisir un codec désactive la sélection automatique. Réactivez-la dans Codecs.
  - Si un autre codec que celui que vous avez choisi est utilisé, la ligne du codec en donne brièvement la raison, p. ex. **aptX Adaptive (Opus non pris en charge)**. Ensuite, il ne reste qu'un signe d'avertissement. Survolez-le pour voir la raison.
- **Paramètres des écouteurs** (expérimental ; en mode développeur uniquement tant que la fonction n'a pas été testée avec de vrais écouteurs) : les paramètres de votre modèle apparaissent quelques secondes après le début de la diffusion.
  - La batterie de chaque écouteur et du boîtier.
  - Boutons sous l'icône du casque (aussi dans la barre latérale et le volet de la zone de notification) :
    - **Contrôle du bruit** : chaque clic passe au mode suivant pris en charge par votre modèle (**Désactivé**, **Réduction du bruit**, **Transparence**, **Adaptatif**), comme le bouton des écouteurs.
    - **Connexion multipoint** (connexion simultanée à deux appareils) : active ou désactive ce paramètre. Certains écouteurs redémarrent quand ce paramètre change. Le flux se reconnecte ensuite automatiquement. Le même interrupteur se trouve dans **Autres paramètres**, sur l'écran Périphériques audio.
  - L'égaliseur propre aux écouteurs se trouve dans la boîte de dialogue [Égaliseur](#equalizer).
  - Fabricants pris en charge : Apple (AirPods, Beats), Sony, Samsung, Google (Pixel Buds), Bose, Sennheiser, Nothing, Soundcore, Jabra, 1MORE, Edifier, Audio-Technica, UGREEN, EarFun, SoundPEATS, Moondrop, realme, TOZO, JBL, Bowers & Wilkins, Huawei, Technics, Baseus, Haylou, QCY, Shokz, vivo, Xiaomi (Redmi, POCO), ainsi que les modèles récents OnePlus et OPPO. Les informations affichées dépendent de ce que chaque modèle transmet.
  - BlueCaster peut reconnaître les écouteurs SoundPEATS, EarFun, UGREEN, 1MORE, Moondrop, Technics, Shokz, Baseus et Haylou à leur façon de répondre. Si le contrôle du bruit n'apparaît pas, choisissez **Toujours** pour le fabricant dans [Fabricants](advanced#developer-vendors), puis reconnectez les écouteurs.
  - BlueCaster trouve les écouteurs QCY en Bluetooth LE : LE Audio ou les appareils auditifs doivent donc être activés.
  - Quand une autre application de ce PC contrôle les écouteurs via BlueCaster, ces paramètres affichent les valeurs choisies dans cette application. Pour les modifier, utilisez cette application. BlueCaster reprend la main à la fermeture de cette application.

### Codecs {#codecs}

Les valeurs par défaut donnent le meilleur son : la plupart des appareils n'ont besoin de rien d'autre que **Auto**.

#### Cartes de codec {#codec-cards}

- Chaque appareil audio enregistré a sa propre section de cartes de codec, de la meilleure qualité sonore à la moins bonne, sauf si vous changez leur ordre.
- **Afficher uniquement les codecs pris en charge** (activé par défaut) masque les codecs qu'un appareil n'a pas proposés lors de sa dernière connexion. Désactivez l'interrupteur pour voir aussi les cartes marquées **Non pris en charge**.
- Un appareil qui ne s'est jamais connecté (par exemple un appareil importé de Windows) n'affiche que **SBC**, que tout appareil audio Bluetooth possède, plus un éventuel codec choisi pour lui.
- Les écouteurs Huawei et Honor gardent leur carte **LDAC**, marquée **Non confirmé**, jusqu'à ce qu'ils annoncent LDAC. Ces écouteurs peuvent n'annoncer LDAC qu'une fois LDAC choisi.
- Le mode faible latence d'aptX Adaptive a sa propre carte, **aptX Adaptive LL**. Auto ne la choisit jamais.
- Un appareil LE Audio a deux cartes, **LC3** et **LC3 LL** (voir [LE Audio](#le-audio)).

#### Sélection automatique {#auto-select}

**Sélectionner automatiquement le codec pris en charge de meilleure qualité**, en haut de la page, est activé par défaut et s'applique à tous les appareils.

- Chaque appareil utilise le codec de meilleure qualité qu'il prend en charge, dans cet ordre : LHDC V5 > LDAC > aptX Adaptive > Opus > aptX HD > aptX > aptX LL > AAC > SBC XQ > SBC.
- La sélection automatique utilise les réglages par défaut : haute qualité, 24 bits si le codec le permet, et 48 kHz (ou une autre fréquence que l'appareil annonce, 44,1 kHz en premier).
- Tant que la sélection automatique est activée, BlueCaster conserve pour plus tard le codec choisi pour chaque appareil.

#### Choisir un codec {#choosing-a-codec}

Sélection automatique désactivée, cliquez sur une carte pour choisir le codec de cet appareil.

- Un appareil en cours de diffusion se reconnecte avec le nouveau codec. Le choix suivant attend la fin de la reconnexion.
- Vous pouvez aussi choisir une carte que l'appareil ne prend pas en charge. Si l'appareil refuse le codec, la connexion s'arrête avec une erreur. Choisissez une autre carte, ou activez la sélection automatique.
- Si l'appareil cesse ensuite de proposer un codec que vous avez choisi (par exemple des écouteurs passés à un autre codec), BlueCaster utilise la première carte, dans l'ordre de l'appareil, que celui-ci prend en charge (voir [Codec choisi explicitement mais non proposé](#codec-fallback)).

#### Ordre des codecs {#codec-order}

- Faites glisser les cartes d'un appareil pour classer ses codecs dans votre propre ordre. Sélection automatique désactivée, vous pouvez aussi appuyer sur Alt et une touche fléchée sur une carte.
- BlueCaster utilise la première carte prise en charge pour la sélection automatique, pour un appareil sans codec choisi, et à la place d'un codec choisi que l'appareil ne prend pas en charge.
- FastStream et SSC ne servent que si vous les choisissez, quelle que soit leur place.

#### Réglages par codec {#codec-settings}

**...** sur une carte ouvre les réglages de ce codec. La sélection automatique ne les utilise jamais.

- Modifier un réglage du codec utilisé reconnecte l'appareil. Seul le **Bitpool** change sans reconnexion.
- Chaque codec garde ses propres réglages. aptX Adaptive et aptX Adaptive LL gardent eux aussi des réglages distincts.
- Seules sont proposées les options que le codec prend en charge et que l'appareil a annoncées. Désactivez **Afficher seulement les options prises en charge** pour tout voir, marqué *(non pris en charge)*. L'appareil peut refuser ces options supplémentaires. Quand vous réactivez l'interrupteur, tout ce que l'appareil n'a pas annoncé revient à Auto.
  - Quand l'interrupteur est désactivé, le bitpool SBC et SBC XQ peut monter jusqu'à 250 au lieu de 53. Cela permet de tester le comportement de l'appareil à des débits élevés. Si une trame SBC ne tient pas dans un paquet multimédia, BlueCaster baisse le bitpool jusqu'à ce qu'elle tienne. Un bitpool supérieur à 53 peut entraîner la reconnexion de l'appareil.

| Réglage | Codecs | Choix |
|:--------|:-------|:------|
| **Qualité** | LDAC | **Haute** / **Moyenne** / **Basse** (990 / 660 / 330 kbps) |
| | LHDC V5 | **Haute** / **Moyenne-haute** / **Moyenne** / **Basse** (1000 / 900 / 500 / 400 kbps). Grisée quand l'ABR est activé : l'ABR reste à 400 kbps ou moins |
| | aptX Adaptive | **Haute**. **aptX Adaptive LL** : 265 kbps, 48 kHz, sans ABR (voir [aptX Adaptive](#aptx-adaptive)) |
| | AAC, Opus, SBC, SBC XQ | **Haute** uniquement : le débit le plus élevé que l'appareil accepte. L'ABR ou le VBR le font encore varier |
| | SSC | **Haute** uniquement : 192 kbps, ou 584 kbps à 96 kHz (voir [SSC](advanced#ssc)) |
| | aptX, aptX HD, aptX LL, FastStream | Fixée par le codec |
| **ABR** | LDAC, LHDC V5, aptX Adaptive, SBC, SBC XQ, SSC | Baisse le débit sur une liaison faible (voir [ABR](#abr)). AAC a le **VBR** à la place |
| **Faible latence** | LHDC V5, sur les appareils qui l'annoncent | Voir ci-dessous |
| **Fréquence d'échantillonnage** | Tous | Uniquement les fréquences que l'appareil annonce. Auto : 48 kHz, sinon une autre fréquence annoncée (44,1 kHz en premier). Auto ne choisit jamais 96 kHz, qui ajoute de la latence sans gain audible (Windows mixe en 48 kHz) |
| **Profondeur de bits** | LDAC, LHDC V5, SSC | 16 ou 24 bits, selon ce que l'appareil annonce. Auto : 24 bits |
| | aptX HD, aptX Adaptive | 24 bits |
| | Les autres | 16 bits |
| **Bitpool** | SBC, SBC XQ | Un curseur à deux poignées : le maximum est le bitpool utilisé, le minimum la limite jusqu'où l'ABR peut descendre. **Auto** rétablit les deux. Le bitpool de SBC XQ va jusqu'à 47 à 44,1 kHz et 43 à 48 kHz |

Les débits d'AAC et de LHDC V5 restent dans le maximum annoncé par l'appareil.

**Faible latence** de LHDC V5 : avec l'ABR désactivé, le débit commence à 500 kbps, puis passe à 900 et à 1000 kbps tant que la connexion suit. Si la connexion ne suit plus, le débit descend par paliers, puis remonte après un moment sans problème.

Le mode développeur ajoute d'autres options de codec, comme la structure des trames SBC (voir [Options des codecs](advanced#developer-codec-options)).

#### OPPO Hi-Res {#oppo-hi-res}

Les écouteurs OPPO peuvent diffuser LHDC V5 à un débit plus élevé une fois le Hi-Res activé.

- Quand LHDC V5 diffuse vers des écouteurs OPPO qui annoncent un débit maximal, BlueCaster leur demande une fois d'activer le Hi-Res. Ce n'est pas le cas avec la qualité **Basse** ni avec l'ABR.
- Les écouteurs se reconnectent une fois, et l'Accueil vous signale quand le Hi-Res a augmenté leur débit.
- Si le Hi-Res n'a pas augmenté le débit, BlueCaster le désactive de nouveau.

#### Codecs d'appel {#call-codecs}

Tant que le micro d'un appareil classique est ouvert, les cartes affichent les codecs d'appel à la place des codecs de musique : LC3 (32 kHz), mSBC (16 kHz) et CVSD (8 kHz).

- En **sélection automatique**, la liaison d'appel choisit le meilleur codec pris en charge des deux côtés.
- Sélection automatique désactivée, cliquez sur une carte pour choisir le codec d'appel. Si le casque ne le prend pas en charge, BlueCaster utilise le codec inférieur suivant.

Tant que le micro d'un appareil LE Audio est ouvert, une carte **Micro** (LC3, mono) apparaît. Sélection automatique désactivée, son **...** règle la fréquence d'échantillonnage du micro. Un changement de fréquence reconnecte l'appareil.

### Périphériques audio {#audio-devices}

#### Ajouter un appareil {#adding-a-device}

1. Mettez le casque en mode d'association.
2. Dans **Périphériques audio**, cliquez sur **Ajouter un appareil**, puis sur **Rechercher**. BlueCaster cherche les appareils à proximité pendant 30 secondes.
3. Cliquez sur **Ajouter** à côté de l'appareil. BlueCaster enregistre l'appareil et le connecte.

- Si la recherche ne trouve pas un appareil, saisissez son adresse sous **Manuel :** et cliquez sur **Ajouter**.
- Le casque voit l'adaptateur sous le nom de votre ordinateur suivi de BlueCaster, p. ex. *Taro-PC (BlueCaster)*.
- Si Windows a déjà associé l'appareil, BlueCaster vous le signale d'abord. Une association faite via cet adaptateur peut être importée (voir [Importer les associations de Windows](#import-pairings)).

{: .warning }
Supprimer un appareil efface aussi ses réglages et son association. Il faudra associer l'appareil de nouveau pour qu'il puisse se connecter.

#### Source de sortie {#output-source}

- Choisissez **Sortie par défaut de Windows**, un périphérique de sortie sous **Sorties audio**, un périphérique virtuel ou une application (voir [Modes de capture](#capture-modes)).
- La source de départ d'un nouvel appareil dépend des câbles installés (voir [Câbles pour le micro](#microphone-cables)).
- À côté de la liste figure le format dans lequel Windows mixe le périphérique capturé. Le format passe en ambre quand le casque diffuse dans un autre format. La diffusion fonctionne quand même, avec une conversion.

#### Source d'entrée {#input-source}

**Source d'entrée** envoie le micro du casque vers Windows pour les appels et le chat vocal.

- BlueCaster joue le micro dans un câble audio virtuel comme VB-CABLE.
- La liste nomme chaque câble d'après le côté depuis lequel les applications enregistrent (*CABLE Output* pour VB-CABLE). Choisissez ce côté comme micro dans vos applications.
- Tant que l'appareil est connecté, ce câble est le micro par défaut de Windows. L'ancien micro par défaut revient quand l'appareil se déconnecte.
- **Auto** : n'ouvre le micro que lorsqu'une application enregistre depuis le câble. Le reste du temps, la lecture garde toute sa qualité.

**Désactivé** et le bouton micro de l'Accueil et du volet sont un seul et même réglage. Le bouton rétablit le mode précédent.

#### Pendant que le micro est ouvert {#microphone-open}

- Un appareil classique joue par sa connexion d'appel : en mono, en qualité d'appel (CVSD, mSBC ou LC3). Quand le micro se ferme, l'appareil revient à son codec sans se reconnecter.
- Un appareil LE Audio continue de jouer en LC3. La lecture passe alors à la fréquence d'échantillonnage du micro, 32 kHz en général. Le son se coupe un instant quand le micro s'ouvre ou se ferme.
- Certains casques peuvent refuser le micro, ou afficher un appel en cours alors qu'il n'y en a pas.

Dans la barre latérale, sur l'Accueil et dans le volet, une ligne **Micro :** sous le codec indique le codec et la fréquence du micro (*Micro : mSBC 16 kHz*). Un point rouge signale un micro ouvert.

Le bouton micro à côté de cette ligne :

| Bouton | Signification |
|:-------|:--------------|
| En pointillés | Auto attend une application |
| Signe d'avertissement | Le micro n'a pas pu s'ouvrir. Survolez le bouton pour voir la raison |

#### Réglages du micro {#microphone-adjustments}

**Réglages du micro**, tout en bas, traite le micro avant qu'il n'arrive aux applis.

| Réglage | Rôle |
|:--------|:-----|
| **Gain** | De -12 à +24 dB. Un limiteur empêche un micro amplifié de saturer |
| **Réduction du bruit** | Supprime les bruits de fond constants, comme un ventilateur ou un ronflement. Ajoute environ 20 ms de délai |
| **Noise gate** | Coupe le micro tant qu'il reste sous le niveau choisi |
| **Compresseur** | Uniformise le volume de votre voix : renforce les passages faibles et atténue les passages forts |

Le test **Micro** de **Diagnostic** enregistre le micro tel que les applis l'entendent.

#### Câbles pour le micro {#microphone-cables}

Si un câble est installé, le micro d'un nouvel appareil joue dans ce câble : VB-CABLE en premier, sinon le Hi-Fi Cable, sauf si le Hi-Fi Cable est la **Source de sortie** de l'appareil. Le micro démarre sur **Auto**.

| Câbles installés | Le son vient de | Le micro joue dans |
|:-----------------|:----------------|:-------------------|
| Les deux | Le Hi-Fi Cable | VB-CABLE |
| Un seul | L'audio d'un écran ou d'un téléviseur s'il y en a un, sinon la sortie par défaut de Windows | Ce câble |
| Aucun, avec l'audio d'un écran ou d'un téléviseur et une carte son | L'écran ou le téléviseur | La carte son, micro réglé sur **Désactivé** |
| Aucun, dans les autres cas | La sortie par défaut de Windows | – |

Un appareil qui ne prend en charge que LE Audio démarre toujours sur **Sortie par défaut de Windows**.

*CABLE Input* et *CABLE Output* sont les deux extrémités d'un même câble. Pour une source de sortie virtuelle et le micro à la fois, il faut donc deux câbles (voir [Câbles virtuels](#virtual-cables)) :

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart LR
    apps["Applications"] --> hifi["Hi-Fi Cable"] --> bc1["BlueCaster"] --> hp["Casque"]
    mic["Micro<br>du casque"] --> bc2["BlueCaster"] --> vb["VB-CABLE"] --> rec["Applications qui<br>utilisent le micro"]
```

- Quand vous installez un câble plus tard, BlueCaster configure de nouveau les appareils qu'il a configurés automatiquement. Une source de sortie ou un micro que vous avez choisis vous-même restent tels quels.
- La liste **Source d'entrée** exclut le câble que BlueCaster capture, et la liste **Source de sortie** exclut le câble dans lequel joue le micro.

Avertissements sous **Source d'entrée** :

- Les côtés lecture et enregistrement du Hi-Fi Cable tournent à des fréquences d'échantillonnage différentes dans les paramètres de son de Windows. Si les applications n'entendent rien, réglez les deux sur la même fréquence.
- Le câble du micro est la sortie par défaut de Windows. Les applications entendraient la lecture mélangée au micro.

#### Égaliseur {#equalizer}

**Égaliseur** façonne le son envoyé à un appareil avec jusqu'à 16 points. L'égaliseur est désactivé par défaut. Un nouvel égaliseur démarre avec dix points à plat, aux fréquences standard d'un égaliseur 10 bandes.

| Action | Comment |
|:-------|:--------|
| Ajouter un point | Double-cliquez sur le graphique, ou cliquez sur **Ajouter un point** |
| Déplacer un point | Faites-le glisser : gauche/droite change la fréquence, haut/bas le gain (±12 dB) |
| Changer sa largeur (Q) | Tournez la molette de la souris au-dessus du point |
| Changer son type ou le supprimer | Cliquez dessus avec le bouton droit : **Cloche**, **Plateau grave**, **Plateau aigu**, **Coupe-bas**, **Coupe-haut** |
| Saisir des valeurs exactes | Cliquez sur un point et utilisez les champs sous le graphique |
| Utiliser le clavier | Atteignez un point avec Tab ; les touches fléchées le déplacent (Maj : pas plus grands), Page préc. / Page suiv. changent le Q, Suppr le supprime |
| Enregistrer les points dans un fichier | **Exporter** : au format Equalizer APO, qu'utilisent aussi AutoEq et beaucoup d'autres applications d'égalisation |
| Charger des points depuis un fichier | **Importer** : remplace les points par un égaliseur paramétrique d'Equalizer APO ou d'AutoEq (.txt), jusqu'à 16 filtres. BlueCaster règle lui-même le préampli |
| Enregistrer les points comme préréglage | Saisissez un nom dans **Nom du préréglage**, puis cliquez sur **Enregistrer le préréglage**. Un préréglage du même nom est remplacé |
| Changer de préréglage | Choisissez-le dans **Préréglage**. Les préréglages sont communs à tous les appareils |

- Les changements s'appliquent pendant la diffusion, sans reconnexion.
- Pour éviter que les hausses ne saturent, BlueCaster baisse le niveau de la plus forte hausse de la courbe. Monter une bande rend donc le reste plus faible, plutôt que cette bande plus forte.

**Égaliseur du casque**, en bas de la boîte de dialogue, règle l'égaliseur propre aux écouteurs, avec les mêmes préréglages et bandes que l'application du fabricant. Il apparaît pendant la diffusion vers des écouteurs pris en charge (voir [Accueil](#home) pour la liste des fabricants).

- Le réglage est enregistré dans les écouteurs. Il s'applique donc aussi quand vous écoutez sur votre téléphone.
- Choisissez **Personnalisé** pour afficher un curseur pour chaque bande.
- L'égaliseur de BlueCaster et celui des écouteurs s'additionnent. Pour affiner le son sur le PC, choisissez un préréglage plat dans l'égaliseur du casque.

#### Tous les appareils audio {#all-audio-devices}

**Tous les appareils audio**, au-dessus de la liste, regroupe les interrupteurs qui s'appliquent à tous les appareils :

- **Synchro du volume Windows** (voir [Volume](#volume))
- **Limite de volume** (voir [Volume](#volume))
- **Contrôler la lecture avec les boutons de l'appareil audio** (voir [Boutons du casque](#headphone-buttons))
- **Reconnecter automatiquement** (voir [Délais de connexion dépassés](#connection-timeouts))
- **Se connecter au dernier appareil utilisé au démarrage** (voir [Reconnexion](#reconnecting))

En mode développeur, **Tous les appareils audio** comporte aussi un onglet **Développeur**, où vous définissez comment BlueCaster reconnecte un casque sorti de portée (voir [Reconnecter hors de portée](advanced#away-reconnect)).

### Diagnostic

#### Onglets et outils {#diagnostics-tabs}

| Onglet ou outil | Ce qu'il affiche |
|:----------------|:-----------------|
| **Flux** | Pendant la diffusion : débit, paquets abandonnés, file d'envoi et délai signalé (voir [Qualité de liaison et AFH](#link-quality)). Avec le micro du casque ouvert, aussi la liaison d'appel et une carte **Micro** |
| **Radio** | Le signal, le temps radio et les canaux AFH pendant la diffusion. Affiche aussi les canaux Bluetooth, sur 79, que la liaison utilise, avec les canaux Wi-Fi et des conseils pour une liaison plus propre (voir [L'onglet Radio](advanced#radio-tab)) |
| **Capture audio** | Pendant la diffusion : la **Source de sortie**, son format et l'audio perdu parce que le PC n'a pas suivi |
| **Détails du codec** | En mode développeur, pendant la diffusion : la charge utile média et les trames du codec, et ce que l'appareil annonce à côté de ce qui est utilisé |
| **Micro** | Teste le micro du casque d'un appareil classique : **Enregistrer** enregistre jusqu'à 10 secondes, **Écouter** lit l'enregistrement dans le casque. Pas encore pour LE Audio |
| **Déroulement de la connexion** | Les onze étapes de la dernière tentative de connexion, chacune marquée OK, Avertissement ou Échec |
| **Journal** | Le journal en direct, filtré par niveau, par texte ou sur la tentative en cours. **Ouvrir le dossier des journaux** ouvre les fichiers journaux, qui ne sont pas masqués |
| **Démarrer la capture HCI** | Enregistre le trafic Bluetooth (voir [Vérifier le flux média](advanced#verify-stream)) |
| **Copier le diagnostic** | Un résumé pour un rapport de bogue : version, système, adaptateur, appareil audio, déroulement, avertissements et journal récent |

**Masquer les adresses Bluetooth** (activé par défaut) remplace les adresses et les noms d'appareils par `<addr-1>`, `<device-1>`, etc. Le masquage cache aussi les numéros de série USB, les chemins de fichiers et votre nom d'utilisateur. Les rapports de plantage et les textes d'erreur copiés sont masqués de la même façon.

#### Signaler un problème {#report-a-problem}

1. Sous **Journalisation détaillée**, choisissez **Détaillée (debug)** ou **Tout (trace, 1 heure)**.
2. Reproduisez le problème.
3. Sous **Paquet de diagnostic**, cliquez sur **Enregistrer…**, et choisissez d'inclure ou non les captures HCI. BlueCaster enregistre un seul `.zip` avec les journaux, les rapports de plantage, les informations système, les paramètres (jamais les clés de liaison) et l'enregistreur HCI permanent.
4. Cliquez sur **Signaler sur GitHub** pour ouvrir un nouveau rapport de bogue prérempli avec les informations de diagnostic. Glissez-y le paquet.

- Le niveau debug reste actif 24 heures, même après un redémarrage, puis se désactive automatiquement.
- Les paquets sont enregistrés dans `logs\bundles\` du dossier des paramètres. Les 3 plus récents sont conservés.

{: .note }
Laissez les captures HCI désactivées, sauf si on vous les a demandées. Les captures HCI du paquet ne contiennent ni audio, ni adresses Bluetooth, ni noms d'appareils, ni clés d'association. Si vous incluez les captures HCI et avez utilisé **Lire les infos de la puce** en mode développeur, le paquet contient aussi ce rapport, avec l'adresse de l'adaptateur.

#### Toujours enregistré {#always-recorded}

BlueCaster enregistre aussi certaines données en permanence, pour qu'un problème survenu une seule fois puisse quand même être analysé :

- **Enregistreur HCI permanent** : les dernières minutes de trafic Bluetooth, sans les clés d'association, enregistrées dans `logs\hci\` quand un flux échoue ou qu'une connexion est perdue. Les 10 fichiers les plus récents sont conservés.
- **Rapports de plantage** : un fichier texte dans `logs\crash\` et, sous Windows, un minidump. Les 5 plus récents par programme sont conservés.
- **Journaux** : le journal d'une journée normale fait bien moins de 1 Mo, et 7 jours sont conservés. Avec la journalisation détaillée, le fichier d'une journée contient au plus 100 Mo de lignes debug.

### Adaptateur

#### Liste des adaptateurs {#adapter-list}

- **Pilote** est **Pilote d'origine** (celui installé par Windows ou le fabricant) ou **WinUSB** (celui qu'utilise BlueCaster).
- La plupart des adaptateurs affichent leur adresse et leur version Bluetooth une fois que le Bluetooth de Windows ou BlueCaster les a utilisés. Les adaptateurs Realtek affichent leur adresse dès le départ.

#### Pilote et firmware {#adapter-driver-firmware}

- **Remplacer par le pilote WinUSB** / **Restaurer le pilote d'origine** (voir [Installation](setup#winusb)). Windows demande chaque fois l'autorisation de l'administrateur.
- La restauration transmet aussi à Windows les associations plus récentes de BlueCaster, pour les appareils que Windows avait associés via cet adaptateur. Ces appareils se connectent alors dans Windows sans nouvelle association.
- **Puce Bluetooth** propose **Télécharger le firmware**, **Ouvrir la page de téléchargement** et **Ouvrir le dossier du firmware** (voir [Firmware](setup#firmware)). Les adaptateurs d'autres fabricants indiquent l'origine de leur firmware, comme **Du pilote de MediaTek** ou **Inutile**.
- Un adaptateur Realtek dont le firmware vient du pilote Windows de Realtek affiche **Utiliser un firmware personnalisé**. **Utiliser le firmware du pilote** permet de revenir en arrière.

{: .note }
**Limitation :** la restauration ne transmet pas les clés LE à Windows. Un appareil que Windows utilise en LE (LE Audio) doit être associé de nouveau dans Windows. Le mode développeur permet d'essayer de copier les clés LE (voir [Débogage](advanced#developer-debug)).

#### Adaptateurs que BlueCaster ne peut pas utiliser {#unsupported-adapters}

Un adaptateur que BlueCaster ne peut pas utiliser (certains modèles MediaTek, Qualcomm et Realtek) garde son pilote. Ses boutons WinUSB et firmware sont désactivés. Avec **Outils de la puce et adaptateurs non pris en charge** activé dans **Outils > Choisir les outils**, vous pouvez quand même lui attribuer WinUSB et lire les détails de la puce pour un rapport (voir [Puce](advanced#developer-chip)).

#### Bluetooth et Wi-Fi {#adapter-bluetooth-wifi}

- **Éviter les canaux Wi-Fi**, dans l'onglet **Radio** : Auto, Désactivé ou Manuel (voir [Éviter les canaux Wi-Fi](#avoid-wifi)).
- **Pile Bluetooth** : l'état du Bluetooth, et **Redémarrer le Bluetooth**.

#### Deux adaptateurs {#two-adapters}

- Dès que deux adaptateurs ont WinUSB, chaque carte propose **Utiliser cet adaptateur**. Le Bluetooth redémarre alors sur cet adaptateur, et un flux en cours se reconnecte.
- **Choisir automatiquement** revient au premier adaptateur trouvé.
- Un adaptateur choisi mais pas encore utilisé, par exemple parce qu'un autre programme l'occupe, est marqué **Choisi**.

### Paramètres

| Onglet | Paramètres |
|:--------|:-----------|
| Général | Apparence: Langue, thème (Système / Clair / Sombre), ordre des appareils (Par nom / Par date d'ajout)<br>Démarrage: **Démarrer avec Windows** et **Démarrer dans la zone de notification** (voir [Démarrer avec Windows](#autostart)), **Réduire dans la zone de notification** et **Ouvrir la petite fenêtre depuis** (voir [Zone de notification et volet](#tray))<br>Notifications: **Notifier lorsqu'un appareil se connecte** (activé par défaut) ; **Prévenir quand la batterie est faible** : **Sous 20%** (par défaut), **Sous 10%**, **Sous 5%** ou **Jamais**, une fois par connexion<br>**Demander un rapport lorsqu'un appareil fonctionne bien** (activé par défaut) : l'accueil pose la question après 30 minutes de lecture sans problème sur au moins deux jours. Le rapport s'ouvre dans le navigateur, et rien n'est envoyé tant que vous ne l'envoyez pas |
| Raccourcis | Raccourcis pour **Connecter ou déconnecter**, **Déconnecter**, **Passer à l’appareil suivant**, **Augmenter le volume**, **Baisser le volume**, **Activer ou désactiver le micro**, **Changer le mode du micro du casque**, **Activer ou désactiver l'égaliseur**, **Ouvrir BlueCaster**, **Ouvrir ou fermer la petite fenêtre** et **Réinitialiser le retard audio** (voir [Délai qui augmente](#growing-delay)). |
| Mises à jour | **Rechercher des mises à jour**, **Rechercher les mises à jour au démarrage**, **Inclure les préversions dans les mises à jour**, **Mettre à jour maintenant** (voir [Mises à jour](#updates)) |
| Avancé | **Priorité audio renforcée** (Windows, désactivée par défaut) : peut réduire les coupures audio quand le PC est très sollicité<br>**Mode développeur** (voir [Options avancées et mode développeur](advanced#developer-mode)), **Ouvrir le dossier des paramètres**, **Lancer la configuration**, **Sauvegarder**, **Restaurer**, **Réinitialiser tous les paramètres** |

- Les raccourcis fonctionnent dans toutes les applications, y compris les jeux.
- Pour définir un raccourci, sélectionnez son bouton et appuyez sur les touches : Ctrl, Alt, Maj ou Win avec une lettre, un chiffre, F1 à F24, Espace, une touche de direction, Inser, Suppr, Début, Fin, Page préc., Page suiv. ou une touche du pavé numérique autre qu’Entrée. Les chiffres et la touche décimale du pavé numérique ne fonctionnent que si Verr Num est activé.
- Sous **Adaptateur Bluetooth**, il y a un raccourci pour chacune des deux [options de l'adaptateur dans le menu de la zone de notification](#tray-adapter).
- Sous **Contrôle du bruit**, les écouteurs avec contrôle du bruit ont un raccourci pour chaque mode, ainsi que **Mode suivant** et **Désactivé**. Appuyez une fois sur le raccourci d'un mode pour l'activer, puis de nouveau pour désactiver le contrôle du bruit. **Mode suivant** passe au mode suivant pris en charge par les écouteurs. Ces raccourcis apparaissent en mode développeur ou quand les écouteurs connectés proposent le contrôle du bruit.

**À propos** affiche la version, les licences et la fenêtre des câbles audio virtuels.

### Configuration au premier lancement

L'**Assistant de configuration** s'ouvre au premier démarrage, jusqu'à ce que vous l'ayez terminé ou ignoré une fois. **Paramètres > Avancé > Lancer la configuration** le rouvre. Voir [Installation](setup#first-run).

## Zone de notification et volet {#tray}

- **Clic gauche** sur l'icône pour ouvrir le volet.
- **Clic droit** pour le menu : **Ouvrir BlueCaster**, vos appareils (cliquez sur un appareil pour le connecter ; au-delà de 10, les suivants sont sous **Autres appareils**), les modes de **Contrôle du bruit** pendant la diffusion vers des écouteurs avec contrôle du bruit, **Déconnecter** et **Quitter**.
- Pendant la diffusion, le menu peut aussi proposer **Volume** (si le casque indique son volume), **Micro du casque** avec ses modes (si **Micro pour les applis** est configuré), **Égaliseur** (si un [égaliseur](#equalizer) est configuré pour l'appareil) et **Réinitialiser le retard audio** (voir [Délai qui augmente](#growing-delay)).
- En mode développeur, activez **Développeur > Fonctionnalités > Afficher le niveau de batterie sur l'icône de la zone de notification** pour afficher sous forme de nombre le niveau de batterie de l'appareil vers lequel vous diffusez. Si l'appareil n'indique pas son niveau de batterie, l'icône BlueCaster reste affichée.

### Basculer l'adaptateur depuis la zone de notification {#tray-adapter}

Le menu de la zone de notification permet de passer l'adaptateur Bluetooth de BlueCaster à Windows, et inversement :

- **Rendre l'adaptateur à Windows** arrête la diffusion, puis Windows peut de nouveau utiliser l'adaptateur.
- **Utiliser l'adaptateur avec BlueCaster et connecter** reprend l'adaptateur et connecte le dernier appareil utilisé. Cette option apparaît si BlueCaster a déjà utilisé l'adaptateur. Les appareils associés à Windows par cet adaptateur ne fonctionnent plus tant que vous ne le rendez pas à Windows.

Windows demande chaque fois l'autorisation de l'administrateur. Si vous devez d'abord faire un choix, l'écran **Adaptateur** s'ouvre à la place. C'est le cas, par exemple, s'il faut supprimer un package de pilotes ou si une souris cesserait de fonctionner dans Windows.

### Où s'ouvre le volet {#flyout-position}

**Paramètres > Général > Ouvrir la petite fenêtre depuis** :

| Choix | L'icône de la zone de notification ouvre | Le volet |
|:------|:-----------------------------------------|:---------|
| **Icône de la zone de notification** (par défaut) | Le volet | S'ouvre depuis l'icône de la zone de notification |
| **Paramètres rapides (bouton de volume)** (Windows 11) | La fenêtre principale | S'ouvre avec les Paramètres rapides, par-dessus leurs panneaux, et se ferme avec eux |
| **Nulle part** | La fenêtre principale | Ne s'ouvre pas |

### Réduire et fermer {#tray-minimize}

- Avec **Paramètres > Général > Réduire dans la zone de notification** activé (par défaut), réduire ou fermer la fenêtre ne fait que la masquer dans la zone de notification. La diffusion continue.
- Si ce réglage est désactivé, la fenêtre se réduit dans la barre des tâches, et la fermer quitte BlueCaster.
- **Quitter** dans le menu de la zone de notification, ou **Paramètres > Quitter BlueCaster**, arrête la diffusion, libère l'adaptateur et ferme complètement BlueCaster.

## Démarrer avec Windows {#autostart}

Avec **Paramètres > Général > Démarrer avec Windows** activé, BlueCaster démarre à l'ouverture de votre session et ouvre la fenêtre principale. Si **Démarrer dans la zone de notification** est aussi activé, seule l'icône de la zone de notification apparaît. Ces deux options sont désactivées jusqu'à ce que la [première configuration](setup#first-run) les active.

## Linux (expérimental) {#linux}

La fenêtre de BlueCaster n'a pas encore été testée sur un vrai bureau Linux ni avec un vrai casque. Pour installer BlueCaster et préparer votre adaptateur, consultez [Installation](setup#linux).

Sous Linux, voici ce qui change par rapport à Windows :

- **Ouverture de la fenêtre :** Ouvrez BlueCaster depuis le menu des applications. Si vous n'avez pas installé les [paquets Debian](setup#linux-package), exécutez `target/release/bluecaster` dans le dossier des sources. La fenêtre prend en charge Wayland et X11.
- **Zone de notification :** Si votre bureau possède une zone de notification, BlueCaster y affiche une icône. Sous GNOME, ces icônes nécessitent une extension. Cliquez sur l'icône pour ouvrir la fenêtre. Il n'y a pas de volet sous Linux.
- **Fermeture de la fenêtre :** Le son continue. Pour arrêter BlueCaster, choisissez **Paramètres > Quitter BlueCaster** ou exécutez `bluecaster-core --quit`. Si votre bureau possède une zone de notification, vous pouvez aussi désactiver **Paramètres > Général > Réduire dans la zone de notification à la fermeture**. Fermer la fenêtre quitte alors BlueCaster.
- **Démarrage automatique :** Activez **Paramètres > Général > Lancer à l'ouverture de session**. La fenêtre de BlueCaster s'ouvre à chaque ouverture de session. Si votre bureau possède une zone de notification, vous pouvez aussi activer **Démarrer dans la zone de notification** pour n'afficher que l'icône.
- **Source de sortie :** Choisissez **Sortie par défaut du système**, une sortie audio, une application ou le périphérique virtuel **BlueCaster**. Avec le périphérique virtuel, vous n'entendez le son que dans votre casque. Vous n'avez pas besoin de câble virtuel. La capture du son nécessite [PipeWire](setup#linux-sound).
- **Volume :** **Synchro du volume Windows** s'appelle **Synchro du volume système**.
- **Boutons du casque :** Les boutons contrôlent le lecteur multimédia en cours de lecture, ou le dernier utilisé. Le lecteur doit prendre en charge les commandes multimédias de votre bureau.
- **Mises à jour :** BlueCaster vous signale les nouvelles versions, mais ne peut pas les installer. Téléchargez les nouveaux paquets sur la page des versions ou, s'il n'y en a pas pour votre système, compilez-les. Ensuite, [installez les paquets](setup#linux-package).
- **Dossier des paramètres :** BlueCaster conserve ses paramètres dans `~/.config/bluecaster`.
- **Pilotes :** Linux n'a besoin d'aucun pilote. BlueCaster n'affiche donc pas les boutons de pilote et ne peut pas importer les associations de Windows.
- **Accès à l'adaptateur :** Dans **Adaptateur**, choisissez si BlueCaster utilise l'adaptateur directement ou par le pilote du système. **Auto** affiche son choix entre parenthèses. La page [Installation](setup#linux) compare les deux méthodes.
- **Micro :** Choisissez **BlueCaster Microphone** comme micro dans votre application. Le micro du casque n'est activé que lorsqu'une application enregistre. BlueCaster a besoin d'un [accès direct à l'adaptateur](setup#linux-microphone).
- **Raccourcis clavier :** Votre bureau doit permettre aux applications d'enregistrer des raccourcis, comme le font les versions actuelles de GNOME et de KDE Plasma. Sur les autres bureaux, l'onglet **Raccourcis** n'apparaît pas dans les **Paramètres**. Utilisez Super au lieu de Win. Votre bureau peut vous demander de confirmer les raccourcis. Vous pouvez aussi les modifier dans les paramètres du bureau.

## macOS (expérimental) {#macos}

BlueCaster pour macOS n'a pas encore été testé avec de vrais adaptateurs Bluetooth ni de vrais casques. Pour commencer, consultez [Installation](setup#macos).

Sur un Mac, voici ce qui change par rapport à Windows :

- **Barre des menus :** BlueCaster a une icône dans la barre des menus au lieu de l'icône de zone de notification et du volet. Le menu affiche l'état de la connexion et le niveau de batterie. Il permet aussi de connecter ou déconnecter un appareil, de régler le volume, de changer le mode du micro du casque, de réinitialiser le retard audio, d'activer ou de désactiver l'égaliseur, de changer de mode de contrôle du bruit, d'ouvrir BlueCaster et de le quitter.
- **Fermeture de la fenêtre :** Le son continue et BlueCaster reste dans le Dock. Cliquez sur l'icône du Dock pour rouvrir la fenêtre. Pour arrêter BlueCaster, choisissez **Quitter BlueCaster** ou appuyez sur Cmd+Q.
- **Démarrage automatique :** Activez **Paramètres > Général > Lancer à l'ouverture de session**. La fenêtre de BlueCaster s'ouvre à chaque ouverture de session sur votre Mac.
- **Réglages :** Vous pouvez aussi choisir **BlueCaster > Réglages…** dans la barre des menus ou appuyer sur Cmd+, (virgule).
- **Raccourcis clavier :** Utilisez Contrôle, Option et Commande au lieu de Ctrl, Alt et Win.
- **Notifications :** macOS vous demande l'autorisation lorsque BlueCaster doit afficher sa première notification. Si vous refusez les notifications, les options correspondantes n'apparaissent pas dans les **Paramètres**. Vous pouvez modifier votre choix dans **Réglages Système > Notifications**.
- **Source de sortie :** Choisissez **Sortie par défaut du système**, une sortie audio, un périphérique virtuel ou une application. Une application apparaît dans la liste dès qu'elle a émis du son. Pour Safari, choisissez **com.apple.WebKit.GPU** pendant qu'une page web émet du son. L'envoi du son d'une application, ou d'un périphérique de sortie qui possède aussi un micro (comme un micro-casque USB), n'a pas encore été testé sur un Mac.
- **Micro :** Pour utiliser le micro du casque dans vos applications, il vous faut un périphérique audio virtuel. Voir [Utiliser le micro du casque](setup#macos-microphone).
- **Volume :** **Synchro du volume Windows** s'appelle **Synchro du volume système**.
- **Mises à jour :** BlueCaster vous signale les nouvelles versions, mais ne peut pas les installer. Téléchargez la nouvelle version sur la page des versions ou, s'il n'y en a pas pour macOS, [compilez-la](building#macos). Ensuite, remplacez l'ancienne application.
- **Dossier des paramètres :** BlueCaster conserve ses paramètres dans `~/Library/Application Support/BlueCaster`.
- **Pilotes :** macOS n'a besoin d'aucun pilote. BlueCaster n'affiche donc pas les boutons de pilote et ne peut pas importer les associations de Windows.
- **Boutons du casque :** Pour contrôler la lecture avec les boutons de lecture/pause et de changement de piste du casque, activez **Développeur > Fonctionnalités > Contrôler la lecture avec les boutons de l'appareil audio** en mode développeur. Cette fonctionnalité n'a pas encore été testée sur un Mac.

## Dossier des paramètres {#settings-folder}

BlueCaster enregistre ses paramètres, les appareils enregistrés, les associations et les journaux dans `%AppData%\BlueCaster` (**Paramètres > Avancé > Ouvrir le dossier des paramètres**). Pour utiliser un autre dossier, par exemple un dossier partagé par plusieurs installations de Windows sur le même PC :

1. Quittez BlueCaster (**Paramètres > Quitter BlueCaster**).
2. Pour conserver vos paramètres actuels, copiez tout le contenu de `%AppData%\BlueCaster` dans le nouveau dossier.
3. Ouvrez **Modifier les variables d'environnement pour votre compte** depuis le menu Démarrer. Ajoutez une variable nommée `BLUECASTER_CONFIG_DIR` avec le dossier comme valeur, par exemple `D:\BlueCaster`.
4. Déconnectez-vous, reconnectez-vous, puis lancez BlueCaster.

- Dans chaque installation, saisissez le chemin tel que cette installation le voit : les lettres de lecteur peuvent changer.
- Les installations qui utilisent le même adaptateur Bluetooth partagent aussi les associations.

{: .warning }
N'exécutez pas BlueCaster dans deux installations avec le même dossier en même temps.

## Sauvegarde, restauration et réinitialisation {#backup}

**Paramètres > Avancé > Sauvegarde** enregistre vos paramètres, profils, appareils enregistrés et fichiers de firmware dans un seul fichier .zip.

- **Sauvegarder** : activez **Inclure les associations** pour conserver aussi les associations de votre casque. Les clés d'association restent chiffrées : seul le même compte d'utilisateur peut les restaurer.
- **Restaurer** remplace vos paramètres et appareils enregistrés actuels, ainsi que les associations si la sauvegarde en contient. Les associations absentes de la sauvegarde sont conservées. Une sauvegarde d'une version plus récente de BlueCaster ne peut pas être restaurée.
- **Réinitialiser tous les paramètres** supprime vos paramètres, profils, appareils enregistrés et associations. Vous devrez associer de nouveau votre casque. Les fichiers de firmware, les journaux et le pilote de l'adaptateur sont conservés.

La diffusion s'arrête pendant une restauration ou une réinitialisation, et BlueCaster redémarre automatiquement. Les journaux ne font pas partie d'une sauvegarde.

## Mode CLI {#cli-mode}

`bluecaster-core.exe --cli` diffuse depuis une console, avec le même cœur que la fenêtre.

- Quittez d'abord BlueCaster (zone de notification > **Quitter**), car un seul programme à la fois peut utiliser l'adaptateur.
- La CLI ne lit pas les réglages des appareils enregistrés. Vous passez tout en options.
- Pour toutes les options, y compris celles destinées aux tests, voir [Toutes les options](advanced#all-options).

### Utilisation de base

```bash
# Choisir automatiquement le meilleur codec
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF
```

Ctrl+C arrête la diffusion.

### Choix du codec

```bash
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c ldac      # LDAC
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aptxhd    # aptX HD
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aptxll    # aptX Low Latency
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aptx      # aptX
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aac       # AAC
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c sbc       # SBC
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c lhdcv5    # LHDC V5
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c opus      # Opus (48 kHz, 256 kbps)
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c opus05    # Opus 05 de PipeWire (vers des récepteurs PipeWire)
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c ssc       # SSC, le codec de Samsung pour les Galaxy Buds
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aptxad    # aptX Adaptive (48 kHz ; --rate 96000 pour 96 kHz)
```

`-c auto` (par défaut) suit l'ordre de la sélection automatique. Si le casque ne propose pas le codec demandé, la CLI s'arrête avec une erreur. Ajoutez `--fallback` pour utiliser à la place le meilleur codec qu'il propose, comme le fait l'application.

### Qualité

```bash
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c ldac -q hq   # Haute, 990 kbps (par défaut)
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c ldac -q sq   # Moyenne, 660 kbps
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c ldac -q mq   # Basse, 330 kbps

# LHDC V5 : hq 1000 / mhq 900 / sq 500 / mq 400 kbps
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c lhdcv5 -q sq   # Moyenne, 500 kbps

# aptX Adaptive : hq 427 / ll 265 kbps
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aptxad -q ll   # Faible latence
```

Les autres codecs n'ont pas de réglage de qualité. Un codec qui n'a pas le niveau choisi fonctionne en `hq`.

### ABR (débit adaptatif) {#abr}

L'ABR baisse le débit quand la connexion Bluetooth est instable, et le remonte quand les conditions s'améliorent. Dans la fenêtre, l'ABR se trouve dans les réglages d'un codec. En mode CLI, ajoutez `-a`.

| Codec | Ce que fait l'ABR |
|:------|:------------------|
| LDAC | Passe d'un mode de qualité à l'autre |
| LHDC V5 | Reste entre 160 et 400 kbps. Descend au palier le plus bas dès que la connexion faiblit, puis remonte d'un palier toutes les 5 s |
| aptX Adaptive | Passe d'un niveau à l'autre en Haute (voir [aptX Adaptive](#aptx-adaptive)) |
| SSC | Descend de 192 à 128, puis 88 kbps (à 96 kHz : de 584 à 291, puis 152 kbps) |
| SBC, SBC XQ | Baisse le bitpool de 2, et le remonte de 1 chaque seconde |

Avec SBC, SBC XQ, LHDC V5, aptX Adaptive et SSC, un appareil qui tient un cran plus bas s'y stabilise. L'ABR réessaie un palier dont il a dû redescendre après 10 s, puis après un délai deux fois plus long à chaque fois, jusqu'à 2 minutes.

### Découverte des appareils

Mettez d'abord le casque en mode d'association.

```bash
# Appareils à proximité, trouvés avec l'adaptateur USB (10 secondes ; --scan 20 pour plus longtemps)
bluecaster-core.exe --cli --scan
```

## Modes de capture {#capture-modes}

Le mode de capture détermine quel audio arrive au casque. Choisissez-le comme **Source de sortie** dans **Périphériques audio** :

| Mode | Ce qui est enregistré |
|:-----|:----------------------|
| Sortie par défaut de Windows | Ce que joue le périphérique de sortie par défaut de Windows : toutes les applications mixées |
| Périphérique virtuel | Ce que les applications envoient vers le périphérique choisi (p. ex. VB-CABLE) |
| Un périphérique audio | Ce que joue un périphérique de sortie (haut-parleurs, casque USB, téléviseur, ...) |
| Application | Uniquement ce que joue une application. Nécessite Windows 11 ou Windows 10 version 2004 (build 19041) ou ultérieure |

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    apps["Applications"] --> out["Périphérique de sortie<br>(haut-parleurs, téléviseur HDMI, ...)"]
    apps --> virt["Périphérique virtuel<br>(VB-CABLE, ...)"]
    out --> there["Y joue aussi"]
    out -.->|"Sortie par défaut<br>de Windows /<br>un périphérique audio"| bc["BlueCaster"]
    virt -.->|"Périphérique virtuel"| bc
    apps -.->|"Application :<br>une seule application"| bc
    bc --> hp["Casque Bluetooth"]
```

{: .note }
Capturer la **Sortie par défaut de Windows** copie l'audio : l'audio est donc aussi joué sur le périphérique de sortie par défaut. Pour ne l'entendre que dans le casque Bluetooth, utilisez un périphérique virtuel comme VB-CABLE.

### Sortie par défaut de Windows pendant la connexion {#default-output-while-connected}

Avec un périphérique virtuel ou un périphérique audio, BlueCaster fait du périphérique choisi la sortie par défaut de Windows pendant la diffusion. Les applications jouent alors vers lui sans que vous changiez les paramètres de Windows.

- Quand la diffusion s'arrête, BlueCaster rétablit le périphérique par défaut précédent.
- Pour garder votre propre sortie par défaut (avec Voicemeeter, par exemple), décochez **Par défaut** à côté de la liste **Source de sortie**.
- Le périphérique de communication par défaut (utilisé par les applications d'appel) ne change pas. Pour le changer en même temps que la sortie par défaut, activez **Périphériques audio > Changer le périphérique de communication par défaut en même temps que la sortie par défaut**. BlueCaster le rétablit ensuite de la même façon, et le micro par défaut reste le même.
- Certaines applications continuent de jouer sur le périphérique précédent jusqu'à leur redémarrage.
- Si BlueCaster se ferme de manière inattendue, rétablissez le périphérique par défaut dans les paramètres de son de Windows.

### Câbles virtuels {#virtual-cables}

Nous recommandons le **Hi-Fi Cable** de VB-Audio pour le son, car c'est lui qui ajoute le moins de latence. Il figure sous le nom *HiFi-Cable & ASIO-Bridge* sur [la page de VB-Audio](https://vb-audio.com/Cable/). Pour le micro du casque, nous recommandons **VB-CABLE**.

- Tant que l'un des deux câbles manque, **Périphériques audio** et l'assistant de configuration affichent un avertissement. Le lien **En savoir plus** de l'avertissement présente les deux câbles.
- **Installer**, pour VB-CABLE, télécharge le paquet VB-CABLE de VB-Audio (1,3 Mo) et l'installe tel quel. Si le câble n'apparaît pas, redémarrez Windows.
- Pour le Hi-Fi Cable, **Télécharger** ouvre la page de VB-Audio. Le Hi-Fi Cable est fourni avec ASIO Bridge.
- Si un câble figure encore dans la liste après sa désinstallation, redémarrez Windows.

{: .note }
Les deux câbles sont des donationwares de VB-Audio ([vb-cable.com](https://vb-cable.com/)), et les dons vont à VB-Audio. Dans une entreprise ou une autre organisation, VB-Audio demande une licence par installation ([licences](https://vb-audio.com/Services/licensing.htm)).

### Sorties audio {#sound-devices}

Une sortie inutilisée, comme l'audio HDMI d'un écran, peut remplacer un câble virtuel.

Si le périphérique est absent à la connexion (débranché ou désactivé), BlueCaster envoie la **Sortie par défaut de Windows** à la place, et l'état de la connexion le signale.

{: .note }
Avec la fréquence d'échantillonnage sur Auto, BlueCaster demande 48 kHz à Windows (ou une autre fréquence annoncée par le casque), et Windows rééchantillonne. Inutile de changer le **format par défaut** dans les paramètres de son de Windows. Pour utiliser LDAC à 96 kHz, choisissez 96 kHz dans les réglages du codec.

### Mode exclusif {#exclusive-mode}

Une application qui joue en mode exclusif (« WASAPI Exclusive ») contourne le mélangeur de Windows : BlueCaster ne peut alors pas enregistrer cet audio depuis le périphérique.

- Avec un câble virtuel, BlueCaster enregistre à la place le côté enregistrement du câble (*CABLE Output*), et revient au câble dès que l'application le libère.
- La plupart des périphériques audio n'ont pas de côté enregistrement. Tant que l'application occupe le périphérique, le casque ne reçoit aucun son, et l'Accueil le signale.

Pour éviter cela, passez l'application en mode partagé, ou :

1. Ouvrez **Panneau de configuration > Son**.
2. Dans l'onglet **Lecture**, sélectionnez le périphérique et cliquez sur **Propriétés**.
3. Dans l'onglet **Avancé**, décochez **Autoriser les applications à prendre le contrôle exclusif de ce périphérique**.

### Mode Application {#application-mode}

Le mode Application envoie l'audio d'une seule application, par exemple un lecteur de musique, un navigateur ou une application d'effets.

1. Dans **Périphériques audio**, ouvrez la liste **Source de sortie**. Sous Application, la liste affiche les applications qui lisent de l'audio en ce moment.
2. Si votre application n'y est pas, lancez-y une lecture et cliquez sur **Actualiser**.
3. Choisissez l'application.

- Les processus enfants de l'application sont inclus : les navigateurs fonctionnent donc aussi.
- L'application n'a pas besoin d'être lancée. BlueCaster commence l'envoi dès que l'application démarre, et reprend l'envoi quand l'application redémarre.
- L'application continue aussi de jouer sur son propre périphérique de sortie. Pour ne l'entendre que dans le casque, coupez le son de ce périphérique de sortie. Cela ne change rien à ce que capture BlueCaster.
- Le curseur de l'application dans le mélangeur de volume de Windows règle le niveau envoyé au casque. Le volume principal et les touches de volume ne le modifient pas (avec **Synchro du volume Windows**, ils règlent plutôt le volume du casque).

{: .warning }
Ne coupez pas le son de l'application dans le mélangeur de volume de Windows, sinon le casque ne reçoit que du silence.

### Volume {#volume}

Pendant la diffusion, le curseur **Volume** de l'Accueil et du volet de la zone de notification règle le volume du casque lui-même. L'audio garde donc toute sa résolution.

- Le curseur nécessite que le casque prenne en charge le volume absolu AVRCP. Sinon, il reste désactivé.
- Au volume 0, BlueCaster envoie du silence, car de nombreux casques jouent encore faiblement à leur volume le plus bas.
- Tournez la molette de la souris sur le curseur pour régler le volume par pas de 2 %.
- Le volume de chaque appareil est enregistré et rétabli à la connexion de l'appareil.
- La **Limite de volume** (dans **Périphériques audio**) fixe le volume maximal des casques et des enceintes. À 100 %, la valeur par défaut, il n'y a pas de limite. Si le volume dépasse la limite, BlueCaster le baisse. Augmenter la limite ne change pas le volume.

#### Synchro du volume Windows {#windows-volume-sync}

**Synchro du volume Windows** (dans **Périphériques audio** ; activée par défaut) lie un volume Windows au volume du casque pendant la diffusion :

| Source de sortie | Volume synchronisé |
|:-----------------|:-------------------|
| **Sortie par défaut de Windows**, une application | Le périphérique de sortie par défaut |
| Un périphérique virtuel, un périphérique audio | Le périphérique choisi |

- Les boutons du casque, le curseur **Volume** et le volume Windows synchronisé bougent ensemble.
- L'audio n'est atténué qu'une seule fois, sur le casque.
- Si le volume synchronisé modifie aussi l'audio capturé, le volume s'applique deux fois. Désactivez alors la synchronisation (voir [Applications d'effets à l'échelle du système](#effects-apps)).
- La coupure du son n'est pas synchronisée : couper le son du périphérique de sortie rend le PC silencieux sans couper le son du casque.
- Pour voir le nouveau volume à l'écran quand vous le modifiez sur le casque, activez **Afficher l'indicateur de volume de Windows quand le volume est modifié depuis l'appareil audio**. BlueCaster envoie alors à Windows la touche de volume correspondante (augmenter ou baisser). L'indicateur n'apparaît que si le périphérique synchronisé est le périphérique de sortie par défaut de Windows. Les autres programmes qui réagissent aux touches de volume reçoivent aussi ces touches.

### Boutons du casque {#headphone-buttons}

Les boutons lecture/pause, piste suivante, piste précédente et stop du casque contrôlent la lecture sur le PC pendant la diffusion. BlueCaster les transmet à Windows sous forme de touches multimédias, qui vont à l'application affichée dans les contrôles multimédias de Windows.

- Lecture et pause agissent toutes deux comme la touche Lecture/Pause de Windows.
- L'avance et le retour rapides n'ont pas de touche multimédia Windows. Ils fonctionnent uniquement avec un casque LE Audio, dans les applications qui les prennent en charge.
- Pour désactiver les boutons, par exemple si un autre programme réagit aussi aux touches multimédias, utilisez **Périphériques audio > Contrôler la lecture avec les boutons de l'appareil audio**.
- Les boutons nécessitent AVRCP, que presque tous les casques prennent en charge.

### Applications d'effets à l'échelle du système {#effects-apps}

Une application d'effets à l'échelle du système (égaliseur, amélioration du son, son surround virtuel, ...) installe généralement son propre périphérique de sortie virtuel. La source de sortie détermine si le casque reçoit les effets :

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    apps["Applications"] --> own["Périphérique virtuel propre<br>à l'application d'effets"]
    own --> fx["Application d'effets"]
    fx --> out["Périphérique de sortie<br>de l'application d'effets"]
    own -.->|"Périphérique virtuel :<br>avant les effets"| bc["BlueCaster"]
    fx -.->|"Application :<br>après les effets<br>(recommandé)"| bc
    out -.->|"Périphérique virtuel :<br>après les effets"| bc
    bc --> hp["Casque Bluetooth"]
```

Sur les versions de Windows sans mode Application, choisissez le périphérique de sortie de l'application d'effets, p. ex. VB-CABLE défini comme sa sortie.

- En mode Application, le périphérique de sortie de l'application d'effets ne sert que de destination. Pour que le PC reste silencieux, choisissez une sortie que personne n'écoute (p. ex. l'audio HDMI d'un écran), ou coupez le son de ce périphérique. Le périphérique doit être activé et connecté.
- Si le périphérique virtuel de l'application d'effets est la sortie par défaut de Windows, son volume atténue aussi ce que reçoit l'application d'effets. Désactivez **Synchro du volume Windows**, et utilisez plutôt le volume du casque.

#### Pourquoi BlueCaster n'a pas son propre périphérique de sortie virtuel {#no-virtual-device}

Faire apparaître le casque Bluetooth comme périphérique de sortie de Windows nécessiterait un pilote audio en mode noyau. Un bogue dans un tel pilote peut faire planter Windows. Windows ne charge en outre que des pilotes signés par Microsoft, et cette signature nécessite un compte d'entreprise et un certificat coûteux. Le mode Application, ou un périphérique virtuel gratuit comme VB-CABLE, couvre le même besoin.

## Comparaison des codecs

| Codec | Idéal pour | Contrepartie |
|:------|:-----------|:-------------|
| LHDC V5 | Débit et fréquence d'échantillonnage les plus élevés (jusqu'à 1000 kbps, 192 kHz) | Peu d'appareils ; nécessite une connexion stable |
| LDAC (HQ) | La meilleure qualité audio sur de nombreux appareils Sony et orientés Android | Latence plus élevée, nécessite une connexion stable |
| LDAC (ABR) | Qualité + stabilité | Le débit varie selon la connexion |
| aptX Adaptive | Haute qualité avec un mode faible latence, sur les appareils à base de Qualcomm | Le débit varie selon la liaison |
| Opus | Efficace, bonne qualité à 256 kbps | Peu de récepteurs (Opus A2DP d'Android, PipeWire) |
| aptX HD | Haute qualité, plus large compatibilité | 529/576 kbps fixe |
| aptX | La plus large compatibilité aptX | 16 bits, 352/384 kbps |
| aptX LL | Jeux, vidéo (faible latence) | Qualité audio moindre (16 bits) |
| AAC | Appareils Apple, bonne efficacité | Qualité moyenne |
| SSC | Samsung Galaxy Buds | La sélection automatique ne le choisit jamais |
| LC3 | Casques et écouteurs LE Audio | Nécessite un adaptateur compatible LE Audio |
| LC3 LL | Jeux avec un casque LE Audio (faible latence) | Coupures plus probables si la connexion est faible |
| SBC XQ | Bien meilleur que SBC sur tout appareil dont le SBC le permet | Nécessite le double canal et un bitpool ≥ 29 ; ~385-552 kbps |
| SBC | Compatibilité maximale | Qualité audio la plus faible |

## Famille aptX et aptX Adaptive {#aptx-compatibility}

BlueCaster encode trois codecs aptX avec [libopenaptx](https://github.com/pali/libopenaptx). Pour l'aptX Adaptive, BlueCaster utilise l'encodeur d'[AKS-Logic/aptx-adaptive-linux](https://github.com/AKS-Logic/aptx-adaptive-linux) (voir [Encodeur aptX Adaptive](advanced#aptx-adaptive-encoder)).

{: .note }
**Seul l'aptX classique vous intéresse ?** Windows 10 prend déjà en charge l'aptX classique dans sa pile Bluetooth intégrée : BlueCaster n'est donc pas nécessaire pour cela.

| Codec | Vendor ID / Codec ID | En-tête RTP | État |
|:------|:---------------------|:------------|:-----|
| aptX Adaptive | 0x000000D7 / 0x00AD | Oui | Pris en charge (265-646 kbps, 48 / 96 kHz, 24 bits) |
| aptX HD | 0x000000D7 / 0x0024 | Oui | Pris en charge (529/576 kbps, entrée 24 bits) |
| aptX | 0x0000004F / 0x0001 | Non | Pris en charge (352/384 kbps à 44,1/48 kHz) |
| aptX Low Latency | 0x0000000A ou 0x000000D7 / 0x0002 | Non | Pris en charge (352/384 kbps) |

### aptX Adaptive {#aptx-adaptive}

{: .note }
L'aptX Adaptive est confirmé avec un vrai casque en 48 kHz et en 96 kHz ([#86](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/86)). [Vos retours sont les bienvenus](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/11).

- **Format** : 48 kHz stéréo, 24 bits. Auto diffuse en 48 kHz.
- **96 kHz** : en Haute uniquement, quand vous le choisissez dans les réglages du codec (CLI `--rate 96000`). Les réglages ne proposent 96 kHz qu'aux casques qui l'annoncent (aptX Adaptive R2).
- **Casques** : récepteurs R1 (p. ex. B&W Px7 S2e) et récepteurs R2.
- **Aucun son** : si le casque se connecte mais reste muet, activez **Horodatée par la source** dans les réglages du codec (voir [Horodatée par la source](advanced#aptx-adaptive-source-timed)).

| Qualité (**...** / `-q`) | Récepteurs R1 | Récepteurs R2 | Paquets |
|:-------------------------|:--------------|:--------------|:--------|
| Haute (`hq`) | 427 kbps | 427 kbps (96 kHz : 646 kbps) | 12 ms (96 kHz : 8 ms), 656 octets |
| Faible latence (`ll`) | 265 kbps | 270 kbps | 10 ms, 348 octets |

L'**ABR** descend d'un niveau (Standard, puis Mobile : R1 364 / 318 kbps, R2 270 / 204 kbps) tant que 3 paquets ou plus attendent d'être envoyés, et remonte après ~3 s sans retard d'envoi. Faible latence n'a pas d'ABR.

### Il n'y a pas de « repli » de l'aptX Adaptive vers l'aptX

Le casque annonce chaque codec séparément : l'aptX Adaptive ne peut donc pas se replier sur l'aptX classique à l'intérieur du codec.

- **Le casque propose aussi l'aptX classique** : Auto choisit l'aptX Adaptive, classé plus haut. L'aptX classique est utilisé si vous le choisissez.
- **Le casque ne propose que l'aptX Adaptive** : si vous choisissez l'aptX, BlueCaster se replie sur le meilleur codec proposé, en général l'aptX Adaptive lui-même.

### Codec choisi explicitement mais non proposé {#codec-fallback}

| Où | Comportement |
|:---|:-------------|
| Application (**Codecs**, Auto désactivé) | Se connecte avec le premier codec proposé par le casque dans l'ordre de l'appareil. Le badge du codec indique brièvement quel codec est utilisé à la place, et pourquoi |
| CLI (`-c <codec>`) | S'arrête avec une erreur (« Device does not support ... »). Ajoutez `--fallback` pour vous replier comme l'application, ou utilisez `-c auto` |

Par exemple, avec Opus choisi et un casque qui propose aptX Adaptive, aptX, AAC et SBC, BlueCaster utilise aptX Adaptive, et non aptX.

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    q{"Le casque propose-t-il<br>le codec choisi ?"}
    q -->|"Oui"| use["Se connecte avec"]
    q -->|"Non"| how{"Comment a-t-il été choisi ?"}
    how -->|"Application : carte<br>choisie quand il<br>était proposé"| fb["Premier codec proposé<br>dans l'ordre de l'appareil,<br>comme Auto ; le badge<br>du codec dit pourquoi"]
    how -->|"Application : carte<br>choisie quand il<br>n'était pas proposé"| force["Demandé quand même ;<br>erreur s'il est refusé"]
    how -->|"CLI: -c"| cli["Erreur<br>(--fallback : comme l'application)"]
```

### Codec absent quand le casque est connecté à un autre appareil {#sep-in-use}

Un codec peut manquer parce que le casque est aussi connecté à un téléphone ou à un autre PC. Un codec qui diffuse vers cet appareil reste inutilisable tant que ce flux n'est pas arrêté. Certains casques ne proposent les codecs haute résolution que lorsqu'un seul appareil est connecté. L'erreur indique alors que des endpoints sont utilisés par un autre appareil.

1. Déconnectez le casque du téléphone / PC, ou désactivez la double connexion dans l'application du casque.
2. Reconnectez-vous.

- Un PC dont le Bluetooth intégré est encore associé au casque compte aussi comme un autre appareil.
- Les casques Sony comme le WH-1000XM4 ne proposent pas LDAC lorsque **Connexion simultanée à 2 appareils** est activée. Désactivez-la dans l'application Sony Sound Connect. Certains modèles, comme le WH-1000XM6, prennent en charge LDAC avec le multipoint.
- Les casques de certains fabricants ne proposent un codec qu'une fois celui-ci activé dans l'application du fabricant, ou que lorsqu'ils sont connectés à un seul appareil. Pour les casques Sony, Soundcore, Nothing, EarFun, Xiaomi, Technics, Audio-Technica, Edifier, Cambridge Audio, UGREEN, Baseus, realme et FiiO, **Accueil** indique au-dessus des cartes d'appareil l'application à vérifier.
- L'application du casque a besoin de sa propre liaison, depuis le téléphone ou depuis le Bluetooth intégré de ce PC. Tant que cette liaison est active, les changements de codec peuvent prendre plus de temps ou échouer. [EncoDeck](works-with) utilise à la place la liaison de BlueCaster.

### Fréquence d'échantillonnage

aptX, aptX HD et aptX LL ne prennent en charge que 44,1 kHz et 48 kHz.

### Vérifier ce que propose votre casque

Connectez-vous au casque, ouvrez **Diagnostic** et tapez `remote` dans le filtre du journal :

```
capability discovery complete (LDAC=false aptX HD=false aptX LL=false aptX=true aptX Adaptive=true SBC=true SBC XQ=true AAC=true LHDC V5=false Opus=false Opus 05=false SSC=false FastStream=false)
```

- `aptX=true` : l'aptX classique est disponible, même si `aptX Adaptive=true` aussi.
- `aptX Adaptive=true [not usable]` : le casque propose l'aptX Adaptive sans le 48 kHz stéréo dont BlueCaster a besoin.
- `remote vendor codec ... - unsupported` : un codec propriétaire que BlueCaster n'implémente pas.

{: .note }
Les fichiers journaux du dossier des paramètres ne sont pas masqués. Vérifiez-les avant d'en joindre un à un rapport.

## Qualité de liaison et AFH {#link-quality}

**Diagnostic > Flux** affiche ce que BlueCaster envoie pendant la diffusion. Le signal et l'AFH se trouvent dans l'onglet **Radio**, et l'audio perdu par le PC dans l'onglet **Capture audio**. L'Accueil et le volet de la zone de notification résument tout cela par Bonne, Moyenne ou Faible, ou par PC occupé quand la liaison est bonne mais que le PC a perdu de l'audio.

| Valeur | Signification |
|:-------|:--------------|
| Paquets abandonnés avant envoi | La liaison radio ne suivait pas |
| Audio perdu à la capture | Le PC a pris du retard |
| **Signal par rapport à l'idéal** | Le RSSI rapporté à la plage idéale du contrôleur : 0 = correct, négatif = trop faible |
| AFH | Le nombre de canaux Bluetooth, sur 79, entre lesquels la liaison saute |

**Copier le diagnostic** compte aussi les trous où Windows a perdu de l'audio avant que BlueCaster ne le reçoive. Une coupure comptée là n'est pas due à la liaison.

### Éviter les canaux Wi-Fi {#avoid-wifi}

Le Bluetooth évite automatiquement les canaux encombrés (AFH), mais il ne détecte le Wi-Fi qu'à travers les erreurs. BlueCaster indique donc en plus à l'adaptateur quels canaux éviter. Réglez ce choix dans **Adaptateur > Radio > Éviter les canaux Wi-Fi**, ou avec `--afh` en mode CLI :

| Réglage | Canaux évités |
|:--------|:--------------|
| Auto (par défaut) | Uniquement le canal Wi-Fi 2,4 GHz auquel ce PC est connecté, vérifié de nouveau toutes les 30 secondes. Rien en 5 GHz ou en filaire |
| Désactivé | Rien : l'AFH de l'adaptateur décide seul |
| Manuel, p. ex. `6,11` | Ces canaux Wi-Fi (1 à 14) |

- Pour les réseaux que le PC ne fait que capter, Auto s'en remet à l'AFH de l'adaptateur. Éviter le canal d'un voisin retire 22 MHz aux sauts de fréquence et peut dégrader la liaison. Pour éviter malgré tout un tel canal, utilisez Manuel.
- Sous Linux, Auto nécessite NetworkManager, que la plupart des environnements de bureau utilisent.
- Au moins 20 canaux Bluetooth restent toujours utilisés.
- L'efficacité dépend de votre environnement. Pour la mesurer, utilisez le [test avec récepteur pair](advanced#receiver).

## Latence {#latency}

Ce que vous entendez est en retard sur le PC de la somme de plusieurs délais. La plus grande part se trouve dans l'appareil audio.

| Où | Délai |
|:---|:------|
| PC : moteur audio | Période de 10 ms |
| PC : encodeur | Passes de 10 ms |
| PC : trames du codec | Les trames de l'AAC font 21 ms, les paquets LDAC environ 5 ms |
| PC : file d'envoi | Reste presque vide sur une bonne liaison |
| Appareil audio | Met le flux en mémoire tampon pour absorber les coupures radio, davantage aux débits du LDAC et du LHDC V5. C'est la même chose avec un téléphone |

### Délai signalé et synchronisation labiale {#lip-sync}

- **Diagnostic > Flux** affiche le délai que signale un appareil sous **Délai de l'appareil (signalé)**. Un appareil sans Delay Reporting affiche un tiret.
- Android et le Bluetooth intégré à Windows retardent la vidéo de cette valeur. Avec BlueCaster, les applications jouent dans un câble ou un autre périphérique de sortie qui ne connaît pas le délai du casque. Un lecteur vidéo affiche donc l'image en avance sur le son.
- Dans un lecteur vidéo, réglez le retard ou le décalage audio sur le délai signalé, ou essayez des valeurs jusqu'à ce que la synchronisation labiale soit bonne.
- Pour les jeux, cette solution ne marche pas. Un débit plus bas permet à certains appareils de réduire leur mémoire tampon : LDAC Moyenne ou Basse, aptX Adaptive LL, aptX LL.

### Délai qui augmente {#growing-delay}

Certains casques gardent un délai supplémentaire après une connexion faible, jusqu'à leur reconnexion.

- BlueCaster abandonne l'audio qui n'a pas pu atteindre le casque en 100 ms. Un audio en retard provoque ainsi une courte coupure plutôt qu'un délai durable.
- Si une connexion faible perd une grande partie de l'audio, BlueCaster redémarre automatiquement le flux dès que la connexion se rétablit. Le son s'interrompt un instant, puis le casque reprend avec son délai normal.
- Le délai peut aussi augmenter alors que la connexion au PC est bonne, par exemple quand un écouteur est loin de l'autre. Pour supprimer ce délai, appuyez sur le raccourci choisi dans **Paramètres > Raccourcis > Réinitialiser le retard audio**.

### Limite de la file d'envoi {#send-queue-limit}

Le mode développeur permet de changer la durée pendant laquelle un paquet peut attendre avant d'être abandonné (voir [Limite de la file d'envoi](advanced#send-queue-limit)).

## Importer les associations de Windows {#import-pairings}

**Importer les associations de Windows**, à l'étape des appareils de la configuration, reprend les associations que Windows a gardées pour un adaptateur avant son passage à WinUSB. Les casques associés à Windows via cet adaptateur se connectent alors à BlueCaster sans nouvelle association.

- Le bouton s'affiche quand Windows a associé via l'adaptateur un appareil que BlueCaster n'a pas enregistré.
- Windows demande l'autorisation d'administrateur, car seul le système peut lire ces clés.
- Les casques importés sont enregistrés sous les noms que Windows leur connaît, prêts à se connecter. Leurs clés LE sont importées aussi, pour LE Audio.
- Un appareil pour lequel BlueCaster a déjà une clé garde la sienne.
- Un appareil associé dans Windows n'est généralement pas en mode d'association, et la recherche ne l'affiche donc pas. L'importation fonctionne sans mode d'association.
- Les associations que Windows a faites avec un autre adaptateur, comme le Bluetooth intégré du PC, ne fonctionnent pas, car une association est liée à l'adaptateur.

Les clés d'association et les services d'un appareil se trouvent sous son étiquette **Services** (voir [Services et clés d'association](advanced#shared-pairing)).

## LE Audio {#le-audio}

BlueCaster peut aussi diffuser vers des casques et écouteurs LE Audio (LC3), avec le volume du casque, les boutons multimédias, les deux écouteurs d'une paire et un mode faible latence pour les casques gaming.

{: .warning }
LE Audio fonctionne avec certains adaptateurs, comme ceux à puce Realtek RTL8761C, Realtek RTL8922A ou MediaTek MT7922, mais n'est pas encore fiable avec le MediaTek MT7925 (voir [Matériel vérifié](hardware#bluetooth-adapters)). Pour l'écoute au quotidien, utilisez l'audio Bluetooth classique.

Ce qu'il faut :

- Un adaptateur Bluetooth USB **Bluetooth 5.2 ou plus récent prenant en charge les canaux isochrones (ISO)**, avec WinUSB. Un adaptateur sans ISO affiche « adapter does not support LE Audio (no ISO buffers) ».
- Un casque ou des écouteurs compatibles LE Audio. Certains demandent d'activer d'abord LE Audio dans leur propre application.
- Écouteurs vivo : BlueCaster active une fois le mode jeu pour rechercher LE Audio. Si LE Audio n'apparaît pas, BlueCaster rétablit le réglage précédent du mode jeu.

Utilisation :

1. Lancez la recherche dans **Périphériques audio**. Les appareils LE Audio portent l'étiquette **LE Audio**, et une paire d'écouteurs l'étiquette **Ensemble LE Audio** : choisissez l'un des deux écouteurs. Un casque qui prend aussi en charge l'audio classique n'apparaît qu'une fois.
2. Dans **Codecs**, choisissez **LC3** (par défaut) ou **LC3 LL** : des trames plus courtes, pour les casques gaming. Seuls les périphériques audio et les périphériques virtuels peuvent être capturés.
3. **Source d'entrée** envoie aussi le micro des écouteurs au PC.
4. Dans **Périphériques audio**, **Inverser G/D** échange les deux canaux. Pour une paire d'écouteurs, **Un seul écouteur** définit ce que joue un écouteur pendant que l'autre est dans son boîtier : les deux canaux mélangés (par défaut), le canal gauche ou droit, ou son propre côté.

Pour un casque qui prend aussi en charge l'audio classique, l'en-tête de l'appareil dans **Codecs** définit comment il se connecte :

- **Les deux** (par défaut) : la première carte détermine si l'appareil se connecte d'abord en Bluetooth classique ou en LE Audio. En cas d'échec, BlueCaster essaie l'autre.
- **Classique** ou **LE Audio** : l'appareil se connecte uniquement de cette façon. Codecs n'affiche alors que les cartes de cette connexion.

Avec un adaptateur qui ne prend pas en charge LE Audio, tous les appareils se connectent en Bluetooth classique. Dès que BlueCaster l'a détecté, les appareils se connectent directement en Bluetooth classique, sans essayer d'abord LE Audio.

Pour la ligne de commande, voir [Options LE Audio](advanced#le-audio-cli).

## Mises à jour {#updates}

BlueCaster consulte les GitHub Releases pour trouver les nouvelles versions, au plus une fois par jour (**Paramètres > Mises à jour > Rechercher les mises à jour au démarrage**). **Inclure les préversions dans les mises à jour** propose aussi les versions bêta.

- **Plus tard** laisse la mise à jour dans les Paramètres jusqu'à la sortie de la version suivante.
- **Mettre à jour maintenant** télécharge la mise à jour signée. Si un appareil audio est connecté, BlueCaster attend sa déconnexion. BlueCaster installe ensuite la nouvelle version et redémarre automatiquement.
- Une copie portable propose **Ouvrir la page de téléchargement** à la place.
- Sous Linux et macOS, BlueCaster vous signale les nouvelles versions, mais ne peut pas les installer.

## Dépannage

Pour un son qui se coupe ou saccade, une connexion qui échoue ou un débit plus bas que prévu, voir **[Coupures et problèmes de connexion](wireless)**.

### La fenêtre indique que le cœur ne fonctionne pas

| Message | Solution |
|:--|:--|
| « BlueCaster n'a pas pu démarrer » | Le cœur est absent ou n'a pas pu être démarré. Réinstallez BlueCaster, ou extrayez de nouveau le zip portable |
| « Versions différentes » | La fenêtre et le cœur proviennent de versions différentes. Installez la dernière version |

### L'attribution ou la restauration du pilote échoue

- « L'invite d'administrateur a été refusée » : cliquez de nouveau sur le bouton et acceptez l'invite.
- « La modification du pilote a échoué » : consultez **Diagnostic > Journal** pour plus de détails.
- « Pour rendre cet adaptateur à Windows, supprimez le package de pilotes de l'autre programme » : l'adaptateur a été configuré avec Zadig, et Windows a de nouveau choisi le pilote de Zadig. Dans **Adaptateur**, cliquez sur **Supprimer le package de pilotes** sur la carte de l'adaptateur.
- « Le pilote est restauré, mais Windows n'utilise qu'un adaptateur Bluetooth à la fois » : un autre adaptateur Bluetooth est en service dans Windows. Pour utiliser plutôt celui-ci :
  1. Désactivez l'autre adaptateur dans le Gestionnaire de périphériques.
  2. Débranchez et rebranchez celui-ci.
- Un appareil ne se connecte pas dans Windows une fois l'adaptateur revenu à son pilote : supprimez l'appareil dans les paramètres de Windows et associez-le de nouveau.

### L'adaptateur Bluetooth ne répond pas {#adapter-no-answer}

Si l'adaptateur ne répond toujours pas après un second essai, BlueCaster affiche « L'adaptateur Bluetooth ne répond pas ».

1. Débranchez l'adaptateur, puis rebranchez-le.
2. Réessayez, ou cliquez sur **Redémarrer le Bluetooth**. Il n'est pas nécessaire de redémarrer BlueCaster.

### Windows ne peut pas lire l'adaptateur Bluetooth {#adapter-hung}

Si BlueCaster s'arrête de façon inattendue pendant que l'adaptateur travaille, la puce de l'adaptateur peut rester bloquée. Le Gestionnaire de périphériques affiche alors « Périphérique USB inconnu (échec de la demande de descripteur de périphérique) », et BlueCaster affiche « Windows ne peut pas lire l'adaptateur Bluetooth ». La puce ne se rétablit qu'après une coupure d'alimentation :

- Un adaptateur USB : débranchez-le et rebranchez-le.
- Un adaptateur intégré : maintenez **Maj** en choisissant **Arrêter**, puis rallumez le PC. Un redémarrage laisse la puce alimentée.

### Problèmes d'association après une mise à jour

Si vous avez associé le casque avec une ancienne version de BlueCaster et qu'il ne se connecte plus :

1. Supprimez l'association BlueCaster sur le casque (voir le manuel du casque).
2. Associez-le de nouveau.

### Délais de connexion dépassés {#connection-timeouts}

- Si une tentative de connexion dépasse le délai, vous pouvez réessayer, sans redémarrer BlueCaster.
- Vérifiez que le casque est allumé, à portée et non connecté à un autre appareil.

#### Nouvelles tentatives automatiques {#connection-retries}

BlueCaster retente une connexion échouée jusqu'à 3 fois. Si le casque ne reconnaît plus l'association, BlueCaster refait l'association. L'erreur indique alors ce qui s'est passé :

| Message | Signification |
|:--|:--|
| L'appareil n'a pas répondu | Éteint, hors de portée ou non connectable (un nouvel appareil : mode d'association) |
| La connexion s'est coupée aussitôt | Conditions radio : réessayez, ou déplacez l'adaptateur / l'appareil |
| L'appareil a mis fin à la connexion | L'appareil n'accepte pas de connexion pour le moment : en cours d'extinction, en charge, ou connecté à un autre appareil |
| Échec de l'authentification, même après une nouvelle association | Mettez l'appareil en mode d'association, ou supprimez son entrée dans la liste d'association, et réessayez |

#### La première connexion {#first-connection}

La première connexion nécessite le mode d'association. Si elle échoue quand même, le casque est peut-être encore connecté à un téléphone ou à un autre PC, éventuellement via LE Audio :

1. Déconnectez le casque de cet appareil.
2. Désactivez LE Audio dans l'application du casque, si elle le propose.
3. Mettez le casque en mode d'association et reconnectez-vous.

Dans le journal, `signaling connection failed (0x66)` signifie que le casque a gardé la clé d'une association précédente, par exemple avec le Bluetooth de Windows. `(0x67)` signifie qu'il est occupé avec un autre appareil.

#### Reconnexion {#reconnecting}

- BlueCaster rétablit automatiquement une connexion perdue, ainsi qu'à la sortie de veille du PC.
- Si le casque est hors de portée, BlueCaster continue d'essayer pendant environ 9 minutes. Ensuite, le casque se reconnecte quand il se connecte lui-même au PC.
- BlueCaster reconnecte le casque à l'ouverture de session Windows s'il était encore connecté lors de l'arrêt ou du redémarrage du PC. Ce n'est pas le cas après **Déconnecter** ou **Quitter**.
- Pour que BlueCaster connecte le dernier casque utilisé à chaque démarrage, y compris après **Déconnecter** ou **Quitter**, activez **Périphériques audio > Se connecter au dernier appareil utilisé au démarrage**.
- Un casque enregistré que vous allumez pendant que rien n'est en lecture se connecte automatiquement. Un casque LE Audio se connecte aussi dès qu'il demande à se connecter au PC. Un casque en cours d'utilisation avec un téléphone reste sur le téléphone.
- Désactivez **Périphériques audio > Reconnecter automatiquement** si vous faites passer le casque du PC à un téléphone en l'éteignant puis en le rallumant. BlueCaster libère alors l'adaptateur après une connexion perdue. Reconnectez le casque avec **Connecter** dans l'Accueil.
- Pour que BlueCaster ne connecte pas automatiquement un appareil donné, désactivez **Connecter automatiquement** pour cet appareil dans **Périphériques audio**. BlueCaster ne le connecte alors que lorsque vous cliquez sur **Connecter**, et non au démarrage, à la sortie de veille, après une connexion perdue ou quand vous allumez l'appareil. Vos autres appareils se connectent toujours automatiquement.
