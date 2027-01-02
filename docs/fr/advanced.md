---
title: Options avancées et mode développeur
layout: default
parent: Accueil
nav_order: 2.3
---

# Options avancées et mode développeur
{: .no_toc }

Des outils pour tester des appareils, régler la liaison et vérifier ce que KikuLink envoie. La plupart des utilisateurs n'en ont jamais besoin.

- La plupart de ces outils nécessitent **Paramètres > Avancé > Mode développeur**.
- Les autres sont des outils pour experts : la ligne de commande, les captures HCI et le test avec récepteur pair.

## Table des matières
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Mode développeur {#developer-mode}

**Paramètres > Avancé > Mode développeur** s'applique sans redémarrage. Le mode développeur ajoute :

- les écrans [Développeur](#developer) et **Outils**
- la **Structure des trames** SBC dans les réglages du codec (voir [Options des codecs](#developer-codec-options))
- plus de détails dans le journal
- le réglage **Micro** pour les écouteurs LE Audio (voir [Micro des écouteurs](#mic-earbud))

Les éléments suivants ont aussi chacun leur propre interrupteur :

- le codec **Opus (PipeWire)** : **Codec Opus (PipeWire)** dans **Développeur > Flux > Réglages des codecs**
- l'étiquette **Services** dans **Périphériques audio** et ses clés d'association : **Afficher les services** et **Afficher les clés d'association** dans **Développeur > Débogage** (voir [Services et clés d'association](#shared-pairing))
- **Lire les infos de la puce** dans **Adaptateur** : **Outils de la puce et adaptateurs non pris en charge** dans **Outils > Choisir les outils** (voir [Puce](#developer-chip))

## Développeur {#developer}

L'écran **Développeur** sert à tester des appareils et à résoudre des problèmes. Certains de ses réglages ne fonctionnent qu'avec certains appareils.

L'écran **Outils** affiche les outils que vous activez dans **Outils > Choisir les outils**.

### Fonctionnalités {#developer-app-settings}

Une fonctionnalité désactivée est masquée et n'est pas utilisée.

| Réglage | Rôle | Par défaut |
|:--------|:-----|:-----------|
| **Utiliser le mélangeur de volume** | Active l'écran **Mélangeur de volume**, la liste des applications du volet et la coupure de la sortie (voir [Mélangeur de volume et coupure de la sortie](#volume-mixer)). Déconseillé : VB-CABLE est un meilleur moyen de garder le PC silencieux | Désactivé |
| **Afficher tous les appareils audio dans les listes de sources** | **Source de sortie** et **Source d'entrée** dans **Périphériques audio** proposent tous les périphériques, y compris ceux qui ne conviennent pas (voir [Tous les appareils audio dans les listes de sources](#every-audio-device)) | Désactivé |
| **Masquer l'avertissement sur les périphériques audio virtuels** | Retire l'avertissement signalant qu'un câble de VB-Audio manque (voir [Câbles virtuels](usage#virtual-cables)) | Désactivé |
| **Inclure les versions alpha dans les mises à jour** | Propose aussi les versions alpha : des builds publiées entre deux bêtas, par exemple avec la prise en charge d'une nouvelle puce, plus fréquentes et moins testées | Activé dans les versions alpha |

L'onglet propose aussi **Crossfeed** (voir [Crossfeed](#crossfeed)) et **Afficher le niveau de batterie sur l'icône de la zone de notification** (voir [Zone de notification et volet](usage#tray)).

Sur un Mac, l'onglet propose aussi **Contrôler la lecture avec les boutons de l'appareil audio**. Lorsque vous activez cette option, macOS demande l'autorisation Accessibilité. Vous pouvez modifier votre choix dans **Réglages Système > Confidentialité et sécurité > Accessibilité**. Les boutons fonctionnent alors comme les touches multimédias d'un clavier : macOS peut donc ouvrir Musique si aucune application n'est en cours de lecture. Un bouton d'arrêt n'a aucun effet. Cette fonctionnalité n'a pas encore été testée sur un Mac.

### Réglages des codecs {#developer-codec-settings}

Dans l'onglet **Flux**, sous **Réglages des codecs** :

- **Codec Opus (PipeWire)** : ajoute la carte **Opus (PipeWire)** dans **Codecs** (voir [Opus (PipeWire)](#opus-pipewire)).
- Des interrupteurs pour comprendre pourquoi un appareil reste muet : bit marqueur RTP, configuration AAC et options de l'encodeur.
- La **Taille max. des paquets média** de chaque appareil enregistré (voir [Taille max. des paquets média](#max-packet)).
- **Utiliser les réglages de chaque codec quand il est choisi automatiquement** : avec la sélection automatique activée, le **…** d'une carte de codec s'ouvre sans désactiver la sélection automatique. Le codec choisi automatiquement se connecte alors avec ces réglages au lieu de ceux d'Auto.
- **Adapter la fréquence et la profondeur de bits à la sortie du PC** : une fréquence d'échantillonnage ou une profondeur de bits réglée sur Auto suit le format du périphérique de sortie dans les paramètres de son de Windows, au lieu de 48 kHz.
  - Parmi les fréquences que l'appareil annonce pour le codec, KikuLink prend celle du PC, sinon la plus proche de la même famille (multiples de 44,1 ou de 48 kHz), sinon la plus proche au-dessus.
  - Une sortie 16 bits diffuse en 16 bits.
- **Ignorer le débit maximal de l'appareil** : chaque codec fonctionne au débit de la qualité choisie, même si l'appareil annonce un maximum plus bas (le débit de LHDC V5, d'AAC ou d'Opus 05, ou le bitpool SBC).
  - L'écran **Codecs** propose alors toutes les qualités et tous les bitpools.
  - Au-delà de son maximum, un appareil peut décrocher ou devenir muet.
- **ABR plus rapide, avec des débits plus élevés** : avec l'ABR activé, LHDC V5 monte au-delà de 400 kbps, jusqu'à 1000 kbps ou jusqu'au maximum de l'appareil.
  - Au-delà de 400 kbps, LHDC V5 redescend d'un niveau à la fois quand la connexion faiblit.
  - LDAC augmente la qualité d'un niveau par seconde, au lieu de toutes les 2 à 6 secondes.
  - Sur une connexion faible, attendez-vous à plus de coupures.
- **Suspendre A2DP après un silence** (secondes ; vide ou 0 = désactivé) : lorsque Windows signale un silence de cette durée, KikuLink cesse d'envoyer l'audio au casque, mais continue la capture. L'envoi reprend dès que du son est lu.
  - Fonctionne uniquement avec une source de bouclage Windows, et pas tant que des casques sont ajoutés dans **Casques supplémentaires**.
  - Un appel remet le compteur à zéro.
  - Si le casque refuse de reprendre, par exemple parce qu'un téléphone y joue du son, KikuLink réessaie deux fois. Ensuite, le flux reste suspendu et, si du son est lu, KikuLink fait une nouvelle tentative 5 secondes plus tard.
  - Une reprise lente peut faire perdre de l'audio, car le tampon de capture est limité.
- **Limite de la file d'envoi** (voir [Limite de la file d'envoi](#send-queue-limit)).
- **Encoder à l'envoi** : quand la liaison est bloquée, l'audio attend non encodé, et non sous forme de paquets déjà encodés.
  - Avec l'ABR activé (SBC, SBC XQ, LDAC, LHDC V5 et aptX Adaptive), l'audio part alors au débit auquel l'ABR est descendu entre-temps, et non à celui du début du blocage.
  - Le blocage lui-même n'est pas raccourci : rien ne part avant que la radio reprenne. Seul le rattrapage qui suit demande moins de données.
  - L'audio qui attend plus longtemps que la limite de la file d'envoi est abandonné dans les deux cas. Diagnostic compte l'audio en attente dans l'attente de la file d'envoi.

Dans **Codecs**, les réglages d'AAC, LHDC V5, Opus et Opus (PipeWire) comportent **Débit de l'encodeur (kbit/s)** dans l'onglet **Développeur** :

- L'encodeur utilise ce débit au lieu de celui de la qualité choisie. Laissez le champ vide pour revenir au débit de la qualité.
- LHDC V5 accepte n'importe quel débit de 64 à 1000 kbit/s, pas seulement les paliers qu'utilise Android. Un débit entre deux paliers peut faire tenir deux trames par paquet au lieu d'une : le casque reçoit alors deux fois moins de paquets.
- Les limites de l'appareil et la taille des paquets média s'appliquent toujours. Le journal indique le débit utilisé. Pour LHDC V5, il indique aussi le nombre de trames par paquet.
- Définir un débit désactive l'ABR de LHDC V5.
- Certains casques deviennent muets à des débits qu'Android n'utilise jamais.

Tous ces réglages sont désactivés par défaut et s'appliquent au démarrage du flux suivant.

### Fabricants {#developer-vendors}

Dans l'onglet **Flux**, **Fabricants** définit si KikuLink utilise les protocoles propres aux écouteurs : Huawei pour LDAC et la faible latence, OPPO pour le Hi-Res, vivo pour LE Audio, AirPods et de nombreux autres écouteurs pour la batterie, le contrôle du bruit, l'égaliseur et le multipoint (voir [Codecs](usage#codecs)).

- Chaque fabricant a un **Protocole du fabricant** :
  - **Automatique** (par défaut) : les écouteurs que KikuLink reconnaît comme ceux de ce fabricant, d'après le fabricant qu'ils indiquent ou le service Bluetooth propre à la marque. Leur nom n'a pas d'importance
  - **Toujours** : n'importe quel appareil
  - **Jamais**
- OPPO propose aussi **Demander Hi-Res à chaque connexion (reconnexion à chaque fois)**.
- vivo propose aussi **Vérifier LE Audio à chaque connexion**.

Quand vous choisissez l'un de ces codecs, KikuLink modifie aussi le réglage de l'appareil lui-même. Cette fonction n'a pas encore été essayée avec de vrais appareils, elle ne fonctionne donc qu'en mode développeur :

| Fabricant | Codec choisi | Ce que KikuLink modifie dans l'appareil |
|:--|:--|:--|
| Sony | LDAC | Active le mode qualité sonore |
| Nothing, CMF | LDAC ou LHDC V5 | Règle l'option codec haute résolution sur ce codec |
| Soundcore, Technics, Edifier, UGREEN, Cambridge Audio, Audio-Technica (certains modèles seulement) | LDAC | Active le réglage LDAC |
| EarFun | LDAC ou un codec aptX | Règle le codec en conséquence |
| Récepteurs FiiO (série BTR) | LDAC, aptX, aptX HD ou AAC | Ajoute le codec à la liste des codecs du récepteur si celui-ci ne le propose pas |
| SoundPEATS, QCY, Moondrop | LDAC | Active le réglage LDAC, uniquement avec **Toujours** |

- EarFun : pour les écouteurs qui ne s'identifient pas comme des appareils EarFun, choisissez **Toujours**.
- FiiO : FiiO Control désactive tous les codecs qui ne sont pas cochés dans l'application. KikuLink ne désactive jamais de codec. Si le codec n'apparaît toujours pas, KikuLink rétablit la liste de codecs précédente. Seuls les modèles connus de KikuLink sont modifiés.
- SoundPEATS, QCY et Moondrop : KikuLink ne peut pas reconnaître ces écouteurs par leur fabricant, donc **Automatique** ne s'applique jamais. Choisissez plutôt **Toujours** pour ce fabricant. KikuLink ne modifie alors que les écouteurs qui répondent comme ceux de ce fabricant, et ne touche pas aux autres appareils. Les écouteurs SoundPEATS ne sont pas modifiés tant que le multipoint est activé. Pour QCY, LE Audio ou les appareils auditifs doivent être activés, car KikuLink trouve les écouteurs QCY en Bluetooth LE.
- SoundPEATS, EarFun, UGREEN, 1MORE, Moondrop, Technics, Shokz, Baseus et Haylou : avec **Automatique**, KikuLink peut reconnaître ces écouteurs à leur façon de répondre pour le contrôle du bruit. Si le contrôle du bruit n'apparaît pas, choisissez **Toujours** pour le fabricant, puis reconnectez les écouteurs.
- Écouteurs Sony en LE Audio : pendant la lecture, **Autres paramètres**, sur l'écran **Périphériques audio**, contient **Qualité de connexion LE Audio**, le même réglage que dans l'application de Sony. Si le son est haché ou étouffé lorsque le micro est activé, choisissez **Faible latence**. Les écouteurs enregistrent le réglage et se reconnectent après un changement. Le réglage n'apparaît que si les écouteurs le proposent.
- Si vous choisissez **Toujours** pour plusieurs fabricants, KikuLink les essaie l'un après l'autre pour le contrôle du bruit, en commençant par le fabricant indiqué par les écouteurs.
- Les modifications s'appliquent au démarrage du flux suivant.
- Ces réglages ne sont pas utilisés tant que le mode développeur est désactivé.

### Adaptateur {#developer-adapters}

Ces réglages se trouvent dans l’onglet **Développeur** de la page **Adaptateur**.

- **Mode combiné pour éviter les canaux Wi-Fi** (voir [Combiné](#afh-blend)).
- **Utiliser le firmware du pilote de l'adaptateur pour les puces Realtek autres que RTL8761B**.
- **Afficher les appareils qui ne sont pas des adaptateurs Bluetooth** : pour un adaptateur absent de la liste **Adaptateur**.
- **Recevoir les fins de transfert USB sur des threads à priorité audio** : activé par défaut. Pour les adaptateurs sous WinUSB, la latence reste faible quand le PC est très sollicité. Désactivez-le pour utiliser le pool de threads par défaut de Windows. Le changement s'applique au prochain démarrage de l'adaptateur. Sans le mode développeur, ce réglage est toujours activé.
- **MediaTek LE Audio** : des expériences pour les adaptateurs MediaTek.

### Journalisation {#developer-logging}

- La durée de conservation des fichiers journaux (7 jours par défaut).
- La limite de taille quotidienne (100 Mo par défaut).
- Une journalisation détaillée permanente : sans limite de 24 heures ou d'1 heure, et active dès le démarrage du cœur.
- La ligne d'état du flux, toutes les 10 secondes.
- **Journaliser les premiers paquets** : écrit dans le journal la taille, l'horodatage et les premiers octets de chaque paquet.
- **Ajouter un marqueur** : écrit une ligne numérotée dans le journal, pour retrouver ce moment plus tard.

Désactiver le mode développeur rétablit les valeurs par défaut.

### Test avec récepteur pair {#developer-receiver}

L'outil diffuse vers le récepteur de mesure sur un autre PC et compare ce qui a été envoyé avec ce qui est arrivé (voir [Test avec récepteur pair](#receiver)).

### Récepteur A2DP {#developer-sink}

Lit sur ce PC le son d'un téléphone ou d'un autre PC, comme une enceinte Bluetooth (voir [Récepteur A2DP](#a2dp-sink)).

### Récepteur LE Audio {#developer-le-sink}

Lit sur ce PC le son d'un téléphone ou d'un PC compatible LE Audio (voir [Récepteur LE Audio](#le-audio-sink)).

### Casques supplémentaires {#developer-more-headphones}

Diffuse le flux sur plusieurs casques à la fois (voir [Casques supplémentaires](#more-headphones)).

### Liaison audio entre PC {#developer-pc-link}

Lit le son d'autres PC dans le casque de ce PC, par le réseau domestique. Les PC s'associent une seule fois avec un code (voir [Liaison audio entre PC](#pc-audio-link)).

### Test de débit {#developer-rate-test}

Essaie le flux à plusieurs débits et compte les paquets perdus à chacun (voir [Test de débit](#rate-test)).

### TWS {#developer-tws}

L'outil contient le **Mixeur matriciel TWS**, **Décalage entre écouteurs** et **Balance entre écouteurs**.

**Décalage entre écouteurs** recentre le son des écouteurs true wireless dont les côtés gauche et droit sont décalés en LE Audio.

- Fonctionne pendant la lecture LE Audio (pas avec Auracast).
- En Bluetooth classique, activez d'abord **Utiliser la matrice**, puis reconnectez l'appareil.
- Faites glisser le curseur vers le côté où le son doit se déplacer. Les boutons modifient le décalage de 0,1 ms ou d'une trame du codec (1 ms en Bluetooth classique). Le décalage des écouteurs correspond souvent à un nombre entier de trames.
- Activez **Mono** pour entendre le même son des deux côtés. Le centre est alors plus facile à trouver.
- La correction, la balance et **Mono** ne sont pas enregistrés. Ils sont conservés quand vous changez de codec et réinitialisés quand vous connectez d'autres écouteurs ou passez du LE Audio au Bluetooth classique, ou inversement. La correction revient aussi à 0 si la connexion LE Audio est perdue, car le décalage change généralement.
- Un clic peut se faire entendre quand la correction change.
- Désactiver **TWS** ou le mode développeur remet la correction et la balance à 0 et désactive **Mono**.

**Balance entre écouteurs** rend un côté jusqu'à 12 dB plus fort que l'autre. Vous pouvez ainsi vérifier si un écouteur joue moins fort. Le volume de l'autre côté est réduit, ce qui évite toute distorsion.

Si une correction recentre le son, signalez-le sur GitHub en indiquant les écouteurs, l'adaptateur, le codec et le nombre de trames. Ces retours nous aident à mettre au point une correction automatique.

### Puce {#developer-chip}

- Pour utiliser cet outil, activez **Outils de la puce et adaptateurs non pris en charge** dans **Outils > Choisir les outils**.
- Exécute un script de puce sur un adaptateur sous WinUSB : des requêtes à la puce, saisies ou chargées depuis un fichier.
- L'outil s'adresse à ceux qui ajoutent la prise en charge d'une puce (voir [Ajouter la prise en charge d'une puce](chip-support#chip-scripts)).
- Les lignes susceptibles de modifier la puce ne s'exécutent qu'après un clic sur **Les exécuter**.
- Le Bluetooth s'arrête pour cela et redémarre à la prochaine utilisation.
- Les outils de la puce fonctionnent aussi sous Linux et macOS, sans WinUSB. Voir [Linux et macOS](chip-support#linux-macos).

Avec le même interrupteur activé, **Adaptateur** propose aussi :

- **Lire les infos de la puce**, sur un adaptateur sous WinUSB : enregistre dans `logs\probe\` les réponses de la puce à quelques commandes de lecture, pour ceux qui voudraient en ajouter la prise en charge. Le Bluetooth s'arrête pour cela et redémarre à la prochaine utilisation. **Signaler sur GitHub** ouvre ensuite une issue préremplie avec ces informations.
- WinUSB pour un adaptateur que KikuLink ne peut pas utiliser (voir [Adaptateurs que KikuLink ne peut pas utiliser](usage#unsupported-adapters)).

### Débogage {#developer-debug}

Des expériences, toutes désactivées par défaut.

- **Afficher les services** (voir [Services et clés d'association](#shared-pairing)).

Sous **Clés d'association et Windows** :

- **Afficher les clés d'association** (voir [Clés d'association](#pairing-keys)).
- **Copier aussi les clés LE dans Windows lors de la restauration du pilote d'origine** : lors de **Restaurer le pilote d'origine**, écrit les clés LE de KikuLink (Long Term Key, EDIV, Rand, taille de clé, Identity Resolving Key) dans Windows.
  - Cela ne concerne que les appareils dont Windows garde déjà des clés LE pour cet adaptateur.
  - Les anciennes clés de Windows sont sauvegardées dans `pairing\replaced_windows_keys.json`, lisible uniquement par votre utilisateur Windows.
- **Comparer avec Windows** (autorisation de l'administrateur) : compte, pour un adaptateur, les appareils dont les clés de liaison et les clés LE sont identiques dans KikuLink et dans Windows, différentes, ou présentes d'un seul côté.
  - Le résultat n'affiche et ne journalise que des nombres, jamais une adresse ni une clé : il peut donc être partagé sans risque.
  - Le résultat liste aussi les noms, types et tailles des valeurs que Windows garde pour l'adaptateur et ses appareils LE, jamais leur contenu.

## Options des codecs {#developer-codec-options}

### Structure des trames SBC {#sbc-frame-setup}

**Structure des trames**, dans les réglages de SBC et de SBC XQ, nécessite le mode développeur.

- Règle les blocs, les sous-bandes, l'allocation des bits et, pour SBC, le mode de canal.
- Auto garde 16 blocs, 8 sous-bandes, Loudness et Joint stereo.
- Si l'appareil n'accepte pas une valeur, KikuLink utilise Auto pour celle-ci à la connexion.
- Sur un appareil Sony testé par un utilisateur, 12 blocs déforment le son et peuvent provoquer une déconnexion. La sortie de l'encodeur se décode pourtant correctement, et les autres nombres de blocs fonctionnent bien.
- Vos choix restent enregistrés, mais ne sont pas utilisés tant que le mode développeur est désactivé.

### aptX Adaptive: Horodatée par la source {#aptx-adaptive-source-timed}

L’option **Horodatée par la source** se trouve dans les réglages d’aptX Adaptive et d’aptX Adaptive LL. Elle ne nécessite pas le mode développeur.

- Elle sert aux casques qui restent muets en aptX Adaptive, comme le Bose QC Ultra Headphones.
- KikuLink indique dans chaque paquet le moment où le jouer, d’après l’horloge de l’adaptateur Bluetooth.
- L’adaptateur doit pouvoir communiquer cette horloge. Sinon, la diffusion ne démarre pas et le journal en indique la raison.

### Opus (PipeWire) {#opus-pipewire}

- La carte **Opus (PipeWire)** correspond au codec Opus 05 de PipeWire, destiné aux récepteurs PipeWire. La carte ne s'affiche que si **Développeur > Flux > Réglages des codecs > Codec Opus (PipeWire)** est activé.
- KikuLink n'utilise Opus 05 que si vous le choisissez, quelle que soit la place de sa carte. Si cet interrupteur est désactivé, Opus 05 n'est pas utilisé, même s'il est choisi.

#### Détails sur Opus 05 {#opus-05}

Opus 05 est le codec propriétaire Opus A2DP propre à PipeWire (identifiant fabricant 0x000005F1, codec 0x1005 ; `opus_05` de PipeWire). Seul PipeWire l'implémente : le récepteur doit donc être un PC qui exécute PipeWire en tant que récepteur A2DP.

- KikuLink n'envoie que de la musique en stéréo (pas de 5.1 / 7.1, pas de voie de retour).
- 48 kHz, trames de 10 ms (20 ms si le récepteur ne prend en charge que celles-ci).
- Même encodeur libopus et mêmes débits qu'Opus, plafonnés à la limite du récepteur.
- Opus 05 réussit le test de bout en bout avec un récepteur virtuel qui présente les capacités de PipeWire, mais n'a pas été essayé avec un vrai récepteur PipeWire.

| Ubuntu | PipeWire | Décode |
|:--|:--|:--|
| 24.04 LTS | 1.0.5 | Opus 05 seulement |
| 25.10 | 1.4.7 | Opus 05 et l'Opus d'Android |
| 26.04 LTS | 1.6.2 | Opus 05 et l'Opus d'Android |

En tant que récepteur A2DP, PipeWire décode Opus 05 depuis la 0.3.57 et l'Opus d'Android (`opus_g`) depuis la 1.2.0. Aucun des deux codecs n'a encore été testé avec KikuLink.

### SSC {#ssc}

- La carte **SSC** correspond au codec de Samsung pour les Galaxy Buds. SSC signifie Samsung Scalable Codec ; Samsung appelle les modes 24 bits Samsung Seamless Codec.
- KikuLink n'utilise SSC que si vous le choisissez, quelle que soit la place de sa carte.
- SSC fonctionne avec les Galaxy Buds 2 (voir [Matériel vérifié](hardware#headphones)). Les autres modèles de Galaxy Buds n'ont pas encore été testés.

| Fréquence d'échantillonnage | Profondeur de bits | Débit | Avec ABR |
|:--|:--|:--|:--|
| 44,1 kHz | 16 bits | 192 kbps | descend à 128, puis à 88 kbps |
| 48 kHz | 16 ou 24 bits | 192 kbps | descend à 128, puis à 88 kbps |
| 96 kHz | 24 bits | 584 kbps | descend à 291, puis à 152 kbps |

- Sur **Auto**, SSC fonctionne en 48 kHz, et en 24 bits si les écouteurs annoncent ce mode.
- En 44,1 et 48 kHz, SSC fonctionne à 128 kbps si les écouteurs n'annoncent pas 192 kbps.
- L'**ABR** baisse le débit quand la liaison est encombrée et le remonte dès que la liaison se rétablit. Les téléphones Galaxy font de même.
- En ligne de commande, utilisez `-c ssc`. Ajoutez `--rate 96000` pour le 96 kHz.
- Le mode 96 kHz n'est disponible qu'avec des écouteurs qui l'annoncent.
- Les Galaxy Buds 2 annoncent le 44,1 et le 48 kHz en 16 bits et le 48 kHz en 24 bits, mais pas de mode 96 kHz. Avec ces écouteurs, SSC fonctionne donc en 48 kHz, 24 bits et à 192 kbps.
- KikuLink n'est pas affilié à Samsung, et Samsung n'a pas certifié la prise en charge de SSC par KikuLink.

### Mode jeu (LE Audio) {#game-mode}

- Le **Mode jeu** est un codec de jeu à faible latence que certains casques et écouteurs LE Audio prennent en charge en plus de LC3.
- Pour afficher la carte **Mode jeu**, activez le mode développeur, puis ouvrez **Réglages de LC3** (l'engrenage de la carte **LC3**) dans **Codecs**. Activez ensuite l'interrupteur du Mode jeu dans l'onglet **Développeur**.
- KikuLink n'utilise le Mode jeu que si vous le choisissez. Si le casque ne prend pas en charge ce codec, KikuLink utilise LC3 à la place.
- Le Mode jeu fonctionne en 48 kHz. Le débit est de 328 kbps pour un casque stéréo, ou de 138 kbps pour chaque écouteur d'une paire.
- Le son peut avoir des artefacts. Le Mode jeu fonctionne avec les Creative Aurvana Ace 2 (voir [Matériel vérifié](hardware#headphones)).

### OPPO Hi-Res {#oppo-hi-res-again}

**Redemander le Hi-Res**, dans les réglages de LHDC V5, oublie ce que l'appareil a annoncé et le fait que KikuLink a déjà fait la demande. La connexion suivante refait la demande (voir [OPPO Hi-Res](usage#oppo-hi-res)).

## Options des appareils audio {#developer-audio-options}

### Crossfeed {#crossfeed}

Avec **Développeur > Fonctionnalités > Crossfeed** activé, chaque appareil de **Périphériques audio** a un réglage **Crossfeed** sous **Égaliseur**. Le casque se rapproche du son d'enceintes : sous la fréquence du préréglage, chaque oreille entend aussi un peu de l'autre canal.

- Les préréglages sont ceux de bs2b : **Par défaut** (700 Hz, 4,5 dB), **Chu Moy** (700 Hz, 6 dB) et **Jan Meier** (650 Hz, 9,5 dB).
- **Très fort** (1000 Hz, 2 dB) et **Fort** (700 Hz, 3 dB) ajoutent davantage de l'autre canal que tous les préréglages de bs2b.
- Le volet propose un interrupteur **Crossfeed** pour l'appareil utilisé. Si vous le désactivez, le préréglage est conservé.
- Le crossfeed ne s'applique qu'aux flux stéréo. Un changement s'applique immédiatement, même pendant la lecture.

### Micro des écouteurs {#mic-earbud}

En mode développeur, les écouteurs LE Audio ont un réglage **Micro** dans **Périphériques audio**, sous **Réglages du micro** : **Auto**, **Gauche** ou **Droit**.

- **Gauche** ou **Droit** utilise le micro de cet écouteur. S'il n'a pas de micro ou n'est pas connecté, KikuLink utilise l'autre.
- Le flux est reconfiguré quand ce réglage change.
- Ce réglage n'a pas encore été testé avec de vrais écouteurs. Hors du mode développeur, KikuLink utilise toujours **Auto**.

### Périphériques par défaut de Windows {#developer-default-devices}

En mode développeur, **Périphériques audio** affiche **Définir comme entrée par défaut de Windows pendant la connexion** sous **Source d'entrée**. Cet interrupteur fait du côté enregistrement du câble (*CABLE Output*) le micro par défaut de Windows tant que l'appareil est connecté. Hors du mode développeur, l'interrupteur est toujours activé.

- **Définir comme sortie par défaut de Windows pendant la connexion**, avec un périphérique virtuel ou un périphérique audio (voir [Sortie par défaut de Windows pendant la connexion](usage#default-output-while-connected)). Windows n'a pas d'API publique pour changer le périphérique par défaut. KikuLink utilise l'interface non documentée IPolicyConfig, comme d'autres outils de changement de périphérique audio (Windows 10 et 11).
- **Définir comme entrée par défaut de Windows pendant la connexion**, sous **Source d'entrée** : fait du côté enregistrement du câble (*CABLE Output*) le micro par défaut de Windows tant que l'appareil est connecté.

Le mode **Activé** du micro garde le micro ouvert. Une application qui enregistre un périphérique de sortie (par exemple la capture de sortie audio d'OBS) peut alors récupérer le micro à cet endroit. **Auto** ne peut pas savoir qui écoute une carte son. Sans le mode développeur, un appareil réglé sur **Activé** se comporte comme sur **Auto**.

### Reconnecter hors de portée {#away-reconnect}

En mode développeur, vous choisissez à quelle fréquence KikuLink tente de reconnecter un casque sorti de portée. Ce réglage se trouve dans l'onglet **Développeur** de **Périphériques audio > Tous les appareils audio**. Hors du mode développeur, KikuLink essaie pendant environ 9 minutes, de moins en moins souvent.

- **Limité** : KikuLink fait le nombre de **Tentatives** choisi, à l'**Intervalle** choisi.
- **Sans limite** : KikuLink continue d'essayer à l'**Intervalle** choisi tant que **Reconnecter automatiquement** est activé.
- **Désactivé** : KikuLink ne fait que trois tentatives rapides. Ensuite, le casque se reconnecte quand il se connecte lui-même au PC.

Chaque tentative peut reprendre le casque à un téléphone auquel il s'est connecté entre-temps.

### Tous les appareils audio dans les listes de sources {#every-audio-device}

Avec **Développeur > Fonctionnalités > Afficher tous les appareils audio dans les listes de sources** activé, les listes **Source de sortie** et **Source d'entrée** proposent tous les périphériques :

- Les sorties sans côté enregistrement (haut-parleurs, etc.) apparaissent sous **Écoute de contrôle**, puisqu'elles ne font que jouer le micro.
- Le câble 16 canaux de VB-CABLE apparaît sous le nom *CABLE Output · CABLE In 16ch* : le côté enregistrement qu'il partage, puis son propre nom.
- Le câble de la source de sortie apparaît grisé, suivi de *(utilisée comme source de sortie)*.

### Mélangeur de volume et coupure de la sortie {#volume-mixer}

Avec **Développeur > Fonctionnalités > Utiliser le mélangeur de volume** activé, KikuLink peut couper la sortie du PC et régler le volume de chaque application.

- **Couper le son de la sortie par défaut de Windows pendant la connexion** (sur l'écran **Mélangeur de volume** ; désactivé par défaut) coupe ce périphérique pendant la diffusion et rétablit son son quand la diffusion s'arrête.
  - La coupure s'applique à toutes les sources de capture, sauf le signal de test.
  - La coupure ne change rien à ce que capture KikuLink.
- La touche de coupure du son de Windows coupe alors plutôt le casque : KikuLink envoie du silence. Appuyez de nouveau sur la touche pour reprendre. Le périphérique reste coupé.
- Les touches de volume, qui rétablissent aussi le son dans Windows, laissent le périphérique coupé, et le casque continue de jouer.
- Avec un appareil LE Audio, la touche de coupure du son ne fait que maintenir le périphérique coupé.
- Un périphérique que vous aviez coupé vous-même reste coupé.
- Quand le mode développeur est désactivé, la coupure ne s'applique jamais, quel que soit ce réglage.
- L'écran **Mélangeur de volume** et le volet règlent le volume de chaque application, avec ou sans la coupure. Ils continuent de fonctionner quand la sortie est coupée, alors que le mélangeur de Windows peut couper le son dans ce cas.
- Si la sortie par défaut de Windows est un périphérique virtuel, la couper peut aussi rendre le flux muet. Désactivez alors la coupure.

{: .warning }
Si KikuLink se ferme de manière inattendue, le périphérique reste coupé. Rétablissez le son dans Windows.

## Taille max. des paquets média (par appareil) {#max-packet}

**Taille max. des paquets média** fixe la quantité maximale de données audio dans chaque paquet Bluetooth, de 679 à 1679 octets.

- Réglez-la dans **Développeur > Flux > Réglages des codecs**, un champ par appareil enregistré, ou avec `--max-packet <bytes>` en mode CLI.
- La limite propre à l'appareil audio (MTU) s'applique toujours elle aussi, et KikuLink utilise la plus petite des deux.
- Les modifications s'appliquent à partir de la connexion suivante.
- La valeur reste enregistrée, mais n'est pas utilisée tant que le mode développeur est désactivé. La valeur par défaut s'applique alors.

**1005 (par défaut) est recommandé.**

- 1005 tient dans un paquet de bande de base Bluetooth (3-DH5).
- Des valeurs plus grandes ne réduisent la surcharge que de 1 à 2 %, et chaque paquet perdu fait alors perdre davantage d'audio.
- 679 tient dans un paquet 2-DH5. C'est le minimum accepté par LDAC.

## Limite de la file d'envoi {#send-queue-limit}

**Développeur > Flux > Réglages des codecs > Limite de la file d'envoi** fixe la durée pendant laquelle un paquet média peut attendre dans la file d'envoi avant d'être abandonné : de 50 à 2000 ms (vide = 100 ms).

- Sur une bonne liaison, la limite ne change rien : aucun paquet ne s'en approche et le délai reste le même (voir [Latence](usage#latency)).
- La limite ne compte que lorsque la radio se bloque. Une limite plus courte échange alors une coupure dans le son contre moins de délai ensuite.

## Audio périmé et redémarrages du flux {#stale-audio}

Quand la radio se bloque, l'audio en retard est abandonné pour que le délai n'augmente pas davantage :

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    q{"Paquet transmis à l'adaptateur<br>dans la limite de la file<br>d'envoi (100 ms) ?"}
    q -->|"Oui"| a{"Livré par l'adaptateur<br>en 100 ms ?"}
    q -->|"Non"| drop["Abandonné"]
    a -->|"Oui"| play["Lu par le casque"]
    a -->|"Non"| drop
    drop -->|"40 % ou plus de l'audio<br>perdu en 10 s"| rs["Le flux redémarre dès que la liaison<br>est restée 5 s sans perte"]
```

- Seul l'audio est abandonné : les messages de contrôle, l'AVRCP et les appels arrivent toujours. Un adaptateur qui ne peut pas abandonner les paquets en retard les garde tous.
- La variable d'environnement `KIKULINK_MEDIA_FLUSH_MS` fixe une autre limite pour l'adaptateur, jusqu'à 1279 ms. `0` désactive l'abandon, et la limite de la file d'envoi revient à 350 ms (100 ms avec la faible latence LHDC V5).
- Le flux redémarre automatiquement au plus une fois toutes les 30 s. `KIKULINK_RESYNC_LOSS_PCT` fixe un autre seuil, et `0` désactive le redémarrage.
- **Paquets abandonnés** dans **Diagnostic > Flux** inclut les paquets abandonnés par l'adaptateur.

## Vérifier le flux média (kikulink_decode) {#verify-stream}

La plupart des casques ne peuvent pas indiquer quel codec est utilisé. Une capture HCI vous permet de vérifier ce que KikuLink a réellement envoyé.

### Enregistrer une capture {#hci-capture}

- **Diagnostic > Démarrer la capture HCI** / **Arrêter la capture HCI** enregistre un journal de paquets HCI : `hci_<date>_<time>.pklg`, à la racine du dossier des paramètres.
- Ce journal contient la négociation du codec et chaque paquet média envoyé.
- En mode CLI, `--hci-capture <file.pklg>` enregistre toute l'exécution.
- Par défaut, la capture est masquée. Elle ne contient ni audio, ni adresses Bluetooth, ni noms d'appareils, ni clés d'appairage, ni saisies au clavier ou à la souris. La taille des paquets et les horodatages sont conservés.
- **Enregistrer le paquet de diagnostic** inclut les captures masquées.
- Pour conserver l'audio pour `kikulink_decode`, activez **Développeur > Journalisation > Conserver l’audio dans les captures HCI** avant de démarrer la capture. En mode CLI, ajoutez `--hci-capture-keep audio`.
- **Conserver les adresses, les clés et les saisies dans les captures HCI** conserve aussi les noms d'appareils. Une capture enregistrée avec l'une de ces deux options activée n'est pas incluse dans le paquet de diagnostic.
- Si vous la démarrez pendant une connexion, KikuLink écrit d'abord les paquets d'établissement de connexion qu'il a mémorisés (établissement des canaux L2CAP et signalisation AVDTP, y compris la négociation du codec). Le fichier reste ainsi analysable.

{: .warning }
En LDAC 990 kbps, une capture grossit d'environ 0,5 Go par heure. Ne capturez que le temps nécessaire.

### Vérifier une capture {#check-capture}

Ouvrez la capture dans Wireshark, ou vérifiez-la avec l'outil de développement `kikulink_decode` (compilé depuis les sources, voir [Compilation](building)) :

```
kikulink_decode "%APPDATA%\KikuLink\hci_20260925_120000.pklg" -o C:\temp\check
```

L'outil suit la signalisation AVDTP (SET_CONFIGURATION / RECONFIGURE, et son acceptation par le casque). Il extrait les paquets média envoyés par KikuLink et les vérifie par rapport à la configuration négociée :

| Codec | Ce qui est vérifié | Sortie |
|:------|:-------------------|:-------|
| SBC, SBC XQ, FastStream, AAC, aptX, aptX HD, aptX LL, Opus, Opus 05, SSC | Décodage complet avec les décodeurs de référence ; paramètres des trames par rapport à la configuration ; nombre de trames dans l'en-tête de charge utile média | `<prefix>.<n>.<codec>.wav` à écouter |
| LDAC | En-têtes de trame uniquement (mot de synchronisation, fréquence d'échantillonnage, mode de canal, longueur de trame), nombre de trames, débit. `kikulink_decode` ne contient pas de décodeur LDAC | Rapport uniquement |
| LHDC V5 | En-têtes de trame uniquement (nombre de trames dans l'en-tête de charge utile média, numéros de séquence), débit. `kikulink_decode` ne contient pas de décodeur LHDC V5 | Rapport uniquement |
| aptX Adaptive | Son propre en-tête RTP (horodatage en nombre d'échantillons, mode de latence) et l'en-tête de paquet du codec uniquement. Il n'existe aucun décodeur open source | Rapport uniquement |

- `kikulink_decode --le-audio` fait de même pour une capture LE Audio (LC3 sur CIS).
- Pour chaque flux, l'outil signale aussi les trous dans les numéros de séquence RTP, la vitesse d'avancement de l'horodatage RTP, le débit, et le nombre de paquets ACL que le contrôleur Bluetooth a signalés comme terminés.
- La dernière ligne est `RESULT: OK` ou `RESULT: PROBLEMS FOUND` (code de sortie 0 ou 1).

{: .note }
Cela montre ce que KikuLink a envoyé, et que ces données sont valides pour le codec négocié. Comme un récepteur ne peut décoder que le codec négocié, un son correct dans le casque et un rapport sans erreur montrent de façon solide que le codec est réellement utilisé.

## Onglet Radio et mode Combiné {#radio-and-blend}

### L'onglet Radio {#radio-tab}

**Diagnostic > Radio** dessine la carte des canaux que l'adaptateur indique pour la liaison (Read AFH Channel Map). Vous voyez où la liaison rencontre des interférences, même sur un PC sans Wi-Fi.

- Les canaux en rouge sont ceux que l'AFH de l'adaptateur a écartés. Avec LHDC V5 à un débit fixe de 900 ou 1000 kbps sur un adaptateur RTL8761BU, KikuLink écarte aussi les canaux où des paquets échouent sans cesse.
- Quand la plus grande partie d'un canal Wi-Fi est rouge, l'onglet indique ce canal.
- Les canaux gris encadrés sont ceux que KikuLink a demandé à l'adaptateur d'éviter (Auto ou Manuel, voir [Éviter les canaux Wi-Fi](usage#avoid-wifi)). Les canaux Wi-Fi correspondants sont mis en évidence. Un canal Wi-Fi occupe environ 22 MHz, mais les numéros ne sont espacés que de 5 MHz : si vous évitez les canaux 4 à 9, la zone grise va d'environ 2 à 11.

En mode développeur, **Analyser** demande à Windows une nouvelle analyse Wi-Fi et dessine chaque réseau 2,4 GHz au-dessus de la bande, d'autant plus haut que son signal est fort.

- Depuis Windows 11 24H2, cette liste compte comme une donnée de localisation. Windows peut demander l'accès à la position et, si **Autoriser les applications de bureau à accéder à votre position** est désactivé, ne renvoie aucune liste.
- L'analyse ne change pas l'AFH : Auto n'évite toujours que le canal du PC lui-même (voir [Éviter les canaux Wi-Fi](usage#avoid-wifi) pour savoir pourquoi).

En mode développeur, la fiche de l'appareil affiche aussi **Fabricant indiqué** : le fabricant que le casque indique. Il s'agit souvent du fabricant de sa puce Bluetooth plutôt que de la marque. Le journal l'enregistre à chaque connexion. En nous le signalant, vous aidez KikuLink à reconnaître plus de casques.

### Combiné {#afh-blend}

Avec **Adaptateur > Développeur > Mode combiné pour éviter les canaux Wi-Fi** activé, **Éviter les canaux Wi-Fi** propose aussi **Combiné**, avec **Légère**, **Moyenne** ou **Forte**. Combiné évite ce qu'Auto évite, plus les canaux Bluetooth où deux indices signalent des interférences :

- Les réseaux Wi-Fi captés à moins de 11 MHz, pris en compte à partir de -90 dBm, et pleinement à -50 dBm.
- La fréquence à laquelle l'adaptateur lui-même a écarté le canal dans ses cartes de canaux récentes.

| Réglage | Canaux toujours utilisés (sur 79) |
|:--------|:----------------------------------|
| **Légère** | 56 |
| **Moyenne** | 48 |
| **Forte** | 40 |

- Plus le réglage est strict, plus un canal est vite évité, et moins il reste de canaux toujours utilisés.
- Avec Légère ou Moyenne, un réseau fort ne suffit pas à lui seul si l'adaptateur continue d'utiliser le canal sans problème.
- Tant que Combiné est actif, KikuLink recherche les réseaux Wi-Fi toutes les 2 minutes. Cette recherche nécessite l'accès à la position, comme **Analyser**. Sans cet accès, seule la carte de l'adaptateur décide.
- Si cet interrupteur ou le mode développeur est désactivé, Combiné fonctionne comme Auto.
- Dans `settings.json` et avec `--afh`, les valeurs sont `blend-mild`, `blend-medium` et `blend-strong`.

{: .warning }
Combiné n'a pas encore été mesuré avec de vrais adaptateurs et peut rendre la liaison moins bonne qu'Auto. Comparez-le avec le [test avec récepteur pair](#receiver) avant de le garder.

## Test avec récepteur pair (kikulink-sink) {#receiver}

La vue de qualité de liaison montre ce que KikuLink envoie. Pour voir ce qui arrive réellement, lancez `kikulink-sink` sur un second PC sous Linux.

- Le récepteur pilote directement l'adaptateur Bluetooth ordinaire de ce PC. L'adaptateur intégré convient.
- Il sert de récepteur A2DP pour tous les codecs, LDAC compris.
- Il mesure chaque paquet média qui arrive et fournit les statistiques sur le réseau.

### En ligne de commande {#receiver-cli}

1. Sur le PC Linux, lancez :

   ```bash
   git clone --depth 1 https://github.com/ThemeHackers/kiku-link
   cd KikuLink/tools/kikulink-sink
   sh setup.sh             # une fois : installe ce qui manque et compile le récepteur (Ubuntu / Debian)
   sudo ./kikulink-sink  # démarrer le récepteur (root : il prend le contrôle de l'adaptateur Bluetooth)
   ```

2. Sur le PC Windows, quittez KikuLink (zone de notification > **Quitter**) et lancez :

   ```bash
   kikulink-core.exe --cli --remote-sink auto -c ldac --test-tone
   ```

- `--remote-sink auto` trouve le récepteur sur le réseau local, et diffuse vers son adaptateur Bluetooth sauf si `-d` désigne un autre appareil.
- `--remote-sink <host[:port]>` désigne le récepteur au lieu de le rechercher.
- Sans `--test-tone`, le test envoie l'audio du système.
- Les statistiques du récepteur s'affichent toutes les 5 secondes et à la fin :
  - débit
  - paquets perdus et en retard (numéros de séquence RTP)
  - gigue et trous
  - coupures et sauts d'un tampon de lecture modélisé
  - erreurs de flux / de décodage
  - le RSSI au niveau du récepteur, relatif à sa plage de réception idéale : 0 = correct, négatif = trop faible

### Depuis la fenêtre {#receiver-window}

Inutile de quitter quoi que ce soit au préalable : la fenêtre utilise le KikuLink en cours d'exécution.

1. Ouvrez **Outils > Choisir les outils** et activez **Test avec récepteur pair**, puis ouvrez **Outils > Test avec récepteur pair**.
2. Laissez **Récepteur** vide pour trouver le récepteur sur le réseau local, ou saisissez son adresse. **Connecter** se connecte à ses statistiques.
3. Choisissez le codec, ses réglages et la source (**Signal de test** ou **Audio système**). Si nécessaire, réglez le MTU L2CAP et le tampon de lecture que propose le récepteur.
4. Cliquez sur **Démarrer**. Le test vérifie chaque étape et affiche ce que ce PC a envoyé à côté de ce que le récepteur a compté.

### Lire les résultats {#receiver-results}

- Les deux côtés comptent les paquets d'un flux à partir de son premier paquet, ce qui permet de comparer les paquets envoyés et reçus : les deux nombres doivent être égaux.
- Le Bluetooth retransmet les paquets radio perdus à l'intérieur des contrôleurs. L'adaptateur abandonne l'audio qu'il n'a pas pu livrer en 100 ms (voir [Audio périmé et redémarrages du flux](#stale-audio)).
- Une mauvaise liaison radio se traduit donc par des trous, de la gigue et des coupures au niveau du récepteur, et par des paquets abandonnés du côté émetteur.
- Aucun des deux côtés ne voit combien de fois les contrôleurs retransmettent.
- Les transmissions abandonnées ne comprennent que les paquets que l'adaptateur a renoncé à envoyer. L'audio abandonné après 100 ms peut aussi en faire partie. Sur une bonne liaison, la valeur reste à 0.

Remarques :

- Tant que l'outil fonctionne, l'adaptateur du récepteur n'est pas disponible pour la pile Bluetooth de ce PC.
- La découverte utilise une diffusion UDP sur le port 51201 : les deux PC doivent donc être sur le même segment réseau. Sinon, saisissez l'adresse.
- Voir `tools/kikulink-sink/README.md` pour toutes les options et le protocole des statistiques.

## Récepteur A2DP {#a2dp-sink}

Un téléphone ou un autre PC diffuse vers KikuLink, et le son est lu sur le périphérique de sortie de votre choix.

- Ouvrez **Outils > Choisir les outils** et activez **Récepteur A2DP**. Activez ensuite **Recevoir l'audio** dans **Outils > Récepteur A2DP**.
- Pendant 3 minutes, les autres appareils voient le PC comme un récepteur audio. Lancez l'association et la connexion depuis le téléphone. Un appareil déjà associé peut se connecter plus tard, tant que l'outil est activé.
- Choisissez la sortie dans l'outil. À défaut, la sortie par défaut est utilisée.
- Le volume du téléphone règle le volume de lecture (volume absolu AVRCP).
- Les codecs pris en charge sont SBC (y compris SBC XQ), AAC, aptX, aptX HD, aptX LL, FastStream, Opus, Opus 05, SSC, LDAC et LHDC V5. KikuLink n'a pas de décodeur pour aptX Adaptive, et ne le propose donc pas.
- Sous **Codecs autorisés**, vous définissez les codecs que le téléphone peut choisir. La sélection ne peut être modifiée que lorsque **Recevoir l'audio** est désactivé. SBC est toujours autorisé. L'Opus de Google est désactivé par défaut : un Pixel alternait entre Opus et aptX HD à chaque démarrage de la lecture, sans aucun son.
- Le flux vers le casque continue pendant la réception. Les deux partagent le temps radio d'un même adaptateur : avec des codecs à haut débit de part et d'autre, l'un ou l'autre peut saccader. Réduisez alors la qualité du casque ou utilisez un [second adaptateur](#a2dp-sink-second-adapter).
- Désactiver l'outil déconnecte l'appareil et rend le PC de nouveau invisible. Redémarrer KikuLink ou le Bluetooth désactive aussi l'outil.
- L'horloge du téléphone ne correspond jamais exactement à celle du PC. KikuLink lit donc un peu plus vite ou un peu plus lentement pour garder le tampon stable, sans supprimer ni répéter d'échantillons. **Correction d'horloge** indique l'écart en ppm.
- Tant que l'outil est activé, **Diagnostic > Réception** affiche des graphiques de la dernière minute, pour voir les craquements et la dérive au moment où ils se produisent. La page montre aussi la liaison avec le téléphone : signal (RSSI), saut de canaux (AFH) et temps radio utilisé par le flux reçu. Le temps radio est estimé d'après les paquets reçus, et ne compte donc pas les renvois.
- **Diagnostic > Radio** montre aussi la liaison avec le téléphone, dans sa propre carte **Réception**. Quand l'outil utilise l'adaptateur du casque, **Total, réception incluse** additionne le temps radio des deux flux. Au-delà d'environ 80 %, l'un ou l'autre peut saccader.

En ligne de commande : `kikulink-core.exe --cli --a2dp-sink`, éventuellement avec `--sink-output <fichier>.wav` ou en parallèle d'un flux (`-d <adresse>`). `--sink-codecs sbc,aac,aptxhd,opus` définit les codecs autorisés.

{: .warning }
Tant que l'outil est activé, tout appareil à proximité peut s'associer au PC sans confirmation. Désactivez-le quand vous avez terminé.

### Renvoyer l'audio reçu {#a2dp-sink-relay}

L'audio reçu peut servir de source à un flux vers un casque ou à une diffusion Auracast. Cela fonctionne aussi avec un téléphone sans LE Audio.

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart LR
    phone["Téléphone ou<br>autre PC"] -->|"Bluetooth"| bc["KikuLink :<br>décode, met en tampon environ 80 ms,<br>puis réencode"]
    bc -->|"Bluetooth"| hp["Casque"]
    bc -->|"Auracast"| au["Auditeurs de<br>la diffusion"]
```

- Dans **Périphériques audio**, choisissez **Reçu par Bluetooth** comme source de l'appareil. Pour une diffusion, choisissez cette source dans l'onglet **Auracast**.
- L'audio va directement au flux, sans passer par un périphérique Windows. Tant qu'un flux l'utilise, la sortie du PC ne le lit pas.
- Quand rien n'est reçu, le flux envoie du silence et continue.
- Si la fréquence d'échantillonnage du téléphone diffère de celle du flux, KikuLink la convertit. KikuLink suit aussi l'horloge du téléphone : le tampon reste à environ 80 ms.
- Les délais s'additionnent : la liaison avec le téléphone, le tampon, puis le délai propre au casque ou à la diffusion.
- Hors du mode développeur, un appareil avec cette source reçoit à la place le son lu par Windows.
- Cela fonctionne aussi quand l'outil utilise un [second adaptateur](#a2dp-sink-second-adapter). La réception et l'envoi ont alors chacun leur propre radio.

En ligne de commande : ajoutez `-m bluetooth` à `--a2dp-sink -d <adresse>` ou à `--a2dp-sink --auracast <nom>`.

### Recevoir avec un second adaptateur {#a2dp-sink-second-adapter}

Avec un second adaptateur USB pour la réception, la réception et le flux vers le casque ont chacun leur propre radio. Le second adaptateur doit utiliser WinUSB.

- Choisissez l'adaptateur sous **Adaptateur de réception**. La valeur par défaut est **Le même que pour le casque**. La liste ne peut pas être modifiée tant qu'un seul adaptateur utilise WinUSB.
- Le second adaptateur fonctionne dans son propre processus tant que l'outil est activé. Le Bluetooth principal de KikuLink n'utilise pas cet adaptateur avant la désactivation de l'outil.
- Le téléphone s'associe séparément au second adaptateur. Ces associations sont conservées dans `sink-adapter\pairing\`, à part de celles de vos casques.
- Ce processus se termine quand vous désactivez l'outil ou quittez KikuLink. S'il s'arrête de façon inattendue, l'outil se désactive et la lecture continue dans le casque.
- **Diagnostic > Réception** montre la liaison et le temps radio du second adaptateur. Ce temps radio n'est pas compté pour l'adaptateur du casque.
- Deux adaptateurs côte à côte partagent toujours la bande 2,4 GHz. Une rallonge USB permet de les éloigner.
- Cela n'a pas encore été testé avec deux vrais adaptateurs.

En ligne de commande : ajoutez `--sink-adapter <ID d'instance>` à `--a2dp-sink`. L'ID d'instance est le même que pour `-u`.

## Récepteur LE Audio {#le-audio-sink}

Un téléphone ou un autre PC diffuse vers KikuLink en LE Audio, et le son est lu sur le périphérique de sortie de votre choix.

- L'adaptateur doit prendre en charge LE Audio (voir [LE Audio](usage#le-audio)). L'outil ne fonctionne pas tant que le partage avec Windows est configuré dans **Outils > Périphériques**.
- Ouvrez **Outils > Choisir les outils** et activez **Récepteur LE Audio**. Activez ensuite **Recevoir l'audio** dans **Outils > Récepteur LE Audio**.
- Sur le téléphone, associez **KikuLink**. Le PC reste visible tant que l'outil est activé.
- Le codec est LC3, jusqu'à 48 kHz en stéréo. Le téléphone ne peut pas utiliser le micro du PC.
- Sur un même adaptateur, seul cet outil ou le [récepteur A2DP](#a2dp-sink) peut être activé : activer l'un désactive l'autre. Un récepteur A2DP sur un [second adaptateur](#a2dp-sink-second-adapter) reste activé.
- Tant que l'outil est activé, les appareils ne peuvent pas se connecter au PC en Bluetooth classique. Connectez votre casque depuis KikuLink.
- Désactiver l'outil déconnecte le téléphone.

En ligne de commande : `kikulink-core.exe --cli --le-audio-sink`, éventuellement avec `--sink-output <fichier>.wav`.

{: .warning }
Tant que l'outil est activé, tout appareil à proximité peut s'associer au PC sans confirmation. Désactivez-le quand vous avez terminé.

## Casques supplémentaires {#more-headphones}

Le son de Windows est lu sur 3 casques supplémentaires au maximum, en même temps que sur le casque du flux (A2DP uniquement).

- Ouvrez **Outils > Choisir les outils** et activez **Casques supplémentaires**. Dans **Outils > Casques supplémentaires**, choisissez ensuite **Ajouter** à côté des casques enregistrés voulus.
- Les casques ajoutés se connectent dès qu'un flux est en cours. Ils se reconnectent automatiquement après une extinction ou un passage hors de portée. **Retirer** les déconnecte.
- **Codec.** Chaque casque ajouté utilise son propre codec. Un changement de codec reconnecte le casque.
  - Sur **Auto**, KikuLink choisit un codec au débit modéré pour que tous les flux tiennent sur un seul adaptateur. C'est le codec du flux s'il s'agit d'AAC, d'aptX Adaptive, d'aptX ou de SBC et que le casque le prend en charge. Sinon, c'est le premier de cette liste que le casque prend en charge.
  - Sur Auto, AAC fonctionne à 192 kbps et SBC avec un bitpool de 35. aptX Adaptive démarre à son débit intermédiaire, avec ABR. aptX HD, LDAC, LHDC V5, SBC XQ et Opus ne sont jamais choisis automatiquement pour un casque ajouté.
  - Vous pouvez choisir n'importe quel codec pris en charge par le casque, et KikuLink l'utilise tel quel.
- Si un casque sur Auto continue à perdre de l'audio (au moins 2 % des paquets pendant 15 secondes), KikuLink le reconnecte une fois à un débit plus bas : AAC à 128 kbps ou SBC avec un bitpool de 29. Le casque garde ce débit jusqu'à la fin du flux ou jusqu'au choix d'un autre codec.
- Un casque ajouté utilise la fréquence d'échantillonnage du flux si son codec la prend en charge, jusqu'à 48 kHz sur Auto. Sinon, KikuLink rééchantillonne l'audio.
- Chaque casque ajouté a sa propre file d'envoi et son propre ABR, et son audio périmé est abandonné séparément (voir [Audio périmé](#stale-audio)). Sauf dans une paire TWS, les réglages du flux (égaliseur, crossfeed, inversion G/D, synchronisation du volume) ne s'appliquent qu'au casque du flux. Les casques ajoutés gardent leur propre volume.
- **Alignement.** Un casque lit chaque paquet peu après son arrivée, et beaucoup signalent ce délai (**Délai de l'appareil (signalé)** dans Diagnostic). KikuLink envoie l'audio plus tard aux casques dont le délai est plus court : si les valeurs signalées sont exactes, tous jouent ensemble. L'outil affiche ce retard ajouté sous **Retard de synchronisation**. Si un casque signale un délai erroné, utilisez **Décalage** pour avancer ou retarder sa lecture.
- Si un casque ajouté a un délai plus long que celui du flux, KikuLink retarde le casque du flux pour les aligner. Le son de ce dernier s'interrompt alors une fois.
- **Temps radio.** Un seul adaptateur transporte tous les flux. Le Bluetooth classique transporte environ 1 à 1,4 Mbit/s d'audio sur une bonne liaison, et moins en cas d'interférences.
  - Trois ou quatre flux de 200 à 380 kbps devraient passer. Les codecs à haut débit (LDAC, LHDC V5, aptX HD) sur deux casques ou plus risquent de ne pas passer.
  - Un flux qui ne suit plus abandonne l'audio ancien. Si son codec prend en charge l'ABR, celui-ci baisse le débit. L'ABR est toujours activé pour les casques ajoutés.
  - L'ajout de casques ne change pas le codec du flux. Si ce codec a un débit élevé, choisissez-en un plus bas sur sa carte.
- Sous **Canaux**, vous définissez ce que lit chaque casque : **Stéréo**, **Gauche**, **Droite** ou **Mono**. Deux enceintes peuvent par exemple lire chacune un côté.
- **Ajouter en TWS** réunit le casque du flux et celui que vous ajoutez en une seule paire stéréo (**Paire TWS**). Le casque du flux lit le côté gauche, celui que vous ajoutez le côté droit. Une seule paire est possible à la fois.
  - L'égaliseur, le crossfeed et l'inversion G/D du flux s'appliquent aux deux côtés. Le côté ajouté utilise le codec du flux si le casque le prend en charge.
  - **Décalage de la paire** corrige un retard entre les deux côtés. Avec **Volume commun**, les deux volumes changent ensemble.
  - Le mode casque-micro ne démarre pas tant qu'une paire est ajoutée.
- Des casques aux codecs différents peuvent rester légèrement décalés, même si les délais signalés sont exacts. Le même codec partout donne en général la meilleure synchronisation.
- L'outil Récepteur A2DP peut fonctionner en même temps : un téléphone qui se connecte au PC va à cet outil, et les casques que KikuLink connecte vont aux flux.
- Ne fonctionne pas avec les flux LE Audio. Le mode casque-micro (la liaison vocale) met en pause les casques ajoutés en même temps que le flux.

En ligne de commande : `kikulink-core.exe --cli -d <adresse> --also <adresse>[,<adresse>]`, avec `--also-at`, `--also-for`, `--also-offset`, `--also-codec` et `--also-codec-at` (voir `--help`).

## Liaison audio entre PC {#pc-audio-link}

Écoutez d'autres PC dans le casque connecté à ce PC. Les applications de ces PC peuvent aussi utiliser le micro du casque.

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart LR
    send["PC d'envoi<br>(jusqu'à 4)"] -->|"Audio par le<br>réseau domestique"| recv["PC de réception"]
    recv -->|"Bluetooth"| hp["Casque"]
    hp -.->|"Micro"| recv
    recv -.->|"Micro"| send
```

Associez les PC une seule fois avec un code, comme un appareil Bluetooth :

1. Sur chaque PC, activez **Paramètres > Avancé > Mode développeur**. Ouvrez ensuite **Outils > Choisir les outils** et activez **Liaison audio entre PC**.
2. Sur le PC auquel le casque est connecté, choisissez **Lire l'audio des autres PC** dans **Outils > Liaison audio entre PC**. Si Windows le demande, autorisez KikuLink dans le Pare-feu Windows.
3. Sur ce PC, sélectionnez **Autoriser un nouveau PC** sous **PC associés**. Un code à 6 chiffres apparaît ; il est valable 2 minutes.
4. Sur le PC d'envoi, choisissez **Envoyer l'audio de ce PC**, puis sélectionnez **Rechercher** sous **PC de réception sur le réseau**.
5. Sélectionnez **Associer** à côté du PC de réception, saisissez le code, puis sélectionnez de nouveau **Associer**. L'outil affiche **Connecté au PC de réception** dès que l'audio circule.

En savoir plus sur l'association :

- L'association se ferme après 3 codes erronés ou 2 minutes. Sélectionnez de nouveau **Autoriser un nouveau PC** pour obtenir un autre code.
- Le code n'apparaît que dans la fenêtre où vous avez sélectionné **Autoriser un nouveau PC**. Si vous l'avez fermée, sélectionnez **Obtenir un nouveau code**. L'ancien code ne fonctionne alors plus.
- Les deux PC gardent l'association en mémoire. **Retirer**, sous **PC associés**, ne l'efface que sur le PC où vous cliquez. Pour dissocier complètement deux PC, sélectionnez **Retirer** sur les deux.
- Un PC associé à plusieurs PC de réception envoie à celui choisi sous **Envoyer à**.
- L'audio entre PC associés est chiffré. Un PC non associé ne peut ni envoyer d'audio ni entendre le micro.
- Tant que **Lire l'audio des autres PC** est choisi sur un PC, les autres PC du réseau local voient son nom lors d'une recherche.

Certains réseaux bloquent la recherche entre PC. Si le PC de réception n'apparaît pas dans la liste, saisissez son adresse IP ou son nom sous **Adresse du PC de réception**, puis sélectionnez de nouveau **Rechercher**. Le PC d'envoi se connecte ensuite toujours à cette adresse.

Tous les PC utilisent le port 51210, sauf si vous modifiez **Port**. Utilisez le même port sur tous les PC.

**Lecture.**

- Sur le PC de réception, le son des autres PC est lu sur la sortie Windows par défaut et se mélange à celui de ce PC. Avec la source de sortie habituelle, le casque lit les deux.
- Pour envoyer le son d'un seul PC directement au casque, choisissez **Reçu d'un autre PC** comme source de sortie de l'appareil dans **Périphériques audio**. Seul le premier PC qui envoie de l'audio est alors lu.
- Le PC d'envoi continue de jouer sur ses propres haut-parleurs, sauf si sa sortie par défaut est muette ou est un périphérique virtuel.
- L'audio arrive environ 50 à 100 ms après le son propre du PC d'envoi.
- Le son surround est converti en stéréo sur le PC d'envoi.

**Micro.** Les applications du PC d'envoi peuvent utiliser le micro du casque, par exemple pour un appel :

- Sur le PC d'envoi, activez **Utiliser le micro du casque sur ce PC**.
- Sous **Micro pour les applis**, choisissez un câble virtuel. La liste utilise les mêmes noms de câbles que vos applications. Dans l'application, choisissez ce même câble comme micro.
- Avec un câble virtuel, le PC d'envoi n'utilise le micro que lorsqu'une application de ce PC enregistre depuis le câble. Avec **Sortie par défaut**, il l'utilise tant que **Utiliser le micro du casque sur ce PC** est activé.
- Si le micro du casque est réglé sur **Auto** dans **Périphériques audio** sur le PC de réception, le casque passe en qualité d'appel tant qu'un PC d'envoi utilise le micro. Pendant ce temps, la musique est de moins bonne qualité.
- Les réglages du micro du PC de réception (gain, réduction du bruit) ne s'appliquent pas à l'audio envoyé aux autres PC.

## Test de débit {#rate-test}

Trouve le débit le plus élevé que votre adaptateur et votre casque acceptent sans perte. Démarrez d'abord un flux. Ouvrez ensuite **Outils > Choisir les outils**, activez **Test de débit**, puis choisissez **Démarrer** dans **Outils > Test de débit**.

- **Étapes** : les débits à essayer, en kbps. Laissez le champ vide pour utiliser les étapes proposées. Pour les codecs à trames, elles encadrent chaque point où le nombre de trames par paquet change, selon la taille de paquet du flux.
- **Durée par étape** : la durée de lecture de chaque étape. Les pertes des 5 premières secondes après chaque changement comptent comme **Pertes au démarrage**, les suivantes comme **Pertes en régime stable**.
- **Test long des deux meilleurs** : les deux étapes avec le moins de pertes sont relues pendant cette durée.

Ce qui change selon le codec :

| Codec | Étapes |
|---|---|
| LHDC V5, AAC, Opus, Opus 05 | Le débit de l'encodeur, comme dans le champ de débit des réglages développeur du codec |
| LDAC | Ses modes de qualité : 330, 660 et 990 kbps |
| SBC, SBC XQ | Le bitpool, dans la plage acceptée par le casque |
| aptX, aptX HD, aptX LL, aptX Adaptive, FastStream, SSC | Rien : leur débit n'est pas réglable |

Chaque étape ne change que l'encodeur. La connexion est maintenue et le son continue, avec une brève coupure à chaque changement. L'ABR est désactivé pendant le test. Quand le test se termine ou s'arrête, ou quand le flux prend fin, les réglages du flux sont rétablis. Le test n'enregistre rien.

Les pertes proviennent des compteurs de KikuLink : paquets abandonnés dans la file d'envoi, paquets abandonnés par l'adaptateur sans avoir été remis et erreurs d'envoi. Elles ne mesurent pas ce que vous avez entendu. **Copier les résultats** copie le tableau sous forme de texte pour un rapport de problème. Le journal contient le même tableau.

En ligne de commande, `--rate-test <étape>[:<long>[:<étapes>]]` lance le test 2 secondes après le début du flux, par exemple `--rate-test 20:180:400,530,540`.

## Services et clés d'association {#shared-pairing}

Avec **Développeur > Débogage > Afficher les services** activé, un appareil enregistré a une étiquette **Services** dans **Périphériques audio**.

- Pour une entrée LE Audio, l'étiquette liste les services GATT que l'appareil avait à sa dernière connexion, sans clés.
- Pour un appareil classique, l'étiquette affiche les clés d'association (si **Afficher les clés d'association** est activé) et la liste des services.

### Clés d'association {#pairing-keys}

Avec **Développeur > Débogage > Afficher les clés d'association** activé, la section **Clés d'association** vient en premier, repliée jusqu'à ce que vous cliquiez dessus. C'est un tableau **Nom** / **Valeur**, comme les services :

| Nom | Valeur |
|:-----|:------|
| **Link Key** | La clé de liaison que KikuLink garde pour l'appareil, avec son type |
| **Long Term Key (LTK)** | La clé LE de l'appareil, avec sa taille (p. ex. *Taille de clé 16*) |
| **Identity Resolving Key (IRK)** | L'autre clé LE de l'appareil |

D'où viennent les clés LE :

- Les clés LE découlent de la clé de liaison. KikuLink les demande à l'appareil juste après l'association, ou à la connexion suivante s'il était associé auparavant (une fois par appareil à chaque démarrage du Bluetooth).
- Les deux côtés dérivent la Long Term Key de la clé de liaison (dérivation de clés entre transports), et l'appareil envoie son Identity Resolving Key.
- Seuls les appareils compatibles fournissent les clés LE, et uniquement sur une connexion que KikuLink dirige (en général une connexion qu'il a ouverte). LE Audio n'a pas besoin d'être activé.
- Une clé que KikuLink n'a pas affiche **Non disponible**, jamais une valeur inventée.
- S'il manque les clés LE, une ligne sous les clés en donne la raison : pas encore demandées (KikuLink ne les demande que sur une connexion qu'il ouvre), ou la réponse de l'appareil (ne peut pas les fournir, refus, pas de réponse).

Copier les clés :

- Les clés sont affichées dans l'ordre d'envoi de Bluetooth (octet de poids faible en premier).
- Windows n'enregistre pas le type d'une clé : une clé importée de Windows reçoit donc le type 4.
- Le bouton de copie à côté d'une clé la copie. Vous pouvez par exemple donner à un autre système du même PC la même association avec le même adaptateur.

{: .warning }
Toute personne qui possède ces clés peut se faire passer pour l'appareil. Ne les partagez pas.

### Services {#services}

- Sous les clés (ou seuls, si **Afficher les clés d'association** est désactivé), l'étiquette liste les services que l'appareil propose, sous forme de tableau **Nom** / **GUID**.
- **Nom** est le nom Bluetooth, sinon celui que donne l'appareil, sinon le nom d'un fabricant connu, comme Qualcomm GAIA ou Google Fast Pair. **Service inconnu** s'affiche s'il n'y en a aucun.
- KikuLink demande la liste pendant que l'appareil est connecté. Sinon, l'étiquette affiche la liste de sa dernière connexion.

## Encodeur aptX Adaptive {#aptx-adaptive-encoder}

- L'encodeur est l'encodeur aptX Adaptive en Rust pur d'[AKS-Logic/aptx-adaptive-linux](https://github.com/AKS-Logic/aptx-adaptive-linux) (MIT).
- L'amont le décrit comme une réimplémentation en salle blanche dont les tables numériques ont été reconstituées à partir de binaires Qualcomm distribués, obtenus légalement, et de captures radio. Aucun code, SDK ni binaire de Qualcomm n'est inclus (voir [Licences](licenses)).
- L'aptX Adaptive réussit les tests unitaires, la suite de tests bit à bit de l'amont et le test de bout en bout avec le récepteur Bluetooth virtuel (`tools/kikulink-emu-test`).
- Le test de bout en bout vérifie l'en-tête RTP, la taille des paquets et les types de trames. L'audio n'est pas décodé, faute de décodeur ouvert.
- L'amont indique que l'encodeur fonctionne sous Linux / PipeWire avec les Bose QuietComfort Ultra (1re génération) et B&W Px7 S2e à 48 kHz, en Haute et en Faible latence.

## Remarques sur l'implémentation des codecs {#codec-implementation}

- **aptX HD et aptX Low Latency** suivent les implémentations d'Android / PipeWire. Les deux fonctionnent sur un appareil réel (voir [Matériel vérifié](hardware)).
- **LHDC V5** : KikuLink utilise un portage en C de l'encodeur LHDC V5 que Google a ajouté à Android 17 (AOSP, Apache-2.0). Ce portage produit exactement les mêmes bits que l'encodeur Rust d'AOSP, et la signalisation A2DP suit `a2dp_vendor_lhdcv5` d'Android. LHDC V2/V3 et le mode sans perte « LHDC-RAW » n'ont pas d'encodeur open source.
- **aptX Adaptive** : voir [Encodeur aptX Adaptive](#aptx-adaptive-encoder). La Faible latence utilise 270 kbps sur les récepteurs R2. Le 96 kHz nécessite un récepteur R2 qui annonce 96 kHz. La Faible latence n'utilise jamais le 96 kHz, et Auto diffuse en 48 kHz. Choisissez l'aptX Adaptive avec `-c aptxad` en ligne de commande.
- **Opus** : codec propriétaire Opus A2DP d'Android (Android 13+, identifiant fabricant 0x000000E0 Google), trames de 20 ms, libopus 1.6.1. 256 kbps en stéréo, comme le demande Android (Standard 192, Mobile 128 kbps). Réussit le test de bout en bout avec un récepteur virtuel.
- **SBC XQ** utilise le double canal, avec un bitpool de 43 à 48 kHz (552 kbps), et nécessite un récepteur dont le SBC permet le double canal avec un bitpool de 29 ou plus.
- **FastStream** réussit le test de bout en bout avec un récepteur virtuel.

## Plateformes prises en charge {#platform-support}

| Composant | Windows 10 (x64 / ARM64) | Windows 11 (x64 / ARM64) | Linux (Ubuntu) |
|:----------|:----------------:|:----------------:|:--------------:|
| **KikuLink** (fenêtre, zone de notification) | ✅ (pas encore essayé sur du vrai matériel) | ✅ | Expérimental, pas encore de version publiée (voir [Linux](usage#linux)) |
| `kikulink-core --cli` (ligne de commande) | ✅ (pas encore essayé sur du vrai matériel) | ✅ | Expérimental, pas encore de version publiée (voir [Linux](setup#linux)) |
| [Compilation depuis les sources](building) | ✅ (Rust, Visual Studio 2022+) | ✅ (Rust, Visual Studio 2022+) | ✅ (voir [Compiler sous Linux](building#linux)) |
| `kikulink_decode` (vérificateur de flux) | ✅ | ✅ | ✅ |
| Test de bout en bout `tools/kikulink-emu-test` | ✅ | ✅ | ✅ (certains cas nécessitent Windows) |
| Adaptateur virtuel `kikulink-emu --controller vhci` | ❌ | ❌ | ✅ |
| [Récepteur de mesure](#receiver) `tools/kikulink-sink` | ❌ | ❌ | ✅ |

- `setup.sh` installe Rust et les bibliothèques de décodage du récepteur de mesure. Le script prend en charge Ubuntu et Debian. Sur les autres distributions, installez les paquets vous-même.
- Aucune version n'est encore publiée pour macOS. Vous pouvez compiler l'application depuis les sources (voir [Compilation](building#macos)).

## Détails sur les adaptateurs {#adapter-details}

- **Intel AX211** : le chargement du firmware depuis le bootloader prend 1,5–1,7 s. `ibt-0180-0041` correspond à la variante 0x1B, `ibt-1040-0041` à la variante 0x19.
- **Intel 7260 / 3160 / 7265 / 3165 / 3168** : KikuLink applique le correctif `ibt-hw-*.bseq` correspondant, tiré de `intel/` dans linux-firmware, s'il est présent.
- **Broadcom** : KikuLink détecte aussi les adaptateurs qui annoncent la classe fabricant `FF/01/01` au lieu de la classe Bluetooth `E0/01/01` (dongles OEM BCM20702).
- **Actions ATS2851** : l'adaptateur annonce des commandes qu'il ne prend pas en charge. KikuLink les masque.
- **Dongle « Realtek Bluetooth 6.0 » (0BDA:A760)** : annonce la sous-version LMP 0x8761.
- **Firmware Realtek** : si linux-firmware n'a pas de fichier de configuration pour une puce, **Télécharger le firmware** enregistre un `_config.bin` vide, et la puce utilise ses propres réglages. KikuLink vérifie chaque fichier avec son empreinte SHA-256 attendue.
- **LE Audio sur le MediaTek MT7925** n'a diffusé du son que dans certains essais.

## Matériel de test {#test-equipment}

| Quoi | Configuration | Codecs | Résultat |
|:--|:--|:--|:--|
| Récepteur de mesure [`tools/kikulink-sink`](#receiver) (ancienne version en Python) | TP-Link UB500 → Ubuntu 26.04 (Intel AX201) par radio | SBC, AAC, aptX, aptX HD, aptX LL, LDAC | ✅ Reçu sans perte |
| Liaison virtuelle `tools/kikulink-emu` | Sans radio | Tous les codecs, et LE Audio | ✅ Le test de bout en bout réussit |

## Toutes les options {#all-options}

Les principales options de `kikulink-core.exe --cli` (utilisation de base : [Mode CLI](usage#cli-mode)). `-h` les affiche toutes.

| Option | Description |
|:-------|:------------|
| `-d <addr>` | Adresse Bluetooth du casque / du récepteur (`AA:BB:CC:DD:EE:FF` ; par défaut : le premier appareil audio associé à Windows ou à Linux) |
| `--device-name <name>` | Le nom de l'appareil, avec `-d`, comme pour un appareil enregistré |
| `--noise-control <mode>` | Écouteurs avec contrôle du bruit : passe à ce mode de contrôle du bruit (`off`, `anc`, `transparency`, `adaptive`) dès que les écouteurs le prennent en charge |
| `-l` | Lister les appareils Bluetooth associés à Windows ou à Linux et quitter |
| `-u <adapter>` | L'adaptateur USB à utiliser lorsque plusieurs ont WinUSB : ID d'instance, chemin du périphérique ou `VID:PID` (p. ex. `0bda:8771`). Sous Linux, le nom de l'adaptateur dans le système, comme `hci0`, convient aussi |
| `-c <codec>` | `ldac`, `aptxhd`, `aptxll`, `aptx`, `aptxad`, `aac`, `sbcxq`, `sbc`, `lhdcv5`, `opus`, `opus05`, `ssc`, `faststream`, `auto` (par défaut : `auto`) |
| `-q <mode>` | Qualité : `hq` (Haute, par défaut) ; LDAC et LHDC V5 aussi `sq` (Moyenne) et `mq` (Basse), LHDC V5 aussi `mhq` (Moyenne-haute) ; aptX Adaptive aussi `ll` (Faible latence). Les autres codecs traitent tout niveau comme `hq` |
| `-a` | ABR (LDAC, LHDC V5 et aptX Adaptive ; SBC / SBC XQ : bitpool adaptatif) |
| `--fallback` | Si le casque ne propose pas le codec `-c`, se replier sur le meilleur codec qu'il propose, comme l'application, au lieu de s'arrêter avec une erreur |
| `-m <mode>` | Mode de capture : `loopback` (par défaut), `virtual`, `app`, `bluetooth` (avec `--a2dp-sink`), `pc_link` (voir [Liaison audio entre PC](#pc-audio-link)) |
| `--audio-device <id>` | Périphérique de rendu pour `-m virtual` |
| `--app <exe>` | Fichier du programme pour `-m app`, par exemple `spotify.exe` sous Windows, `firefox` sous Linux ou `Music` sous macOS |
| `--headset-mic` | Micro du casque (voir [Source d'entrée](usage#input-source)) : joue le micro du casque dans `--mic-output` ; pendant ce temps, un appareil classique joue en qualité d'appel. Avec `--le-audio`, utilise la configuration LE Audio qui transporte aussi le micro |
| `--mic-output <nom>` | Le périphérique de sortie dans lequel le micro est joué, par une partie de son nom (p. ex. `"CABLE Input"` ; par défaut : la sortie par défaut de Windows), ou un fichier `.wav` à écrire. Sous Linux, la valeur par défaut est un périphérique d'entrée nommé [KikuLink Microphone](setup#linux-microphone) |
| `--voice-codec <cvsd\|msbc\|lc3_swb>` | Avec `--headset-mic`, un appareil classique : le meilleur codec d'appel à utiliser (le suivant de moindre qualité si le casque ne le prend pas en charge ; par défaut : le meilleur pris en charge des deux côtés) |
| `--mic-rate <Hz>` | Avec `--headset-mic --le-audio` : la fréquence d'échantillonnage du micro (p. ex. `16000` ; si le casque ne la prend pas en charge, la première fréquence qu'il prend en charge est utilisée) |
| `--mic-gain <dB>` | Avec `--headset-mic` : le gain du micro (de -12 à 24 ; 0 par défaut) |
| `--mic-noise-suppression` | Avec `--headset-mic` : réduit le bruit du micro |
| `--rate <hz>` | Fréquence d'échantillonnage de la capture (par défaut : 48 kHz, ou une autre fréquence annoncée par l'appareil s'il n'a pas 48 kHz) |
| `--bits <16\|24>` | Profondeur de bits (par défaut : 24 lorsque le codec le permet) |
| `--max-packet <bytes>` | Taille max. des paquets média, 679-1679, 1005 par défaut (voir [Taille max. des paquets média](#max-packet)) |
| `--sbc-blocks <n>`, `--sbc-subbands <n>`, `--sbc-alloc <method>`, `--sbc-bitpool <n>` | Structure des trames SBC / SBC XQ : blocs 4/8/12/16 (16 par défaut), sous-bandes 4/8 (8 par défaut), allocation `loudness` (par défaut) ou `snr`, bitpool (par défaut : selon la qualité ; au-delà de 53, nécessite `--unlisted-options`) |
| `--sbc-mode <mode>` | Mode de canal SBC : `joint_stereo` (par défaut), `stereo`, `mono` (le double canal est `-c sbcxq`) |
| `--afh <auto\|off\|6,11>` | Classification des canaux AFH par l'hôte (voir [Qualité de liaison et AFH](usage#link-quality)) |
| `--remote-sink <host[:port]\|auto>` | Afficher ce que reçoit le récepteur pair ; sans `-d`, diffuser vers ce récepteur (voir [Test avec récepteur pair](#receiver)) |
| `--scan [seconds]` | Lister les appareils à proximité et quitter (10 secondes par défaut) |
| `--probe` | Enregistrer dans `logs\probe\` ce que l'adaptateur répond aux commandes de lecture et quitter, pour les adaptateurs que KikuLink ne peut pas encore utiliser (voir [Ajouter la prise en charge d'une puce](chip-support)) |
| `--script <file>`, `--allow-writes` | Exécuter un script de puce sur l'adaptateur, enregistrer son rapport et quitter ; `--allow-writes` laisse s'exécuter les lignes susceptibles de modifier la puce (voir [Ajouter la prise en charge d'une puce](chip-support#chip-scripts)) |
| `-h` | Afficher l'aide |
| `--services` | Lister, une fois le flux lancé, les services que l'appareil indique en SDP |

### Options LE Audio {#le-audio-cli}

`kikulink-core.exe --cli -h` liste toutes les options LE (voir [LE Audio](usage#le-audio)) :

| Option | Description |
|:-------|:------------|
| `--le-audio -d <adresse>` | Diffuser vers un appareil LE Audio |
| `--le-device <adresse>` | Ajouter un autre appareil du groupe (le second écouteur) |
| `--le-scan` | Lister les appareils LE Audio à proximité |
| `--le-low-latency` / `--le-preset <nom>` | Choisir la configuration |

### Options pour le développement et les tests {#cli-dev-options}

Voir [Compilation](building#emu).

| Option | Description |
|:-------|:------------|
| `--hci-tcp <host:port>` | Un contrôleur virtuel via TCP au lieu de l'adaptateur WinUSB |
| `--adapter-way <way>` | Linux : façon d'utiliser l'adaptateur : `auto` (par défaut), `direct` ou `system`. Voir [Installation](setup#linux-choose-adapter) |
| `--hci-socket <hciN>` | Linux : utiliser cet adaptateur, par exemple `hci0`, via le pilote du système, quelles que soient les autres options |
| `--test-tone` | 1 kHz à gauche / 1,5 kHz à droite au lieu de l'audio capturé |
| `--duration <s>` | Arrêt après ce nombre de secondes |
| `--sessions <n>` | Diffuser n fois de suite, comme Déconnecter / Connecter dans l'application |
| `--restart` | Avec `--sessions` : redémarrer le Bluetooth entre les sessions |
| `--listen-idle` | Avant la première session, démarrer le Bluetooth et attendre que le casque se connecte de lui-même au PC |
| `--restart-on-link` | Relancer la session dès que sa liaison est établie, comme lorsqu'un réglage change pendant la connexion |
| `--wait-off` | Éteindre le casque ne met pas fin à l'exécution |
| `--eq <Hz>:<dB>[:<Q>[:<type>]],...` | L'égaliseur activé avec ces points ; type `peak`, `lowshelf`, `highshelf`, `highpass` ou `lowpass` |
| `--hci-capture <file.pklg>` | Capture HCI de toute l'exécution |
| `--hci-capture-keep <what>` | Ce que la capture conserve : `audio`, `private` (adresses, noms, clés, saisies) ou `all` |

### Sans --cli {#without-cli}

- Sans `--cli`, `kikulink-core.exe` s'exécute comme programme résident et lance aussi la fenêtre.
- `--background` ne lance que l'icône de la zone de notification. **Démarrer avec Windows** l'utilise lorsque **Démarrer dans la zone de notification** est activé.
- `--tray` (Linux) ne lance que l'icône de la zone de notification. Si aucune icône n'apparaît dans les 20 secondes, la fenêtre s'ouvre. Sous Linux, **Démarrer dans la zone de notification** utilise `--tray` au lieu de `--background`.
- `kikulink-core.exe --quit` demande à un KikuLink en cours d'exécution d'arrêter la diffusion et de quitter. Le programme d'installation l'utilise.
- `kikulink-core.exe --resync` redémarre le flux d'un KikuLink en cours d'exécution, comme **Réinitialiser le retard audio**.

## Fichiers de paramètres {#settings-files}

- KikuLink garde une entrée par appareil dans `profiles.json` : le codec de l'appareil, les réglages de chaque codec et son ordre des codecs. Dans ce fichier, l'entrée s'appelle « *appareil* | *codec* ». La fenêtre et le menu de la zone de notification n'affichent que le nom de l'appareil.
- `settings.json` contient les paramètres de l'application, par exemple **Éviter les canaux Wi-Fi** sous `"afh"`.
- **Démarrer avec Windows** est la valeur `KikuLink` sous `HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run`. Sa donnée est `"<folder>\kikulink-core.exe"`, suivie de `--background` lorsque **Démarrer dans la zone de notification** est activé. Pour désactiver le réglage à la main, supprimez cette valeur.
