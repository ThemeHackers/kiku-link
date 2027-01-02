---
title: セットアップ
layout: default
parent: ホーム
nav_order: 1
---

# セットアップ
{: .no_toc }

## 目次
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## 前提条件 {#prerequisites}

- **Windows 10 / 11** (x64 または ARM64)
- **BlueCaster 用の USB Bluetooth アダプター**。別のドングルをおすすめします。USB 接続の内蔵アダプターも使えますが、その場合は Windows 自身の Bluetooth が使えなくなります（[手順 2](#winusb) を参照）。

BlueCaster が WinUSB ドライバーを割り当てるので、[Zadig](#zadig) は必要ありません。

Linux や Mac で使う場合は、[Linux](#linux) または [macOS](#macos) を参照してください。どちらも実験的な対応です。

## BlueCaster のインストール {#installing-bluecaster}

[リリース](https://github.com/SeiyaFunaokaJP/BlueCaster/releases)はそれぞれ 2 つの形式で配布しています。中のファイルはどちらも同じです。

| | インストーラー版 | ポータブル版 |
|:--|:--|:--|
| ファイル（x64） | `BlueCaster-<バージョン>-win64-setup.exe` | `BlueCaster-<バージョン>-win64-portable.zip` |
| ファイル（ARM64） | `BlueCaster-<バージョン>-arm64-setup.exe` | `BlueCaster-<バージョン>-arm64-portable.zip` |
| 起動方法 | スタートメニューの **BlueCaster** | 好きな場所に展開して `bluecaster.exe` を実行 |
| 更新 | **設定 > 更新 > 今すぐ更新** | アプリは通知するだけ |
| プログラムの場所 | `%LOCALAPPDATA%\BlueCaster\` | 展開した場所 |

- インストーラー版は管理者権限なしでインストールでき、アンインストーラーも追加します。
- ポータブル版では、`bluecaster.exe`、`bluecaster-core.exe`、`bluecaster-driver.exe` を同じフォルダーに置いてください。
- どちらの形式も、設定、プロファイル、リンクキー、ファームウェアを `%APPDATA%\BlueCaster` に保存します。そのため、形式を切り替えても設定はそのまま使えます。

{: .warning }
アンインストールすると、**ユーザーデータを削除する** をオフにしない限り、`%APPDATA%\BlueCaster` も削除されます。

v1 や 2.0.x（A2DP Windows Bridge）から乗り換える場合は、古いバージョンが入ったままインストーラーを実行してください。設定とペアリングは引き継がれます（[詳細](upgrading#from-v1)）。

## 手順 1: 初回セットアップ {#first-run}

USB Bluetooth アダプターを挿して BlueCaster を起動してください。**セットアップウィザード** の 4 つの手順で、最初の接続まで行えます。

- ウィザードは、オーディオデバイスがまだないか、WinUSB のアダプターがないときに開きます。
- **あとで設定する** を押すと、残りの手順をスキップします。**設定 > 詳細設定 > セットアップを実行** でもう一度開けます。

### 1. アダプターを選ぶ {#1-choose-the-adapter}

- お使いのアダプターがなければ、挿してから **再検出** を押します。
- **非対応** と表示されたアダプターは選べません。

### 2. ドライバーとファームウェア {#2-driver-and-firmware}

**このアダプターを準備** を押すと、アダプターのドライバーを WinUSB に置き換え（[手順 2](#winusb)）、必要な Realtek のファームウェアをダウンロードします（[ファームウェア](#firmware)）。Windows が管理者の許可を求めます。

{: .warning }
このアダプター経由で Windows にペアリングしたデバイス（キーボードやマウスなど）は、BlueCaster がアダプターを使っている間、Windows で使えなくなります。**このアダプターを準備** を押すと先にその一覧が表示され、**キャンセル** を選べばそのまま使い続けられます。専用の USB レシーバーを使うデバイスは影響を受けません。

### 3. オーディオデバイスを探す {#3-find-your-audio-devices}

1. オーディオデバイスをペアリングモードにします。検索は自動で始まります。
2. デバイスの横の **接続** を押します。アドレスを入力して **使う** を押しても構いません。
3. BlueCaster がコーデックを自動（デバイスが対応する最良のコーデック）にしてデバイスを保存し、接続します。

- **デバイスを追加** を押すと、今のデバイスを切断して別のデバイスを探します。
- **Windows のペアリングを取り込む** で、このアダプター経由で Windows がペアリングしたデバイスを引き継げます（[手順 3](#headphones)）。
- **次へ** はデバイスがなくても押せます。デバイスはあとで **オーディオデバイス** で追加できます。

#### 仮想ケーブル {#virtual-cables}

新しいデバイスの出力ソースとマイク用のケーブルは、インストールされているケーブルに応じて BlueCaster が選びます（[詳細](usage#microphone-cables)）。

| ケーブル | おすすめの用途 | セットアップでの操作 |
|:--|:--|:--|
| Hi-Fi Cable | 再生音（遅延が最も少ない） | **ダウンロード** で VB-Audio のページを開く |
| VB-CABLE | ヘッドホンのマイク | **インストール** で VB-Audio のパッケージ（1.3 MB）をダウンロードしてインストール |

- VB-CABLE の管理者の確認が表示されないときは、Windows を再起動してください。
- あとからケーブルをインストールすると、BlueCaster が自動で設定したデバイスを設定し直します。

{: .note }
どちらのケーブルも VB-Audio のドネーションウェアです（[vb-cable.com](https://vb-cable.com/)）。BlueCaster は VB-CABLE を同梱しておらず、寄付は VB-Audio に届きます。企業などの組織には、インストールごとのライセンスが必要です（[ライセンス](https://vb-audio.com/Services/licensing.htm)）。

### 4. 全般設定 {#4-general-settings}

同じ項目は設定画面にもあります。初回のセットアップでは、**Windows 起動時に開始** と **トレイに最小化して起動** がオンになります。

## 手順 2: アダプターに WinUSB を割り当てる {#winusb}

BlueCaster は、Windows に標準で入っている汎用 USB ドライバー WinUSB を通して、アダプターを直接制御します。

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 60
---
flowchart LR
    win["Windows のドライバー<br>アダプターは Windows で使える"] -->|"このアダプターを準備"| usb["WinUSB<br>アダプターは BlueCaster で使える"]
    usb -->|"元のドライバーに戻す"| win
```

ウィザードの **このアダプターを準備** がこの作業を行います。手動で行う場合は、**アダプター** 画面で **WinUSB ドライバーに置き換える** をクリックします。

ドライバーの行に **挿し直すか Windows を再起動** と表示されたら、アダプターを抜いて挿し直してください（内蔵アダプターの場合は Windows を再起動します）。それまでは、接続が `failed to initialize WinUSB (error 50)` で失敗します。

{: .warning }
WinUSB を割り当てている間は、Windows の Bluetooth はそのアダプターを使えません。内蔵アダプターを BlueCaster に使うと、ドライバーを戻すまで **PC で Windows の Bluetooth がまったく使えなくなります**（マウス、キーボード、ほかのオーディオデバイスも使えません）。

### アダプターを Windows に戻す {#giving-the-adapter-back-to-windows}

**アダプター** 画面の **元のドライバーに戻す** で、アダプターを Windows の Bluetooth に戻せます。

- Windows が使う Bluetooth アダプターは一度に 1 つだけです。ほかのアダプターが使われている場合は、デバイス マネージャーでそのアダプターを無効にし、このアダプターを挿し直してください。
- このアダプター経由で Windows にペアリングしていたヘッドホンは、ペアリングし直さずに Windows で接続できます。BlueCaster が新しいキーを Windows に渡します。
- LE のデバイス（LE Audio）は、Windows でペアリングし直す必要があります。開発者モードでは、LE のキーの受け渡しも試せます（[詳細](advanced#developer-debug)）。

### アンインストールするとき {#when-you-uninstall}

| 項目 | 内容 | 既定 |
|:--|:--|:--|
| **元の Bluetooth ドライバーに戻す** | BlueCaster が WinUSB を割り当てたすべてのアダプターを元に戻す | オン |
| **ユーザーデータを削除する** | `%APPDATA%\BlueCaster` の設定、コーデック、ペアリング、ファームウェアを削除する | オン |
| **VB-CABLE を削除する**、**Hi-Fi Cable を削除する** | 仮想ケーブルをアンインストールする | オフ（ほかのアプリも使っていることがあるため） |

- Zadig で設定したアダプターでは、**元の Bluetooth ドライバーに戻す** は既定でオフです。オンにすると、ドライバーは Windows が選びます。
- 更新時とサイレント アンインストール（`/S`）では、WinUSB とユーザーデータは残ります。

### Zadig を使う場合 {#zadig}

[Zadig](https://zadig.akeo.ie/) で入れた WinUSB ドライバーでも同じように動きます。

1. Zadig で **Options > List All Devices** を選びます。
2. USB Bluetooth アダプターを選びます。
3. **WinUSB** を選び、**Replace Driver** をクリックします。

### デバイス マネージャーで手動で行う {#device-manager}

アダプターが BlueCaster の一覧に表示されないときや、**アダプター** 画面のボタンが失敗するときは、デバイス マネージャー（**スタート** を右クリック）を使います。どちらの作業にも管理者権限が必要です。

**WinUSB ドライバーに置き換える**

1. **Bluetooth** の下でアダプターを探します。**表示 > デバイス (接続別)** にすると、内蔵の Bluetooth と見分けやすくなります。
2. アダプターを右クリック > **ドライバーの更新** > **コンピューターを参照してドライバーを検索** > **コンピューター上の利用可能なドライバーの一覧から選択します** を選びます。
3. デバイスの種類を聞かれたら、**ユニバーサル シリアル バス デバイス** を選びます。
4. **互換性のあるハードウェアを表示** のチェックを外し、製造元とモデルの両方に **WinUsb デバイス** を選びます。**次へ** をクリックして確認します。
5. BlueCaster を再起動するか、**アダプター** 画面を開き直します。

**元のドライバーに戻す**

1. **ユニバーサル シリアル バス デバイス** の下のアダプターを右クリック > **デバイスのアンインストール** を選びます。ドライバーを Zadig で入れた場合は、**このデバイスのドライバーを削除しようとしました** にもチェックを入れます。
2. アダプターを抜いて挿し直します。Windows が標準のドライバーを入れます。
3. アダプターに黄色の印（例: コード 31）が付いたら、**ドライバーの更新** > **コンピューターを参照してドライバーを検索** > **コンピューター上の利用可能なドライバーの一覧から選択します** > **汎用 Bluetooth アダプター** を選びます。

## 手順 3: ヘッドホンを探す {#headphones}

ヘッドホンをペアリングモードにしてから、**オーディオデバイス** 画面で **デバイスを追加 > デバイスを検索** を押します。検索は 30 秒間続きます。ウィザードでは、デバイスが接続されるまで検索が続きます。

### アドレスを手動で入力する {#entering-the-address-by-hand}

検索で見つからないときは、**手動入力:** にヘッドホンの Bluetooth アドレスを入力して **使う** をクリックします。`AA:BB:CC:DD:EE:FF` や `AABBCCDDEEFF` など、一般的な形式で入力できます。

Windows とペアリングしたヘッドホンのアドレスは、**設定 > Bluetooth とデバイス** でデバイスをクリックし、**プロパティ** を開くと確認できます。

### Windows のペアリングを取り込む {#importing-pairings-from-windows}

このアダプター経由で Windows がペアリングしたヘッドホンは、そのペアリングを引き継げます。

- ウィザードの **Windows のペアリングを取り込む** で一覧が表示されます。取り込んだデバイスは、ペアリングモードにしなくても接続できます。
- **このまま追加** を押すと、そのデバイスを新しいデバイスとしてペアリングし直します。

そのほかの機能は[使い方](usage)をご覧ください。

---

## ファームウェア（Realtek アダプター） {#firmware}

Realtek ベースのアダプター（TP-Link UB500 など）には Realtek のファームウェアが必要です。CSR のアダプターには不要です。ほかのチップについては[推奨アダプター](#adapters)を参照してください。

{: .note }
ファームウェアがなくても、Realtek のアダプターは開けて一見正常に見えますが、接続や配信に失敗します。読み込んだファームウェアはアダプターの電源が切れるまで残るため、ファイルを削除しても、再起動するかアダプターを挿し直すまでは変わりません。

### アプリでの案内（ガイド付きダウンロード） {#in-the-app-guided-download}

**アダプター** 画面とウィザードに、ファームウェアの状態が表示されます。**ファームウェアが見つかりません** のときは、足りないファイルの名前も表示されます。**Realtek のファイルは不要** は、チップが **Realtek 以外** に設定されているという意味です。

**ファームウェアをダウンロード** を押すと、linux-firmware（kernel.org）からファイルをダウンロードし、内容を確認してファームウェアフォルダーに保存します。ファイルは BlueCaster には含まれておらず、ボタンを押したときにだけダウンロードされます。

### 手動ダウンロード {#manual-download}

1. **ダウンロードページを開く** で [linux-firmware/rtl_bt](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/rtl_bt) を開きます。チップ用のファームウェアと config の `.bin` ファイルをダウンロードします（例: `rtl8761bu_fw.bin` と `rtl8761bu_config.bin`）。
2. **ファームウェアフォルダーを開く** で `%APPDATA%\BlueCaster\firmware` を開き、両方のファイルを置きます。

{: .note }
これらのファイルは、linux-firmware プロジェクトで配布されている Realtek 独自のバイナリです。再配布の条件は [WHENCE](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/WHENCE) を参照してください。

### Realtek の Windows ドライバーがある RTL8761B {#rtl8761b-with-realteks-windows-driver}

Realtek の Windows ドライバーがインストールされていれば、RTL8761B のアダプター（TP-Link UB500 など）はダウンロード不要です。BlueCaster はドライバーのファームウェアを使います。

ファームウェアフォルダーのファイルを読み込むには、アダプターのファームウェア欄で **カスタムファームウェアを使う** を選びます。**ドライバーのファームウェアを使う** で元に戻せます。

### ほかのメーカー {#other-vendors}

ほかのメーカーのアダプターには、ファームウェアの入手元がタグで表示されます。

| タグ | メーカー | 備考 |
|:--|:--|:--|
| **MediaTek のドライバーから** | MediaTek | メーカーの Windows ドライバーはアンインストールしない |
| **Qualcomm のドライバーから** | Qualcomm | メーカーの Windows ドライバーはアンインストールしない |
| **Wi-Fi ドライバーから** | Marvell | Wi-Fi はオンのままにする |
| **ファームウェアフォルダーから** | Intel | [Intel の詳細](#intel-details)を参照 |
| **任意** | Broadcom | [Broadcom の詳細](#broadcom-details)を参照 |
| **不要** | CSR、Barrot、Actions、Realtek RTL8761C | |

読み込んだあと、タグは **読み込み済み** か **読み込めませんでした** に変わります。

### Bluetooth チップの設定 {#bluetooth-chip-setting}

**アダプター** 画面の **Bluetooth チップ** の一覧で、BlueCaster が Realtek のファームウェアを書き込むかどうかを決めます。

| 選択肢 | 意味 |
|:-------|:-----|
| **自動**（既定） | 既知の Realtek アダプターにはそのチップを選ぶ。ほかのアダプターには Realtek のファームウェアを書き込まない |
| **Realtek 以外** | Realtek のファームウェアを書き込まない |
| **RTL8761BU**、**RTL8822CU** など | 自動で認識できない Realtek のアダプター（OEM 製品など）に使う |
| **Custom** | チップ本来のファイルの代わりに、ファームウェアフォルダーの `custom_fw.bin` と `custom_config.bin` を書き込む。自動で認識できる Realtek のアダプターでのみ使える |

{: .warning }
Realtek 以外のアダプターに Realtek のチップや **Custom** を選ばないでください。アダプターが起動しなくなることがあります。

---

## 推奨アダプター {#adapters}

LDAC のような高ビットレートには、Bluetooth 5.0 以上の USB アダプターが適しています。ユーザーが試したアダプターとヘッドホンは[検証済みの機器](hardware)に載っています。

| チップセット | 製品例 | ファームウェア | 備考 |
|:-------------|:-------|:---------------|:-----|
| Realtek | TP-Link UB500、RTL8761BU | Realtek のドライバーから、または[ダウンロード](#firmware) | 最も検証済み |
| Realtek | RTL8852BD（`0BDA:B853`）、RTL8852BT | Realtek の Windows ドライバーから、またはログに示されたファイル | 実機では未検証 |
| Realtek | RTL8922A（`0BDA:D922`） | Realtek の Windows ドライバーから、またはログに示されたファイル | LE Audio も含めて動作 |
| Realtek | RTL8761C ドングル（ASUS USB-BT540、USB-BT600、Edimax `7392:F611`） | 不要 | 挿すだけで動作 |
| Realtek | RTL8922D | – | 未対応（[対応の追加に協力する](chip-support)） |
| CSR | CSR8510 ドングル | 不要 | 挿すだけで動作 |
| Barrot | Bluetooth 5.3 / 5.4 / 6.0 ドングル（`33FA:0001`、`33FA:0010`、`33FA:0012`） | 不要 | ユーザーからの報告は今のところ 2 件 |
| Barrot | Bluetooth 6.0 ドングル（`33FA:0013`、`33FA:0014`） | 不要 | 実機では未検証 |
| Marvell | Microsoft Surface Pro / Surface Book（88W8897） | Wi-Fi ドライバーから。Wi-Fi はオンのままにする | 実機では未検証 |
| Actions | ATS2851 ドングル（`10D7:B012`） | 不要 | 実機では未検証 |
| Broadcom | ASUS BT400 (BCM20702)、そのほかの BCM20702 / BCM20703 / BCM43142 | パッチは任意（[詳細](#broadcom-details)） | パッチなしでも動作 |
| Intel | 7260 / 3160 / 7265 / 3165 / 3168 / 8260 / 8265 / 9260 / 9560 / AX200 / AX201 / AX210 / AX211 | `ibt-*.sfi` と `ibt-*.ddc`（[詳細](#intel-details)） | Intel のドライバーからの読み込みは実機では未検証 |
| MediaTek | MT7925、MT7927、MT7922、MT7921、MT7920、MT7902（AMD RZ717、RZ738、RZ616、RZ608） | MediaTek のドライバーの `BT_RAM_CODE_MT*_hdr.bin`、または linux-firmware の `mediatek/` | MT7927、MT7920、MT7902 は実機では未検証 |
| MediaTek | MT7663 | MediaTek のドライバーのパッチファイル、またはログに示されたファイル | 実機では未検証 |
| Qualcomm | WCN785x（FastConnect 7800） | Qualcomm のドライバーから、または linux-firmware の `qca/` | マイクも含めて動作（報告は 1 件） |
| Qualcomm | QCA61x4、QCA9377、WCN6855（FastConnect 6900） | Qualcomm のドライバーから、または linux-firmware の `qca/` | 実機では未検証 |
| Qualcomm Atheros | AR3012 などの AR30xx（古いノート PC） | Qualcomm Atheros のドライバーから、またはログに示されたファイル | 実機では未検証 |
| MediaTek、Qualcomm | MT7935、MT7630、MT7650、QCA6290 | – | 未対応（[対応の追加に協力する](chip-support)） |

linux-firmware から入手したファイルや、ログに示されたファイルは、ファームウェアフォルダーに置いてください。

### 複数のアダプターから選ぶ {#choosing-between-several-adapters}

**セットアップウィザード** で複数のアダプターから 1 つを選んだ場合、BlueCaster はそのアダプターを使います。選んでいない場合は、WinUSB を割り当てたアダプターのうち最初に見つけたものを使います。別のアダプターを使うには、**アダプター** 画面でそのアダプターのカードにある **このアダプターを使う** を押します。

### Broadcom の詳細 {#broadcom-details}

- Broadcom の Windows ドライバーが入っていれば、BlueCaster がそのパッチを書き込みます。ファームウェアフォルダーに PatchRAM の `.hcd` があれば、そちらを優先します。
- パッチの書き込みに失敗したときは、アダプターを挿し直すよう BlueCaster が案内し、以後はパッチを書き込みません。
- ドライバーのパッチは、実機ではまだ検証していません。

### Intel の詳細 {#intel-details}

- コールドブートの後は、ログに示された `ibt-*.sfi` と `ibt-*.ddc` が必要です。
- Intel の Windows ドライバーが入っていれば、BlueCaster がそこからファイルを読み込みます。入っていなければ、linux-firmware の `intel/` にあるファイルをファームウェアフォルダーに置いてください。
- 7260 / 3160 / 7265 / 3165 / 3168 はファイルが不要です。

---

## Linux（実験的） {#linux}

Linux 版のリリースはまだありませんが、BlueCaster を[ソースからビルド](building#linux)できます。Linux では、実機の USB アダプターでの動作も、実際のデスクトップでのウィンドウの動作もまだ確認していません。このガイドでは、BlueCaster のコマンドラインプログラム `bluecaster-core` を使います。

Linux では、ドライバーをインストールする必要はありません。BlueCaster がアダプターを使う方法は 2 つあり、どちらを使うかは自動で選ばれます。

| | システムのドライバーを使う | 直接使う |
|:--|:--|:--|
| アダプター | Linux が対応するすべての Bluetooth アダプター（内蔵のものを含む） | 一部の USB アダプターのみ |
| ヘッドセットマイク | 非対応 | 対応（実機では未確認） |
| 準備 | 小さなヘルパープログラムをインストール | udev ルールをインストール |
| 常にこの方法を使うオプション | `--adapter-way system` | `--adapter-way direct` |

まずは、最も多くのアダプターで動作する、システムのドライバーを使う方法を試してください。両方を準備した場合、BlueCaster はアダプターのチップに応じて方法を選びます。

- **ファームウェアが不要なチップ:** アダプターを直接使います。
- **ファームウェアが必要なチップ:** ファームウェアを読み込み済みの、システムのドライバーを使います。このようなアダプターでヘッドセットマイクを使うには、**アダプター > アダプターへのアクセス** を **直接** にするか、`--adapter-way direct` を付けてください。

どちらの方法でも、実機のアダプターでの LE Audio の動作はまだ確認していません。

{: .warning }
BlueCaster がアダプターを使っている間、システムの Bluetooth はそのアダプターを使えません。そのアダプターで接続しているキーボードやマウスなどのデバイスは切断されます。

### Debian パッケージをインストールする {#linux-package}

Debian と Ubuntu では、2 つのパッケージで BlueCaster をインストールし、両方の方法をまとめて準備できます。この場合、この後の手動の手順は不要です。

- **`bluecaster`:** BlueCaster のウィンドウです。
- **`bluecaster-core`:** 音声を再生するプログラムです。アダプターの準備もこのパッケージが行います。ウィンドウを使うには、このパッケージが必要です。

ダウンロードできるパッケージはまだありませんが、次の手順でビルドできます。

1. [ビルドに必要なもの](building#linux)と cargo-about をインストールします。

   ```bash
   cargo install cargo-about --locked
   ```

2. BlueCaster をビルドしてから、パッケージをビルドします。

   ```bash
   cargo build --release --locked -p bluecaster-core-exe -p bluecaster-hci-open
   cargo build --release --locked -p bluecaster-ui
   sh packaging/linux/build-deb.sh
   ```

3. パッケージをインストールします。

   ```bash
   sudo apt install ./target/dist/bluecaster_*.deb ./target/dist/bluecaster-core_*.deb
   ```

4. アダプターをすでに接続していた場合は、抜いて挿し直します。

これで、アプリのメニューから BlueCaster を開けます。コマンドラインで使う場合は、どのフォルダーからでも `bluecaster-core` を実行できます。

- **デスクトップのない環境:** `bluecaster-core` パッケージだけをインストールします。BlueCaster は、バックグラウンドかコマンドラインで動作します。
- **更新:** 新しいパッケージをビルドしてインストールします。その後にスクリプトを実行する必要はありません。
- **アンインストール:** `sudo apt remove bluecaster bluecaster-core` を実行します。設定とペアリングは残ります。
- **以前に手動で準備した場合:** `sudo rm -rf /usr/local/libexec/bluecaster /etc/udev/rules.d/60-bluecaster.rules` で古いファイルを削除してください。

### サインイン時に BlueCaster を起動する {#linux-autostart}

パッケージをインストールした場合は、サインインしたときから BlueCaster をバックグラウンドで実行できます。次のいずれかの方法を選んでください。

- **BlueCaster のウィンドウを使う:** **設定 > 全般 > ログイン時に起動** をオンにします。**トレイに最小化して起動** もオンにすると、トレイアイコンだけが表示されます。システムトレイのないデスクトップでは、代わりにウィンドウが開きます。

- **systemd を使う:** クラッシュしたときも、BlueCaster が自動的に再起動します。

  ```bash
  systemctl --user enable --now bluecaster.service
  ```

  オフにするには、`systemctl --user disable --now bluecaster.service` を実行します。

- **デスクトップの自動起動を使う:** ウィンドウをインストールしておらず、システムに systemd もない場合は、この方法を使ってください。

  ```bash
  mkdir -p ~/.config/autostart
  cp /usr/share/doc/bluecaster-core/examples/BlueCaster.desktop ~/.config/autostart/
  ```

  オフにするには、このフォルダーから `BlueCaster.desktop` を削除します。

BlueCaster がバックグラウンドで動作している間は、ほかのプログラムから[ソケット](integration#socket)を通して BlueCaster を操作できます。BlueCaster を終了するには、`bluecaster-core --quit` を実行します。

### システムのドライバーを使う {#linux-system-driver}

1. BlueCaster とヘルパーをビルドします。

   ```bash
   cargo build --release -p bluecaster-core-exe -p bluecaster-hci-open
   ```

2. ヘルパーをインストールします。スクリプトには `setcap` が必要です（パッケージは Debian と Ubuntu では `libcap2-bin`、Fedora では `libcap`）。

   ```bash
   sudo sh packaging/linux/install-helper.sh
   ```

3. ヘッドホンの Bluetooth アドレスを指定して、BlueCaster を起動します。

   ```bash
   target/release/bluecaster-core --cli -d XX:XX:XX:XX:XX:XX
   ```

   udev ルールもインストールしていて、アダプターのチップにファームウェアが不要な場合は、`--adapter-way system` を付けてください。

   ヘッドホンがシステムの Bluetooth 設定でペアリング済みなら、`-d` を省略できます。その場合、BlueCaster はペアリング済みの最初のオーディオデバイスに接続します。`target/release/bluecaster-core -l` で、ペアリング済みのデバイスとアドレスの一覧を確認できます。BlueCaster とのペアリングは別に必要なので、初回はヘッドホンをペアリングモードにしてください。

- **権限:** ヘルパーが BlueCaster の代わりにアダプターを開くので、BlueCaster は `sudo` なしで実行できます。ヘルパーは、このコンピューターのすべてのユーザーが使えます。
- **更新:** BlueCaster を更新したら、インストールスクリプトをもう一度実行してください。
- **アダプターが使用中:** アダプターが使用中だと BlueCaster が表示したときは、システムの設定で Bluetooth をオフにして、もう一度試してください。
- **Bluetooth がオフ:** Bluetooth がオフだと BlueCaster が表示したときは、機内モードをオフにするか、システムの設定で Bluetooth をオンにして、もう一度試してください。
- **アダプターをシステムに戻す:** BlueCaster を終了します。Bluetooth がオフのままなら、システムの設定で Bluetooth をオンにしてください。

### アダプターを直接使う {#linux-direct}

1. ソースのフォルダーにある udev ルールをインストールします。

   ```bash
   sudo cp packaging/linux/60-bluecaster.rules /etc/udev/rules.d/
   sudo udevadm control --reload
   ```

2. アダプターを抜いて、挿し直します。

- **アダプターをシステムに戻す:** BlueCaster を終了します。それでもシステムの Bluetooth がアダプターを使えないときは、アダプターを抜いて挿し直してください。
- **ファームウェア:** BlueCaster は、まず自身のファームウェアフォルダーを探し、次に `/lib/firmware` を探します。`/lib/firmware` にある圧縮ファイル（`.zst`、`.xz`）も使えます。
- **Realtek アダプター:** TP-Link UB500 などのアダプター向けのファームウェアローダーは新しく、実機ではまだ検証していません。[Linux での Realtek チップ](chip-support#realtek-chips-on-linux)を参照してください。

### アダプターを選ぶ {#linux-choose-adapter}

コンピューターに複数のアダプターがある場合は、`-u` で選びます。アダプターの使い方を選ぶには、`--adapter-way` を付けるか、ウィンドウで **アダプター > アダプターへのアクセス** を変更します。どちらのコマンドラインオプションも、`--cli` のときと、BlueCaster を[バックグラウンドで動かす](integration#socket)ときに使えます。

| オプション | 動作 |
|:--|:--|
| `-u 0bda:8771` | このベンダー ID とプロダクト ID の USB アダプターを使う |
| `-u hci0` | システムが `hci0` と呼ぶアダプターを使う。名前は `ls /sys/class/bluetooth` で確認できる |
| `--adapter-way auto` | アダプターの使い方を自動で選ぶ（既定） |
| `--adapter-way direct` | 常にアダプターを直接使う |
| `--adapter-way system` | 常にシステムのドライバーを使う |

アダプターを抜いたときは、同じ USB ポートに挿し直してください。`hci` の名前が変わっていても、BlueCaster はそのアダプターを見つけます。

### 送る音声を選ぶ {#linux-sound}

音声を取り込むには、[PipeWire](https://pipewire.org) とセッションマネージャーの WirePlumber が必要です。Ubuntu、Fedora、Debian（GNOME）の現在のデスクトップ版は、既定で PipeWire を使います。PulseAudio を使っているシステムでは、先に PipeWire へ切り替えてください。

| オプション | 送る音声 | スピーカー |
|:-----------|:---------|:-----------|
| なし | 既定の出力デバイスの音声 | 鳴り続ける |
| `-m virtual` | アプリが出力デバイス **BlueCaster** で再生するすべての音声 | 鳴らない |
| `-m virtual --audio-device <name>` | 指定した PipeWire ノード名の出力デバイスの音声 | 鳴らない（スピーカー自身のデバイスを選んだ場合を除く） |
| `-m app --app <name>` | 1 つのアプリの音声（例: `firefox`） | 鳴り続ける |

- **音声をヘッドホンだけで聞くには**、`-m virtual` を使います。BlueCaster は **BlueCaster** という名前の出力デバイスを追加し、配信中はそのデバイスを既定にします。配信が終わると、元の既定の出力デバイスに戻します。
- **オプションなし**の場合は、スピーカーも鳴り続けます。スピーカーをミュートしても、ヘッドホンは鳴り続けます。
- 配信中に既定の出力デバイスを変更すると、BlueCaster は新しいデバイスに切り替えます。
- **音量:** BlueCaster が[バックグラウンドで動作している](integration#socket)ときは、スピーカーの音量スライダーでヘッドホンの音量も変わり、ヘッドホンの音量ボタンを押すとスライダーも動きます。配信が終わると、スピーカーは元の音量に戻ります。`--cli` では、2 つの音量は連動しません。
- **`-m virtual` での音量:** 出力デバイス **BlueCaster** の音量スライダーで、ヘッドホンに送る音声のレベルが変わります。ヘッドホン自体の音量は変わりません。
- **1 つのアプリの音声だけを送る:** `<name>` には、`firefox` のようなアプリのプログラムファイル名を指定します。アプリがまだ起動していない場合は、起動するまで待ちます。
- **パソコンの負荷が高いときに音が途切れる場合**は、BlueCaster のログで `normal priority` を検索してください。見つかった場合は、`rtkit` パッケージをインストールして BlueCaster を再起動します。

### ヘッドホンのマイクを使う {#linux-microphone}

ヘッドホンのマイクを使うには、BlueCaster が[アダプターを直接使える](#linux-direct)必要があります。

ヘッドホンの接続中は、システムに **BlueCaster Microphone** という名前の入力デバイスが表示されます。アプリまたはシステムのサウンド設定で、このデバイスをマイクとして選んでください。アプリが録音を始めるとヘッドホンのマイクがオンになり、録音が終わるとオフに戻ります。仮想ケーブルは不要です。

BlueCaster のウィンドウでは、新しいヘッドホンは最初からこの設定になっています。コマンドラインでは `--headset-mic auto` を付けて実行します。

```bash
target/release/bluecaster-core --cli -d XX:XX:XX:XX:XX:XX --headset-mic auto
```

| オプション | マイクの音声の送り先 |
|:-------|:------|
| なし | 入力デバイス **BlueCaster Microphone** |
| `--mic-output <name>` | 指定した名前の出力デバイス |
| `--mic-output <file>.wav` | WAV ファイル |

- ヘッドホンの接続中ずっとマイクをオンにしておくには、`auto` を付けずに `--headset-mic` を使います。
- Linux でのマイクの動作は、実際のヘッドホンではまだ確認していません。

### キーリングのロック解除 {#linux-keyring}

BlueCaster は、保存したペアリング情報を暗号化します。暗号化に使う鍵は、GNOME Keyring や KWallet など、デスクトップのキーリングに保存されます。

- **キーリングのロック解除を求められたら**、キーリングのパスワードを入力してください。多くの場合、ログインに使うパスワードと同じです。
- **1 分以内にロックを解除しないと**、保存済みのペアリング情報を読み込めず、新しいペアリングも保存できません。ロック解除の画面をもう一度表示するには、BlueCaster を再起動してください。
- **キーリングのないシステムでは**、ペアリング情報は暗号化されずに `~/.config/bluecaster/pairing` に保存されます。このファイルを読めるのは、自分のユーザーアカウントだけです。

### メディアボタン、通知、スリープ {#linux-desktop}

- **メディアボタン:** ヘッドホンの再生、一時停止、停止、曲送り/曲戻しボタンで、再生中のメディアプレーヤー（なければ最後に使ったプレーヤー）を操作できます。プレーヤーがデスクトップのメディアコントロールに対応している必要があります。
- **曲の情報:** LE Audio のヘッドホンは、再生中の曲のタイトル、長さ、再生位置も取得できます。
- **通知:** BlueCaster が[バックグラウンドで動作している](integration#socket)ときは、ヘッドホンが接続されたときと、ヘッドホンのバッテリーが少なくなったときに、デスクトップに通知が表示されます。
- **スリープ:** コンピューターがスリープから復帰すると、BlueCaster はヘッドホンに再接続します。systemd または elogind が必要です。
- **システムトレイ:** デスクトップにシステムトレイがある場合は、BlueCaster のアイコンが表示されます。アイコンのメニューから、デバイスの接続や切断、BlueCaster の終了ができます。GNOME でトレイアイコンを表示するには、拡張機能が必要です。

これらの機能は、実際のヘッドホンやデスクトップではまだ検証していません。

## macOS（実験的） {#macos}

macOS 版の BlueCaster は新しく、実機の Bluetooth アダプターやヘッドホンでの動作をまだ確認していません。macOS 版のリリースはまだありませんが、アプリを[ソースからビルド](building#macos)できます。

必要なものは次のとおりです。

- **macOS 14.6 以降**
- **BlueCaster 用の USB Bluetooth アダプター**

macOS では、ドライバーをインストールする必要はありません。

### BlueCaster を初めて開くとき {#macos-first-start}

BlueCaster は Apple の証明書で署名されていないため、テスト版などをダウンロードした場合、macOS が起動をブロックします。次の手順で許可してください。

1. `.dmg` ファイルを開き、BlueCaster を**アプリケーション**フォルダーにドラッグします。
2. BlueCaster を開き、macOS のメッセージを閉じます。
3. **システム設定 > プライバシーとセキュリティ**を開き、**このまま開く**をクリックします。

macOS 14 では、Control キーを押しながらアプリをクリックし、**開く**を選ぶ方法も使えます。

### アクセスの許可 {#macos-permissions}

macOS から、次の許可を求められることがあります。

| 許可 | BlueCaster での用途 |
|:--|:--|
| システムオーディオ録音 | Mac の音声をヘッドホンに送る |
| マイク | マイクなどのオーディオ入力の音声を送る |
| ローカルネットワーク | ネットワーク上のほかのコンピューターと音声を共有する |
| キーチェーン | 保存したペアリング情報を保護する |
| 通知 | デバイスの接続やバッテリー残量の低下を知らせる |

- **ヘッドホンから音が出ない場合**は、**システム設定 > プライバシーとセキュリティ**で、BlueCaster にシステムオーディオの録音が許可されているか確認してください。
- **更新後**は、キーチェーンへのアクセスをもう一度求められます。**常に許可**をクリックしてください。システムオーディオとマイクの許可も、もう一度求められることがあります。

### ヘッドホンのマイクを使う {#macos-microphone}

BlueCaster は、macOS に独自のマイクを追加できません。アプリでヘッドホンのマイクを使うには、VB-CABLE など、出力と入力の両方を備えた仮想オーディオデバイスが必要です。

1. 仮想オーディオデバイスをインストールします。
2. BlueCaster で**オーディオデバイス**を開き、ヘッドホンを選びます。
3. **入力ソース**で**自動**を選んでから、一覧で仮想オーディオデバイスを選びます。
4. アプリのマイクとして、同じ仮想オーディオデバイスを選びます。

- アプリが録音を始めるとヘッドホンのマイクがオンになり、録音が終わるとオフに戻ります。
- ヘッドホンの接続中は、仮想オーディオデバイスが Mac のデフォルトの入力になります。接続を解除すると、元の入力に戻ります。
- 同じ仮想オーディオデバイスを、Mac のサウンド出力や BlueCaster の**出力ソース**に選ばないでください。再生中の音声までアプリに録音されることがあります。
- Mac の音声をヘッドホンで聴くだけなら、仮想オーディオデバイスは不要です。
- ヘッドホンのマイクは、Mac での動作をまだ確認していません。

### アダプターが使用中の場合 {#macos-adapter}

USB Bluetooth アダプターを接続すると、macOS がそのアダプターを自身の Bluetooth に使うことがあります。その場合、BlueCaster にアダプターが使用中であると表示されます。**システム設定 > Bluetooth** で Bluetooth をオフにしてから、もう一度お試しください。

{: .warning }
Bluetooth をオフにすると、キーボードやマウスを含むすべての Bluetooth デバイスが Mac から切断されます。

### Windows 版との違い {#macos-differences}

- **メニューバー:** トレイアイコンの代わりに、メニューバーにアイコンが表示されます。メニューには、接続の状態とバッテリー残量が表示されます。メニューから、デバイスの接続や切断、ノイズコントロールの切り替えもできます。BlueCaster を開いたり、終了したりすることもできます。
- **ウィンドウを閉じたとき:** 音声は途切れず、BlueCaster は Dock に残ります。BlueCaster を終了するには、**BlueCaster を終了**を選ぶか、Cmd+Q を押します。
- **更新:** 新しいバージョンの通知は表示されますが、BlueCaster からインストールすることはできません。リリースページから新しいバージョンをダウンロードしてください。macOS 版がない場合は、[ビルド](building#macos)してください。最後に、古いアプリと置き換えます。
- **ヘッドホンのボタン:** ヘッドホンの再生/一時停止ボタンと曲送り/曲戻しボタンで再生を操作するには、開発者モードで **開発者 > 機能 > オーディオデバイスのボタンで再生を操作** をオンにします。Mac での動作はまだ確認していません。
