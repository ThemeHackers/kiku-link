---
title: アーキテクチャ
layout: default
parent: ホーム
nav_order: 4
---

# アーキテクチャ
{: .no_toc }

## 目次
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## 概要 {#overview}

BlueCaster は、Windows で高音質の Bluetooth コーデックを使えるようにします。既定では Windows に付属の WinUSB ドライバーを使うので、カーネルドライバーを別途インストールする必要はありません。

- **コーデック**: LHDC V5、LDAC、aptX Adaptive、aptX HD、aptX Low Latency、aptX、Opus、AAC、SBC XQ、SBC。LE Audio の LC3 にも対応しています。
- **Windows 標準の Bluetooth スタック**: A2DP で対応するのは、SBC、クラシック aptX、AAC（Windows 11 のみ）だけです。BlueCaster がそれ以外のコーデックを追加します。
- **トランスポート**: 既定では **BTstack + WinUSB**。この場合、BlueCaster のコードはすべてユーザーモードで動作するので、ドライバー署名は不要です。
  - BlueCaster 独自のアダプター用カーネルドライバーを、開発者モードの実験的なオプションとして開発中です。このドライバーは WinUSB の代わりに使います。詳しくは[開発者向けノート](../driver-method-dev)をご覧ください。
- **言語**: BlueCaster は、バージョン 2.0 から Rust で書かれています。
  - 置き換えられない C ライブラリ（BTstack と各コーデックのエンコーダー）はソースからビルドし、小さな FFI クレートを通して呼び出します。
  - それ以外は、SBC エンコーダーも含めてすべて Rust です。

## プロセス {#processes}

BlueCaster は、最大 3 つのプログラムで構成されます。

| プログラム | 動いている間 | 役割 |
|:--------|:-----|:-----|
| `bluecaster-core.exe` | BlueCaster の実行中（ウィンドウ、スタートメニュー、**Windows 起動時に開始** から起動） | Bluetooth、音声の取り込みとエンコード、プロファイルと設定、トレイのアイコンとそのメニュー、IPC サーバー。`--cli` を付けると、同じコアをコンソールで動かします |
| `bluecaster.exe` | ウィンドウを開いている間だけ（最後のウィンドウを閉じてから 3 分で終了） | メインウィンドウとトレイのフライアウト（Rust、GPUI）。独自の状態は持ちません |
| `bluecaster-driver.exe` | ドライバーの変更やキーの取り込みのときだけ、管理者権限（UAC）で短時間 | アダプターへの WinUSB（または実験段階の BlueCaster 独自のドライバー）の割り当て、元のドライバーへの復元、または Windows の Bluetooth がそのアダプター用に保持しているリンクキーの読み取り（`windows-keys`）を行い、終了します。BlueCaster 独自の仮想オーディオドライバーのケーブルも管理します（[`audio-cable`](../virtual-audio-driver-dev#commands-of-bluecasters-helper)、実験的） |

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
    ui["bluecaster.exe:<br>ウィンドウと<br>トレイのフライアウト<br>（GPUI）"]
    src["Windows の音声:<br>システムループバック /<br>仮想デバイス / アプリ単位"]
    subgraph core["bluecaster-core.exe"]
        ctl["トレイのメニュー /<br>IPC サーバー / CLI (--cli)"] --> svc["コアサービス:<br>接続の状態機械、コーデック選択、<br>プロファイル、再接続"]
        svc --> cap["WASAPI キャプチャ"]
        cap -- PCM --> enc["エンコード経路"]
        enc --> bt["BTstack"]
    end
    ui <-->|"ユーザーごとの<br>名前付きパイプ"| ctl
    src --> cap
    bt -->|"WinUSB (nusb)"| usb["USB Bluetooth アダプター<br>（WinUSB ドライバー）"]
    usb -. Bluetooth .-> hp["ヘッドホン / スピーカー"]
    svc -->|UAC| drv["bluecaster-driver.exe（昇格）:<br>アダプターのドライバーの割り当て / 復元、<br>Windows のリンクキーの読み取り"]
    drv -->|SetupAPI| usb
```

- **コアは Windows サービスではありません。**
  - コアは、サインインしたユーザーの通常のプロセスとして動きます。WASAPI ループバックで取り込むのが、そのユーザーのセッションの音声だからです。
  - セッションごとの mutex でインスタンスを 1 つに制限しています。コアをもう一度起動すると、ウィンドウが開きます。
  - 例外は [BlueCaster サービス](integration#the-service-pipe)です。このサービスは、サインイン画面で Bluetooth のキーボードとマウスを使えるようにする、開発者モードの試作機能です。サービスがコアを動かし、ユーザーのセッションで動くセッションエージェントが音声の取り込みと再生を行います。
- **トレイはコアが管理します。**
  - トレイアイコンの右クリックメニュー（開く、デバイス、配信とアダプターの操作、終了）は、ウィンドウを起動せずにすぐ開きます。
  - 左クリックでは、設定に応じてフライアウトかメインウィンドウが開きます。
- **ウィンドウは状態を表示するだけです。**
  - ウィンドウは、コアの状態のスナップショットを受け取り、その後は変化だけを受け取ります。
  - ウィンドウを閉じても、ウィンドウがクラッシュしても、音は止まりません。
  - 閉じたウィンドウは非表示になるだけなので、トレイからすぐに開き直せます。
- **Linux と macOS では、Windows と異なる点があります。**
  - Linux では、デスクトップにシステムトレイがある場合だけ、コアがトレイアイコンを表示します。アイコンをクリックするとウィンドウが開きます。実際の Linux デスクトップでのアイコンとウィンドウの動作は、まだ確認していません。
  - Wayland では、ウィンドウを前面に表示できるかどうかをデスクトップが決めます。トレイアイコンをクリックすると、コアはデスクトップから受け取った許可（アクティベーショントークン）をウィンドウに渡します。デスクトップがトークンを発行しない場合、ウィンドウがほかのウィンドウの後ろに隠れたままになることがあります。
  - macOS では、トレイアイコンの代わりにメニューバーの項目があります。そこから BlueCaster を終了すると、コアも終了します。
  - macOS では、コアの通知の表示とショートカットキーの登録をウィンドウのプロセスが行います。どちらも macOS がアプリにしか認めていないためです。ログイン時の起動、通知、ショートカットキーは、まだ Mac でテストしていません。
  - `bluecaster-core` を `--cli` なしで起動すると、コアは動き続けます。ほかのプログラムは、ソケットを通してコアを操作します。
  - ソケットを使えるコアは 1 つだけです。2 つ目のコアを起動すると、BlueCaster がすでに実行中であることが表示されます。
  - `bluecaster-core --quit`、Ctrl+C、`SIGTERM` のいずれかで、コアはストリームを停止し、アダプターを解放して、ソケットを削除します。
- **コマンドラインも同じコアを使います。** `bluecaster-core.exe --cli` は、トレイと IPC なしでコアを動かします。エミュレーターテストもこのモードを使います。

## トランスポート: BTstack + WinUSB {#transport-btstack--winusb}

BlueCaster は Windows の Bluetooth スタックをまったく使わず、USB Bluetooth アダプターと直接通信します。

- **WinUSB**: Microsoft 署名済みの汎用 USB ドライバーです。
- **BTstack**: ソースが公開された Bluetooth スタック（非商用ライセンス）です。BTstack が、HCI、L2CAP、AVDTP、A2DP をユーザーモードで実装します。

**利点**:
- ドライバー署名のコストが不要
- テスト署名モードが不要
- Secure Boot の無効化が不要
- すべてのコードがユーザーモードで動作（デバッグが容易）

**トレードオフ**:
- 専用の USB Bluetooth アダプターが必要（Windows の内蔵 Bluetooth とは別）
- アダプターが WinUSB を使っている間、Windows 自身の Bluetooth はそのアダプターを使えない（[Windows との共有](../shared-radio-dev)を使う場合を除く。実験的、開発者モードのみ）
- デバイスは USB アダプターでの検索（GAP inquiry）で見つけるか、ユーザーがアドレスを手入力する

**動作の流れ**:
1. ユーザーが USB Bluetooth アダプターに WinUSB を割り当てる。アプリで（**アダプター > WinUSB ドライバーに置き換える**、[ドライバーの割り当て](#driver-assignment)を参照）、または Zadig で
2. `hci-transport` クレートが `nusb` を使い WinUSB 経由でアダプターを開いて、BTstack の HCI トランスポートとして接続する

```mermaid
sequenceDiagram
    participant App as BlueCaster (BTstack)
    participant Ad as USB アダプター
    participant Sink as ヘッドホン
    App->>Ad: WinUSB で開く、<br>HCI リセット / 初期化
    opt ファームウェアが必要なアダプター
        App->>Ad: ファームウェアのアップロード
    end
    App->>Sink: ACL 接続
    Note over App,Sink: 初回の接続は SSP Just Works<br>（リンクキーを保存）
    App->>Sink: L2CAP チャネル、PSM 0x0019<br>（AVDTP シグナリング）
    App->>Sink: AVDTP DISCOVER / GET_CAPABILITIES
    Sink-->>App: ストリームエンドポイントとコーデック
    App->>Sink: SET_CONFIGURATION<br>（選んだコーデック）、OPEN、START
    loop ストリーミング中
        App->>Sink: L2CAP 上の AVDTP メディアパケット
    end
```

### USB の復旧処理 {#usb-recovery-steps}

USB トランスポートには、v1 で実機のアダプターに必要だった復旧処理がそのまま入っています。これにより、次のセッションはアイドル状態のコントローラーから始められます。

- アダプターを開くときに、イベントと ACL のパイプをリセットする
- 失敗したイベントの読み取りを再試行する
- HCI コマンドにタイムアウトを設ける
- アダプターを閉じるときに HCI Reset を送る（ブートローダーのままのコントローラーを除く）

### USB 上の BlueCaster 独自のスタック {#bluecasters-own-stack-on-usb}

BlueCaster 独自のスタック（`bt-stack-host`）も、同じ USB トランスポートを使います。Windows 以外では、このスタックだけが使えます。Windows では、開発用に環境変数 `BLUECASTER_STACK=rust` でこのスタックを選べます。

- **Linux**: トランスポートは、usbfs を通してカーネルの Bluetooth ドライバーからアダプターを引き継ぎ、閉じるときにアダプターをそのドライバーへ返します。ヘッドセットマイクにはアイソクロナス転送を使います。この転送への対応は、BlueCaster に同梱の `nusb` に追加しています。
- **macOS**: トランスポートは IOKit を通じてアダプターにアクセスします。ヘッドセットマイクには、Linux と同じくアイソクロナス転送を使います。マイクはまだ実際のアダプターでテストしていません。
- **ファームウェア**: `bt-stack` は、コントローラーを設定する前に `bt-chips` のチップローダーを実行します。`realtek_common` は、ほとんどの Realtek チップ（RTL8761B など）に対応しています。ローダーのない Realtek チップは、`bt-stack` が拒否します。
- **パケットの順序**: イベントと ACL データは別々の USB エンドポイントから届くため、順序が入れ替わることがあります。`bt-engine` は、新しいリンクのデータを、そのリンクを知らせるイベントが届くまで保留します。
- **LE Audio**: `bt-stack-host` は、LE Audio、Auracast のブロードキャスト、補聴器（ASHA）の再生にも対応しています。LE Audio シンクも使えます。この部分は、まだエミュレーターでしか動かしていません。`bt-engine` は、バルクパイプで受信した ISO データをストリームのハンドルで見分けます。

### カーネルの Bluetooth ドライバーを通す BlueCaster 独自のスタック（Linux） {#bluecasters-own-stack-over-the-kernels-bluetooth-driver-linux}

この経路では、カーネルの Bluetooth ドライバーがアダプターを保持し、ファームウェアも読み込ませます。BlueCaster は、ユーザーチャネルモードの生の HCI ソケットで、コントローラーと HCI パケットをやり取りします。このモードでは、1 つのプログラムがコントローラーを占有します。

- **ヘルパー**: チャネルを開くには `CAP_NET_ADMIN` が必要です。このケーパビリティを持つのは `bluecaster-hci-open` だけです。コアは、ソケットペアの片方を標準入力として渡してヘルパーを起動します。ヘルパーはコントローラーをオフにし、チャネルを開き、ケーパビリティを手放し、ソケットをコアに渡して終了します。ヘルパーの引数とコアへの応答は、`hci-open-proto` が定義します。
- **ファームウェア**: `bt-stack` はチップローダーを実行しないため、Realtek チップも使えます。
- **パケット**: 読み取りも書き込みも、1 回でパケットを 1 つ丸ごと運びます。ソケットは、データが 1023 バイトを超える ACL パケットを拒否します。そのため、`bt-engine` はパケットをこの上限以内に収めます。
- **非対応**: 音声リンク。カーネルはパケットを受け付けますが、アダプターには送りません。
- **返却**: ソケットが閉じると、クラッシュの後でも、カーネルがコントローラーをオフの状態でシステムに返します。通常の終了では、BlueCaster が先にコントローラーをリセットします。クラッシュの後は、コントローラーが再びオンになるまで、接続中のヘッドホンは接続されたままです。

`bluecaster-emu-test` のテストグループ `hci-socket` は、カーネル内の仮想 USB アダプターでこの経路をテストします。グループ `usb` は、同じ仮想アダプターを使って usbfs 経由の音声リンクをテストします。

### 2 つの経路の選択（Linux） {#choosing-between-the-two-paths-linux}

`bluecaster-core` の `adapter_way` は、物理的なアダプターを 1 台につき 1 回だけ一覧に載せ、アダプターを開く方法を決めます。カーネルのコントローラーと USB デバイスは、インスタンス ID で対応付けます。USB 接続でない内蔵コントローラーでは、カーネルのドライバーしか使えません。

- **自動**: BlueCaster が USB デバイスにアクセスでき、チップにファームウェアが不要な場合は、アダプターを直接開きます。ファームウェアが必要なチップでは、ファームウェアを読み込み済みの、カーネルのドライバーを使います。BlueCaster 自身のローダーは、実機ではまだ確認していません。片方の経路しか使えない場合は、その経路を使います。
- **固定**: 設定 `adapter_way`（`direct` または `system`）またはオプション `--adapter-way` で、どちらかの経路に固定できます。`--hci-socket hci0` を指定すると、この選択を行わず、カーネルのドライバーを通して指定のコントローラーを開きます。
- **どちらの経路も使えない場合**: アダプターの一覧に理由が表示されます。ストリームの開始も、同じメッセージで失敗します。
- **挿し直し**: BlueCaster は、スタックが起動するたびに経路を選び直します。カーネルがコントローラーに別の番号を割り当てることがあるため、アダプターはインスタンス ID で記憶します。
- **ファームウェアのダウンロードの失敗**: BlueCaster は、経路を選ぶ前にファームウェアのファイルがあるかどうかを確認します。その後のダウンロードに失敗しても、もう一方の経路には切り替えません。

## クレート構成 {#crate-structure}

コードは 1 つの Cargo workspace（リポジトリ直下の `Cargo.toml`）です。

- **ライブラリ**: `crates/<layer>/<crate>`。層ごとに 1 つのフォルダーです。
- **プログラム**: `app/src/core`、`app/src/ui`、`app/src/driver`、`app/src/hci-open`。
- 取り込んだ `aptx-adaptive` クレートは `codec-aptx-adaptive` のパス依存で、workspace には含めていません。
- `unsafe` コードを含められるのは、`*-sys` クレート（`win-sys` を含む）と、`crates/vendored` にあるサードパーティのクレートだけです。この規則は CI が確認します。

音声は audio → codecs → processing → profiles → stack → transport の順に層を通ります。現在、`cargo tree` で次の決まりを確認できます。

- transport のクレートは、スタック（`btstack-sys`、`bt-host`）に依存しません。
- processing のクレートも、スタックに依存しません。
- `vendor-control` も、スタックに依存しません。接続中のデバイスとは `link-api` のトレイトを通してだけ通信します。このトレイトは、両方のスタックが実装しています。
- `bluecaster-core` も、動作中のスタックを `bt-api` を通してだけ呼び出します。スタックの起動時の構成は `bt-config` にあります。スタックを名指しするのは `stack.rs` だけで、Windows の `bt-host` か、BlueCaster 独自の `bt-stack-host` を選びます。キーファイルは `bt-store`、HCI キャプチャは `bt-hci` にあります。
- スタックはエンコーダーに依存せず、コーデックも知りません。スタックは、ストリームエンドポイントと各構成を、生のコーデック情報として `bt-api` 経由で受け取り、デバイスの能力も同じ形で上へ渡します。
- スタックは、OS を呼び出すクレートに直接にも間接にも依存しません。トランスポートは、起動時にコアが `bt-hci` の `TransportSource` トレイトとしてスタックに渡します。

実線の矢印は、クレートから、そのクレートが使うクレートへ向いています。

```mermaid
flowchart LR
    core["bluecaster-core"] --> api["bt-api / link-api<br>（トレイト）"]
    vendor["vendor-control"] --> api
    host["bt-host<br>（BTstack）"] -.->|"実装"| api
    own["bt-stack-host<br>（独自のスタック）"] -.->|"実装"| api
    own --> run["bt-stack"]
    run --> eng["bt-engine"] --> proto["bt-proto"]
    host --> mq["media-queue"]
    run --> mq
    pipe["pipeline"] --> mq
    host --> hci["bt-hci<br>（TransportSource）"]
    run --> hci
    usb["hci-transport"] -.->|"実装"| hci
```

ほかの依存関係は、まだこの順序に沿っていません。たとえば `auracast` は、`stack` の `bt-api` を使います。

OS を呼び出すコードは、その機能を受け持つ層に置きます。

- platform 層
- audio 層のデバイス用クレート（`audio-capture`、`audio-render`、`audio-devices`）
- 2 つのプロセスが音声用に共有するメモリを受け持つ `pcm-link`
- アダプターとの接続を受け持つ `hci-transport`
- キーボードとマウスの入力を Windows に渡す `input-helper`
- `app/src` のプログラムと、ウィンドウのプログラムの一部である `ui-host`

それ以外のクレートは、OS の機能が必要なとき、フックまたはトレイトを通して受け取ります。中身を用意するのは、その機能を受け持つクレートです。起動時に `bluecaster-core.exe` が `os-api` の実装をコアに渡し、コアはそれを使ってフックの多くを設定します（`os_hooks`）。

これらの決まりは `python tools/check_layers.py` で確認でき、CI でも実行されます。例外とその理由は、すべてこのスクリプトに書かれています。

| フォルダー | クレート | 役割 |
|:--|:--|:--|
| `crates/audio` | `audio-capture` | `wasapi` クレートによる WASAPI キャプチャ: システムループバック、仮想デバイス、アプリ単位（プロセスループバック）、BlueCaster 独自の仮想ケーブル。Linux では `pipewire` クレートによる PipeWire キャプチャ: 既定の出力デバイス、BlueCaster 独自の出力デバイス、アプリ単位。macOS では `cpal` クレートによる Core Audio キャプチャ: 出力デバイス、入力デバイス、アプリ単位。アプリの一覧、テストトーン、止まったソースの開き直し（`supervise`） |
| `crates/audio` | `audio-render` | 音声出力: ヘッドセットマイクと A2DP シンクツールの音楽を出力デバイスで再生（WASAPI、Core Audio または PipeWire）、Linux での BlueCaster 独自のマイクデバイス、WAV ファイル、2 台目の出力でのテスト信号 |
| `crates/audio` | `audio-devices` | システムのオーディオデバイス: デバイスの一覧、既定のデバイス、出力の音量、アプリごとの音量（音量ミキサー、Windows と Linux のみ） |
| `crates/audio` | `audio-driver-proto` | アプリと BlueCaster 独自の仮想オーディオドライバーの間のメッセージ |
| `crates/audio` | `pcm-link` | 2 つのプロセス間での PCM の受け渡し: 共有メモリ上のロックフリーのリングと、起床用のイベント |
| `crates/audio` | `resample` | オーディオ API がサンプルレートを変換しないシステムで、ストリーミング中の音声のサンプルレートを変換する。帯域制限付きで、オーディオコールバックの中でも安全に実行できる |
| `crates/audio` | `test-signal` | 測定用のテスト信号（トーン、スイープ、ノイズ、クリック）とその WAV ファイル |
| `crates/codecs` | `ldac-sys`、`openaptx-sys`、`fdkaac-sys`、`lhdcv5-sys`、`opus-sys`、`ssc-sys`、`lc3-sys` | C のエンコーダーをビルドして提供する。ライブラリごとに 1 クレートにして、それぞれのライセンスを分けておく |
| `crates/codecs` | `ldacdec-sys`、`lhdcv5-dec-sys` | A2DP シンクツールの LDAC と LHDC V5 のデコーダーをビルドして提供する |
| `crates/codecs` | `sbc-voice-sys` | BTstack に含まれるコーデックを、スタックとは別にビルドする: SBC デコーダー、mSBC のエンコーダーとデコーダー、CVSD のパケット損失補償 |
| `crates/codecs` | `a2dp-caps` | A2DP のコーデックとネゴシエーションの型（エンコーダーは含まない）: コーデック表（`CodecKind`）、SBC と AAC の Codec Information の形式、`Negotiate` トレイトとそれが読む `Offer`、構成の型、開発者向けの上書き設定 |
| `crates/codecs` | `codec-api` | エンコーダーの共通インターフェース: `Encoder` トレイトとその設定・エラーの型、記述子の `Codec` トレイト。特定のコーデック固有のものは含まない |
| `crates/codecs` | `codec-sbc`, `codec-aac`, `codec-aptx`, `codec-aptx-adaptive`, `codec-ldac`, `codec-lhdcv5`, `codec-opus`, `codec-ssc`, `codec-lc3`, `codec-g722` | コーデックファミリーごとのクレート: そのエンコーダー。A2DP のファミリーでは、自分の Codec Information を読むコード（常に含まれる）とコーデックの記述子（`Codec`）も持つ。SBC エンコーダーは Bluedroid 版の Rust 移植（SBC XQ と FastStream にも使用）、G.722 は Rust、その他のエンコーダーは安全なラッパー |
| `crates/codecs` | `codec` | レジストリ: 各コーデックのネゴシエーションと記述子を提供し（`codec::negotiation`、`codec::descriptor`）、エンコーダーを作成する。デバイスが提示する内容（`codec::caps::RemoteCaps`）を保持し、コーデックを選択する。コーデックファミリーごとの feature でエンコーダーを組み込む。オフにしても、そのコーデックはデバイスの提示内容で認識されるが、使われることはない |
| `crates/codecs` | `aptx-adaptive` | Rust の aptX Adaptive エンコーダー（AKS-Logic/aptx-adaptive-linux から取り込み、MIT） |
| `crates/codecs` | `le-game-codec` | ゲームモード: LE Audio ゲーミングドングルのゲーム用コーデック。エンコーダーとデコーダー |
| `crates/codecs` | `a2dp-sink` | A2DP シンクツールの受信側: ソースから届いたデータのパケットを解き、デコードする |
| `crates/processing` | `pipeline` | PCM のリング、形式変換、ダウンミックス、エンコード、メディアペイロード、送信ペース、ABR |
| `crates/processing` | `media-queue` | エンコードされた音声を、エンコードのスレッドからスタックへ渡す: メディアパケットのリングバッファー、LE Audio の SDU キュー、リンクの統計 |
| `crates/processing` | `le-stream` | エンコードのスレッドと LE Audio のコードが共有するもの: ストリームの構成（チャンネル、コーデック、タイミング）と、両者の間でエンコード済みの音声を渡すキュー |
| `crates/processing` | `multi-output` | 1 つのキャプチャを複数の出力へ送る: 出力どうしの同期を保つ遅延、左右の耳に 1 台ずつ使うペア、出力間でのビットレートの配分 |
| `crates/processing` | `chain-api` | 音声処理モジュールの共通インターフェース: 音声を各出力に分ける前の空間処理用トレイト、出力ごとの処理用トレイト、再生中に設定を変更する仕組み |
| `crates/processing` | `spatial-matrix` | マトリクスミキサー（開発者モード）。最初の空間処理モジュール: ソースの各チャンネルを出力ごとにミックスし、出力ごとの遅延、極性、イコライザー、クロスオーバーを適用 |
| `crates/processing` | `dsp`、`speaker-layout` | イコライザー、ノイズゲート、リミッター。各チャンネルのスピーカー配置とステレオへのダウンミックス |
| `crates/profiles` | `le-audio` | LE Audio: BTstack にも Windows にも依存しないロジック（Assigned Numbers、LTV、PACS / ASCS の PDU、プリセット、CSIP / VCP / MCP / CCP のモデル） |
| `crates/profiles` | `auracast` | Auracast のブロードキャスト: 構成と音量、2 台のアダプターを使った 5.1 の送信、受信機にブロードキャストの再生を指示するアシスタント |
| `crates/profiles` | `voice-link` | ヘッドセットマイクの音声: 上り方向のためのキャプチャのモノラル化、SCO ペイロード上の音声コーデック CVSD / mSBC / LC3-SWB。選んだ出力デバイスでのマイクの再生と、Linux でアプリに入力デバイスとして提供する処理は `audio-render` が担当 |
| `crates/profiles` | `lan-audio` | PC オーディオリンク: ローカルネットワーク経由で PC から別の PC へ PCM を送る。ペアリングと暗号化あり |
| `crates/profiles` | `hid-types`、`hid-input`、`hid-bridge`、`input-helper` | キーボードとマウス: HID レポートをキーとマウスのイベントにデコードする。ユーザーのセッションで動くヘルパープロセスが、それを Windows に渡す。`hid-types` は `bt-api` が使う入力の型。`hid-bridge` はゲームコントローラーとタッチパッドを USB デバイスとして Windows に表示する。 |
| `crates/profiles` | `link-api` | スタックの上のコードが、接続中のデバイスと通信するための API。RFCOMM、L2CAP、GATT、SDP それぞれのトレイトと、そのデータ型。`bt-api` にもすべて含まれる |
| `crates/profiles` | `vendor-control` | ヘッドホンメーカー独自の制御プロトコル（ノイズコントロール、イコライザー、マルチポイント、バッテリー、コーデックの設定）。RFCOMM、クラシック L2CAP、GATT を使う |
| `crates/stack` | `btstack-sys` | BTstack を `cc`（MSVC）でビルドし、手書きの FFI 宣言と安全なラッパー、`btstack_config.h` を持つ。BTstack を呼べるのはランループのスレッドだけで、`!Send` の `Stack` トークンでこれを強制する |
| `crates/stack` | `bt-host` | BTstack を専用スレッドで動かし、コマンドと型付きイベントで操作する: GAP、A2DP Source、AVRCP、SDP、パススルー用の RFCOMM チャネル（`rfcomm.*`）、デバイスの SDP サービス、AFH、`bt-chips` のチップのローダー、チップのプローブ、チップスクリプトの実行、LE Audio（`le/`） |
| `crates/stack` | `bt-config` | スタックの起動時に渡す設定（スタック本体は含まない）: `HostConfig`、アダプターの名前、AFH のチャネルポリシー、メディアのフラッシュタイムアウト |
| `crates/stack` | `bt-api` | スタックの上のコードが使う、スタックに依存しない API。役割ごとの呼び出し（A2DP ストリーム、音量とボタン、音声リンク、LE Audio、ブロードキャスト、補聴器、キーボードとマウス、ペアリング、デバイスの検索、RFCOMM、L2CAP、GATT、SDP）のトレイトと、そのデータ型。生のコーデック情報としての A2DP ストリームエンドポイント。トレイトは `bt-host`（`BtHost`）と `bt-stack-host`（`StackHost`）が実装する |
| `crates/stack` | `bt-store` | ペアリングのファイル: リンクキー、LE のボンディング情報、Windows から引き継いだ LE のキー、コーディネートセット、GATT キャッシュ、HID ディスクリプター。動作中はスタックが使い、スタックの停止中はコアが変更する |
| `crates/stack` | `bt-stack-host` | `bt-api` を実装する、BlueCaster 独自のスタックの窓口: 接続ポリシー、リンクキー、イベント、ログの行 |
| `crates/stack` | `bt-stack` | `bt-engine` を専用スレッドで動かし、トランスポート、HCI キャプチャ、タイマー、メディアキューをつなぐ。最初に `bt-chips` のチップローダーを実行する。チップのプローブとチップスクリプトも実行する |
| `crates/stack` | `bt-engine` | BlueCaster 独自のスタックの状態機械。I/O、スレッド、時計は持たない: HCI、ACL リンク、L2CAP、SDP、AVDTP ソースとシンク、AVRCP、RFCOMM、HFP、HID ホスト、LE（GATT クライアント、ペアリング、ISO ストリームを含む） |
| `crates/stack` | `bt-proto` | `bt-engine` のために Bluetooth のパケットを組み立て、解析する: HCI、L2CAP、SDP、AVDTP、AVRCP、RFCOMM、HFP、ATT、SMP、RTP。状態は持たない |
| `crates/transport` | `bt-hci` | スタックと HCI トランスポートの間の取り決め: パケット、USB のコントロール要求、スタックへ戻る経路。HCI キャプチャ（`.pklg`） |
| `crates/transport` | `hci-transport` | HCI over USB（"H2"。`nusb` を使用: WinUSB、macOS では IOKit、Linux では usbfs。または BlueCaster 独自の Windows ドライバーを使用）、仮想コントローラー（`tools/bluecaster-emu`）への H4 over TCP、Linux では `bluecaster-hci-open` が開く生のソケット上の HCI。アダプターをシステム自身の Bluetooth スタックと共有する機能もある（`shared`、実験的） |
| `crates/transport` | `bt-chips` | HCI の初期化前のコントローラーの準備: チップのローダー（`bringup`）、ファームウェアの検索、チップのプローブとチップスクリプト、チップの検出 |
| `crates/transport` | `hci-socket-sys` | カーネルの Bluetooth ドライバーからコントローラーを引き継ぐ Linux のシステムコール: ソケットを開く、コントローラーをオフにする、バインドする。`bluecaster-hci-open` とテスト用受信機の `bluecaster-sink` が使う |
| `crates/transport` | `hci-open-proto` | コアが `bluecaster-hci-open` に渡す引数と、ヘルパーの応答 |
| `crates/transport` | `driver-proto` | アプリと BlueCaster 独自の USB ドライバーの間でやり取りするメッセージ |
| `crates/transport` | `driver-logic` | BlueCaster 独自の USB ドライバーが Windows を呼び出さずに行う判断。ドライバーキットなしでテストできる。ドライバーだけが使う |
| `crates/transport` | `driver-info` | USB アダプターとそのドライバーについて Windows が持つ情報を表すデータ: デバイスの ID と状態、ドライバーパッケージの INF、Zadig などのツールが生成したパッケージ、インストール済みのドライバー。`win-sys` が読み取り、`bt-chips` とコアが使う |
| `crates/platform` | `win-sys` | Rust のライブラリがない Win32 API: MMCSS、既定のオーディオデバイス（IPolicyConfig）、WLAN API（AFH）、電源通知、Run キー、メディアキー、パイプの DACL、昇格、WinUSB ドライバーの割り当て（SetupAPI）、Windows 自身の Bluetooth（その無線、ペアリング済みのデバイス、リンクキー） |
| `crates/platform` | `mac-sys` | 安全な Rust のライブラリがない macOS の API: オーディオスレッドのスケジューリング、オーディオデバイスの接続方法と音量、既定のデバイス、デバイスの変更通知、共有クロック、スリープと復帰、電源、macOS のバージョン、プロセスの CPU 時間とスレッド、App Nap の無効化、Wi-Fi のチャンネル、メニューバーの項目、アクセントカラー、録音中のアプリ、アプリやデバイスが再生する音声を録音する Core Audio のタップ、アプリの通知、すべてのアプリで使えるショートカットキー、メディアキーの送信。ほかのシステムでは空 |
| `crates/platform` | `linux-sys` | 安全な Rust のライブラリがない Linux のサービス: オーディオスレッドの優先度を上げる（D-Bus 経由の RealtimeKit、またはカーネルの直接呼び出し）。スリープと復帰、システムとペアリング済みのデバイス、メディアプレーヤー、デスクトップ通知、トレイアイコン、Wi-Fi の周波数（NetworkManager から取得）は D-Bus で扱う。ほかのシステムでは空 |
| `crates/platform` | `os-api` | コアが OS から必要とする機能。役割ごとのトレイト（暗号化ファイル、USB アダプター、Windows 自身の Bluetooth、Wi-Fi、電源、システム情報、プロセス、入力、名前）とデータ型 |
| `crates/platform` | `os-host` | `os-api` のトレイトを実装する。Windows では `win-sys`、macOS では `mac-sys`、Linux では `linux-sys` とカーネル、D-Bus を使う |
| `crates/platform` | `ipc` | コアとウィンドウで共有するプロトコルの型（serde。TypeScript の型は `ts-rs` で生成）、メッセージのフレーム、Linux と macOS 用の Unix ドメインソケット |
| `crates/platform` | `service-trust` | BlueCaster サービスの状態を Windows に問い合わせ、パイプが本当にサービスのものかを確認する |
| `crates/platform` | `session-host` | セッションに結び付いた処理（デバイスの一覧、キャプチャ、再生）を、1 つの窓口 `SessionHost` の裏で動かす。コアのプロセス内か、名前付きパイプでつないだセッションエージェント（`--session-agent`）で動く |
| `crates/platform` | `extern-version` | `extern/` の各ライブラリが `extern/versions.txt` のコミットにあるかを、ビルド時に確認する |
| `crates/app` | `bluecaster-core`（ディレクトリ `core`） | 状態機械、再接続、スリープと復帰、プロファイル、設定と v1 からの移行、音量の連動、出力のミュート、更新チェック、Realtek のファームウェアのダウンロード、受信機テストのクライアント、統計 |
| `crates/app` | `ui-model` | ウィンドウ本体から切り離した、ウィンドウのロジック: ウィンドウから見たコアの状態、翻訳、表示の書式、各画面のルール。すべて通常の `cargo test` でテストできる |
| `crates/app` | `ui-host` | ウィンドウのプロセスの、UI 以外の処理: コアとの接続、アプリ内の更新（署名は `minisign-verify` で確認）、サービスのアドオン、多重起動の防止、ログ。Windows 以外では、サービスのアドオンはなく、更新は通知するだけでインストールしない |
| `crates/vendored` | `nusb`、`gpui-pre-windows`、`accesskit-windows` | BlueCaster が変更を加えたサードパーティのクレート。crates.io 版の代わりに使う |
| `app/src` | `bluecaster-core-exe`（`app/src/core`） | `bluecaster-core.exe`: コア、トレイ（`tao` のイベントループ上の `tray-icon`、Linux では D-Bus）、IPC サーバー、`--cli` |
| `app/src` | `bluecaster-ui`（`app/src/ui`） | `bluecaster.exe`: GPUI（`gpui-kit`）で作った画面、コントロール、テーマと、トレイのフライアウトのウィンドウ。macOS ではメニューバーの項目（`os/macos`）があり、フライアウトはない。システムごとに異なるコードは `os/windows` と `os/portable` にある |
| `app/src` | `bluecaster-driver`（`app/src/driver`） | `bluecaster-driver.exe`: 昇格ヘルパー。`audio-cable` コマンドは、オーディオドライバーのワークスペースにある `audio-cables` クレート（`drivers/bluecaster-audio/cables`）を使います |
| `app/src` | `bluecaster-hci-open`（`app/src/hci-open`） | コアのために、カーネルの Bluetooth ドライバーからコントローラーを引き継ぐ Linux 用ヘルパー。アダプターを共有するときは、仮想コントローラー用のカーネルのデバイスノードも開く |

## 音声の経路とスレッド {#audio-path-and-threads}

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    out["システムの音声出力<br>（ループバック / 仮想デバイス / アプリ単位）"]
    out --> cap["capture スレッド:<br>WASAPI、イベント駆動（通常 float32、44.1–96 kHz）"]
    cap -->|"ロックフリーのリング<br>（PCM）"| enc["encode スレッド:<br>形式変換、ダウンミックス、エンコーダー、<br>メディアペイロード + RTP ヘッダー、ABR"]
    enc -->|"ロックフリーのリング<br>（パケット）"| stack["bt-runloop スレッド: BTstack → AVDTP → L2CAP → HCI"]
    stack --> usb["hci-transport → WinUSB → USB Bluetooth アダプター → 無線"]
    usb -.-> hp["ヘッドホン / スピーカー"]
```

| スレッド | 優先度 | 仕事 |
|:-------|:---------|:-----|
| capture | MMCSS "Audio" | WASAPI を読む。無音の区間は無音で埋める |
| encode | MMCSS "Pro Audio" | エンコーダーの入力形式に変換し、エンコーダーのブロック単位でエンコードし（残りは次の回へ）、フレームをメディアペイロードに詰める。約 10 ms ずつ処理して、パケットを均等に送り出す |
| bt-runloop | -- | BTstack のランループ。L2CAP が送れる状態になるたびに、キューのパケットを送る。送信キュー（64 パケット）は、パケットを入れるたびに、100 ms（アダプターがパケットを破棄しない場合は 350 ms）待ったパケットを古い順に捨てる。フラッシュ可能（flushable）なのはメディアチャネルのパケットだけで、100 ms 以内に届けられなかったパケットはアダプターが破棄する |
| USB | -- | WinUSB の転送: 各 IN パイプ（イベント、ACL データ）で 3 本の読み取りを並行して待ち、書き込みはコマンド用と ACL データ用に 1 つずつ（同時に最大 8 本の転送） |
| core | 通常 | 状態機械、IPC（tokio。RFCOMM パススルーの接続ごとのキュー）、設定、統計（4 Hz）、更新チェック |

- **メモリの確保もロックもなし**: 配信が始まったあとの音声の経路では、メモリの確保もロックも行いません。
- **統計**: アトミックなカウンターで、コアが 1 秒に 4 回読み取ります。
- **BTstack へのアクセス**: BTstack はスレッドセーフではないので、ほかのスレッドはコマンドを送り、bt-runloop スレッドがそれを実行します。

### Linux でのスレッドの優先度 {#thread-priority-on-linux}

上の表は Windows での優先度です。Linux では、各オーディオスレッドが開始時に高い優先度を要求します。`linux-sys` は次の方法を順に試し、最初に成功したものを使います。

1. RealtimeKit によるリアルタイム優先度。RealtimeKit は、ほとんどのデスクトップ環境に含まれるシステムサービスです。SSH 経由ではなく、そのパソコンに直接ログインしているユーザーだけが利用できます。
2. 直接設定するリアルタイム優先度。root と、上限（`ulimit -r`）で許可されているユーザーが利用できます。
3. RealtimeKit による nice 値 -11。
4. 直接設定する同じ nice 値。ユーザーの上限（`ulimit -e`）で許可されている場合に使えます。

どの方法も失敗した場合、スレッドは通常の優先度のままです。同じ結果はログに一度だけ記録されます。

| スレッド | リアルタイム優先度 |
|:--------|:-------------------|
| エンコード、Bluetooth スタック、USB 転送、HCI ソケット | 20 |
| キャプチャ（無音の区間を埋めるだけ）、テストトーン、別の PC から受信した音声 | 15 |
| PC オーディオリンクのネットワークスレッド | なし（nice 値のみ） |

- **取り込んだ音声**は PipeWire のスレッドに届きます。このスレッドの優先度は PipeWire が設定します。
- **スレッドの暴走対策**: リアルタイムスレッドが CPU を 150 ms 休みなく使い続けると、`linux-sys` は BlueCaster のすべてのオーディオスレッドを通常の優先度に戻します。音声の再生は続き、システム全体の応答性も保たれます。

## コアと IPC {#core-and-ipc}

ウィンドウとコアは、ユーザーごとの名前付きパイプ `\\.\pipe\bluecaster-<user SID>` で通信します。パイプの DACL はそのユーザーだけを許可します。メッセージは、長さを先頭に付けた JSON フレームです。

Linux と macOS では、コアは同じメッセージを Unix ドメインソケットでやり取りします。このソケットを開けるのは、そのユーザーだけです。パスは[連携（IPC）](integration#socket)を参照してください。

### 接続の流れ {#connection-sequence}

ウィンドウは、ほかのクライアントと同じ方法で接続します。ハンドシェイク、イベント、リクエストについては、[連携（IPC）](integration#handshake)を参照してください。

- コアが `reject` で応答した場合、ウィンドウは 2 つのプログラムのバージョンが異なることを表示します。
- リビジョンを取りこぼした場合、ウィンドウはスナップショットを取得し直します。

### エラー、購読、ほかのクライアント {#errors-subscriptions-and-other-clients}

- **ほかのプログラム**も、同じパイプまたはソケットを使います。[連携（IPC）](integration)を参照してください。
- **エラー**は文章ではなく、パラメーター付きのコード（例: `adapter.driver_missing`）で返します。ウィンドウがそれを翻訳し、メッセージの横に対処方法を表示します。
- **高頻度のデータ**（通信品質、ログ）は、画面が購読している間だけ送ります。

### 接続の状態機械 {#connection-state-machine}

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Connecting: 開始
    Connecting --> Streaming: ストリーム開始
    Connecting --> Idle: 停止
    Connecting --> Error: 初期化 / 接続 /<br>コーデックの失敗
    Streaming --> Reconnecting: 接続断
    Reconnecting --> Streaming: 再接続成功
    Reconnecting --> Error: 再接続失敗
    Reconnecting --> Idle: 停止
    Streaming --> Idle: 停止
    Error --> Connecting: 再度開始
```

| 状況 | 試行回数 |
|:----------|:---------|
| 接続の失敗 | 最大 3 回 |
| リンクの切断: ヘッドホンが圏外に出た | すぐに 3 回、その後は約 9 分間に 10 回。後半の試行は開発者モードの設定で変更できる |
| リンクの切断: ヘッドホンの電源が切られ、再び接続された | 最大 3 回 |
| スタックの再起動後のリンクの切断（スリープのあと、またはアダプターが動かなくなったあと） | 最大 10 回 |

ヘッドホンの電源が切られたときや、別のデバイスに切り替えられたときは、BlueCaster から接続しようとはしません。スマートフォンなどとの接続を奪ってしまうおそれがあるためです。代わりに、ヘッドホンが再接続してくるのを待ちます。

PC がスリープに入るときは、コアは切れたリンクを失敗と数えずに BTstack を停止します。PC の復帰後に、コアが再接続します。

## ドライバーの割り当て {#driver-assignment}

Windows 8 以降には、Microsoft 署名済みの WinUSB ドライバー（`winusb.inf`）が標準で入っています。`bluecaster-driver.exe` は、デバイス マネージャーの「ドライバーの更新 > 一覧から選択 > WinUsb デバイス」と同じ操作を、SetupAPI で行います。

1. デバイスインスタンス ID でアダプターを開きます。
2. `Device Parameters` に `DeviceInterfaceGUIDs` の値を書き込み、WinUSB がデバイスインターフェイスを登録できるようにします。
3. `%SystemRoot%\INF\winusb.inf` の "WinUsb Device" のモデルを選び、`DiInstallDevice` でインストールします。
   - 標準の署名済みドライバーなので、証明書はインストールしません。
   - これに対して Zadig / libwdi は、生成した INF を自己署名の証明書で署名します。
4. **復元**: デバイスを削除（`DiUninstallDevice`）して再列挙します。
   - Windows が、最も順位の高いドライバー（通常は `BthUSB` かメーカーのドライバー）を選び直します。
   - 割り当て前のドライバーは設定フォルダー（`adapters\driver\`）に記録しておき、復元後の結果と照合します。
   - `restore --records <folder>` は、記録のあるアダプターを 1 回の昇格でまとめて復元します。アンインストーラーは、ユーザーに確認したうえでこれを使います。

**昇格**:
- コアが管理者として動くことはありません。
- 割り当てと復元のときは、コアが UAC の確認付きでヘルパーを起動し（`ShellExecuteEx` の "runas"）、ヘルパーが返す JSON の結果を読みます。
- アダプターとそのドライバーの一覧表示には、昇格は不要です。

**BlueCaster 独自のドライバー**（実験的、開発者モード）:
- `assign --method driver` は、WinUSB の代わりに BlueCaster 独自のドライバーをアダプターにインストールします。`--method` を付けない場合、ヘルパーは WinUSB を割り当てます。
- ドライバーパッケージは、`bluecaster-driver.exe` と同じ場所の `driver` フォルダーに置く必要があります。このパッケージを含むリリースはまだないため、割り当ては `driver_package_missing` で失敗します。
- **復元**の動作は、どちらのドライバーでも同じです。
- ドライバーの説明と現在の状況は、[開発者向けノート](../driver-method-dev)にあります。

```mermaid
sequenceDiagram
    participant Core as bluecaster-core
    participant Drv as bluecaster-driver（昇格）
    participant Win as Windows (SetupAPI)
    Core->>Drv: UAC のプロンプトで起動
    alt 割り当て
        Drv->>Win: Device Parameters に<br>DeviceInterfaceGUIDs
        Drv->>Win: winusb.inf<br>（WinUsb Device）をインストール
    else 復元
        Drv->>Win: デバイスを削除して再列挙
        Win->>Win: 最適なドライバーを選び直す
    end
    Drv-->>Core: 結果（JSON）
```

## 主要モジュール {#key-modules}

### コーデックの選択（`codec::caps`） {#codec-choice-codeccaps}

`codec::caps` は、リモートが提示する内容を読み、どのコーデック、サンプルレート、音質で配信するかを決めます。

```mermaid
flowchart TD
    mode{"プロファイルのコーデック"} -->|"自動"| pick["自動が選ぶコーデックで配信"]
    mode -->|"特定のコーデック"| offers{"デバイスがその<br>コーデックを提示するか"}
    offers -->|"はい"| use["選んだコーデックで配信"]
    offers -->|"いいえ"| forced{"それでもカードで選んだか<br>（codec_forced）"}
    forced -->|"はい"| use
    forced -->|"いいえ（プロファイル、<br>または --fallback）"| pick
    forced -->|"いいえ（コマンドライン）"| err["エラーを表示"]
```

- **リモートの能力**: 標準の SBC と AAC の要素、ベンダーコーデックを解析します。
  - aptX LL は、両方の Vendor ID で認識します。
  - aptX Adaptive は R1 と R2 のシンクで認識し、48 kHz ステレオでのみ使えます。
- **コーデックの選択**: 自動では、リモートが提示するコーデックのうち最も音質の高いものを選びます。
  - リモートが提示していないのにカードで選んだコーデック（プロファイルの `codec_forced`）は、フォールバックなしでそのまま要求します（`RemoteCaps::forcing`）。
  - リモートの通知より多くの選択肢をカードに表示しているコーデック（`unlisted_options`）は、`RemoteCaps::unlisted` から設定します。
- **自動選択の設定**（`auto_codec`、**コーデック > 対応するコーデックのうち最も音質の高いものを自動で選ぶ**）: この設定がオンの間、すべての A2DP プロファイルを、自動の既定の設定を使って自動として配信します。
  - schema 5 以降は、すべてのデバイスで 1 つの設定です。
  - デバイスに選んだコーデックは、設定がオフのときのためにプロファイルに残ります。
- **コーデックの順番**: ユーザーがデバイスのカードをドラッグして決めた順番に従います（プロファイルの `codec_order`。`codec::AutoOrder`。空なら音質の高い順）。
  - この順番は、自動の選択と、選んだコーデックのフォールバックに使います（自動選択がオンの間も）。
  - FastStream、Opus 05、SSC は、自動の選択にもフォールバックにもなりません。
- **aptX 系のサンプルレート**: リモートが通知するレートから 44.1 / 48 kHz を選びます。キャプチャのリサンプリングは WASAPI が行います。
  - aptX Adaptive は 48 kHz を使います。96 kHz を選び、音質が High で、シンクが 96 kHz を通知する R2 のシンクなら 96 kHz を使います。
- **サンプルレートが自動のとき**（自動選択がオンのときも）: 48 kHz を要求します。シンクが 48 kHz を通知していなければ、コーデックごとの選択処理が、シンクの通知するレートから最良のものを選びます（issue #86: シンクが通知する最高のレートでも、Windows のミックスのレートでもない）。
- **音質**: プロファイルの音質を、そのコーデックが持つ段階に対応させます（`Quality::for_codec`、issue #86）。

  | コーデック | 音質 |
  |:------|:----------|
  | LDAC | High / Medium（`sq`）/ Low（`mq`） |
  | LHDC V5 | High / Medium-High（`mhq`）/ Medium（`sq`）/ Low（`mq`） |
  | aptX Adaptive | High / Low Latency |
  | ほかのすべてのコーデック | High（デバイスが受け付ける最高のビットレート） |

  そのコーデックにもうない音質（aptX Adaptive の Standard / Mobile、AAC の下位の段階）は High として扱います。
- **記録した能力**: デバイスが提示した各コーデックについて、デバイスが通知した内容を記録します（`KnownCodecs.caps`: サンプルレート、ビット深度、最大ビットレート。`RemoteCaps::listed_*`）。コーデックの設定では、その値だけを選べます。SBC の bitpool の範囲は以前から記録しています。

<details markdown="1">
<summary>2.0.2 のベータからの更新</summary>

2.0.2 のベータでは、すべてのデバイスに共通のコーデックの順番が settings.json の `auto_order` にありました。この設定は現在は無視します。

</details>

### Bluetooth ホスト（`bt-host`） {#bluetooth-host-bt-host}

**責務**:

- **スタック**
  - USB（または TCP）の HCI トランスポートで、BTstack を専用スレッドで動かす
  - ストリームエンドポイントの登録: ベンダーコーデック（LDAC、aptX HD、aptX、aptX LL、LHDC V5、FastStream、Opus、Opus 05、aptX Adaptive、SSC）と SBC（SBC XQ も使う）、AAC。合わせて 12 個。BTstack の上限（`MAX_NR_AVDTP_STREAM_ENDPOINTS`）は、A2DP シンクツールと複数のヘッドホンの同時使用のために、これより大きくしてある
  - SDP レコードの登録: A2DP Source、AVRCP Controller、AVRCP Target。その設定がオンの間は、バッテリー残量のためだけに HFP Audio Gateway も
- **接続**
  - SSP ペアリングの管理（Just Works、General Bonding。リンクキーを永続化）
  - 接続がタイムアウトしたら半開きの接続を切断し、再試行できるようにする
  - 失敗した接続を再試行し（最大 3 回）、原因（応答なし、無通信のリンク、相手からの切断、認証）を区別する
  - デバイス側にもうないリンクキーは削除して、ペアリングし直す
  - デバイス検索のための GAP inquiry
- **音声の操作と通信品質**
  - AVRCP の絶対音量とヘッドホンのボタン
  - AFH のホストチャネル分類と、通信品質の表示のための RSSI / AFH の読み取り
- **ファームウェアの読み込み**
  - ほとんどの Realtek チップと、ファームウェアフォルダーにある Broadcom の `.hcd` ファイルは、BTstack のチップセットドライバーが読み込ませる
  - `bt-chips` のローダーは、Intel、MediaTek、Qualcomm（AR30xx を含む）、Broadcom の Windows ドライバーに含まれるパッチ、ファームウェアが Realtek の Windows ドライバーにしかない Realtek チップ（`realtek_btnic`）に対応する。`bt-host` が自分のスレッドでこれらを動かす
  - アダプターの起動中は、アダプター画面に読み込みの進捗が表示される
- **開発者モード**
  - チップのプローブ: アダプターが標準の読み取りコマンドに何を答えるか。`logs\probe\` に JSON のレポートを保存する
  - チップスクリプト: テキストで書いた要求を、WinUSB のアダプターで実行する
  - 接続中のデバイスが公開する SDP サービス
- **HCI キャプチャ**（`.pklg`）。接続中にキャプチャを始めた場合も、接続時のやり取りを含める

**使用している主な BTstack API**:
- `a2dp_source_create_stream_endpoint()` — コーデックのエンドポイントを登録
- `a2dp_source_establish_stream()` — A2DP シンクに接続
- `a2dp_source_set_config_other()` — ベンダー固有のコーデックを設定
- `a2dp_source_stream_send_media_payload_rtp()` — エンコードした音声を RTP ヘッダー付きで送信（LDAC、aptX HD、AAC、SBC、SBC XQ、LHDC V5、Opus）
- `a2dp_source_stream_send_media_packet()` — RTP ヘッダーなしの生のメディアパケット（aptX、aptX LL、FastStream）、または BlueCaster 自身の RTP ヘッダー付きのメディアパケット（aptX Adaptive）を送信

### 音声の取り込み（`audio-capture`） {#audio-capture-audio-capture}

Windows では、`audio-capture` は Windows Audio Session API（WASAPI）を使います。

- **ソース**: 既定の出力デバイスのシステムループバック、選んだ（仮想）デバイスのループバック、またはアプリとその子プロセスのプロセスループバック（Windows 10 build 19041 以降）
- **形式**: デバイスの共有モードのミックスフォーマット（通常は float32）で渡します。エンコーダー向けの変換は pipeline が行います。
- **アプリのモード**: アプリの起動を待ち、アプリが再起動しても取り込みを再開します。
- **macOS**（`src/macos/`）: `cpal` クレートを使い、Core Audio を通して取り込みます。出力デバイスとアプリの取り込みには macOS 14.6 以降が必要です。
  - アプリモードでは、アプリのプロセスの音声を Core Audio のタップで録音し、プロセスの開始と終了に追従します。アプリのバンドルに含まれる補助プログラムも、そのアプリの一部として扱います。
  - 入力も備えた出力デバイスは、`mac-sys` のタップで録音します。`cpal` に任せると、代わりにマイクが録音されるためです。
  - どちらのタップも、Mac での動作をまだ確認していません。
- **Linux**（`src/linux/`）: `pipewire` クレートを使い、PipeWire を通して取り込みます。
  - アプリモードでは、アプリのすべての PipeWire ストリームをキャプチャに接続します。アプリの音声は、元の出力デバイスでも鳴り続けます。
  - システムループバックは既定の出力デバイスの音声を取り込み、既定のデバイスが変わると新しいデバイスに切り替えます。
  - 仮想デバイスは、BlueCaster 独自の仮想オーディオデバイス（スピーカーのみ）です。このデバイスはキャプチャストリームそのものなので、取り込み中にだけ存在し、ドライバーは不要です。同じ目的の [Windows ドライバー](../virtual-audio-driver-dev)は開発中です。
  - PipeWire は音声を要求されたレートに変換し、自身のリアルタイムスレッドで float32 を渡します。
- **アプリの音量**（`audio-devices`）: Windows の音量ミキサーと同じように、既定の出力でのアプリの音量とミュートを設定します。Linux では、アプリの PipeWire ストリームの音量をすべての出力で設定します。
  - セッションの音量は、ループバックのキャプチャに反映されます。
  - システムループバックでの配信中に、コアがその出力をミュートしている間（`bluecaster-core::mute_output`）も同様です。

### 音声の再生（`audio-render`） {#audio-playback-audio-render}

- **Windows**: WASAPI の共有モードで再生します。サンプルレートは Windows が変換します。
- **macOS**（`src/macos/`）: `cpal` クレートを使い、Core Audio を通してデバイスの現在のレートで再生します。サンプルレートは BlueCaster が変換します。
- **Linux**（`src/linux/`）: `pipewire` クレートを使い、PipeWire を通して再生します。サンプルレートは PipeWire が変換します。
  - デバイスを選んでいない場合は、既定の出力デバイスで再生し、既定のデバイスが変わると切り替えます。
  - ヘッドセットマイクの音声は、専用の入力デバイス **BlueCaster Microphone** に送ります。このデバイスは再生ストリームそのものなので、マイクがオンの間だけ存在し、ドライバーは不要です。
  - このデバイスから録音しているアプリがない間も、BlueCaster はマイクの音声を読み続けて破棄します。そのため、録音を始めたアプリには、その時点の音声が届きます。
  - 再生を確認したのは、音の出ないデバイスを使った PipeWire セッションだけです。サウンドカードのあるデスクトップでは、まだ確認していません。

### ベンダーのプロトコル（`vendor-control`） {#vendor-protocols-bluecaster-corevendor}

イヤホンによっては、メーカーのアプリがイヤホン独自の RFCOMM サービスでモードを切り替えるまで、特定のコーデックやビットレートを提示しません。ベンダーごとのモジュールが、BlueCaster のリンクを使って同じ切り替えを行います。

モジュールは `vendor-control` クレートにあり、`bluecaster-core` が `vendor` として再エクスポートしています。このクレートには、コーデックを切り替えないモジュールもあります。それらは、AirPods、Samsung、Bose、Sennheiser、Pixel Buds、realme、Xiaomi、1MORE、TOZO、Jabra、Jieli、Baseus、Haylou、Shokz、JBL、Bowers & Wilkins のノイズコントロール、イコライザー、マルチポイント、バッテリー残量のいずれかを扱います。

モジュールは、対象のイヤホンを次のように判別します。

- **Device ID レコード**: レコードにあるメーカーの ID で判別します。
- **レコードがない場合**: そのメーカーのイヤホンだけが提供するサービスがあれば、そのメーカーのものとみなします。
- **レコードの ID がチップメーカーのものである場合**: vivo、Sony、Nothing、Soundcore、Edifier、Sennheiser、realme、Xiaomi では、Device ID がどのメーカーを示していても、メーカー独自のサービスがあればそのメーカーのものとみなします（`Vendor::service_over_device_id`、`Vendor::claim`）。OPPO では、Device ID があれば必ず Device ID で判別します。
- **既知の ID がない場合**: SoundPEATS、QCY、Moondrop のコーデックの切り替えは、**開発者 > ストリーム > ベンダー** で **常に** を選んだときだけ有効になります。その場合も、モジュールは何かを書き込む前に、デバイス自身の応答を確認します。
- **プローブ**: Device ID でもサービスでもメーカーがわからない場合、ノイズコントロールでは、一部のメーカーのモジュールが順に問い合わせます（`probe.rs`）。各モジュールは、何も変更しない読み取りを 1 回だけ送り、応答がそのメーカーの形式だった場合だけ処理を続けます。
- **デバイス名は使わない**: ユーザーが変更できるため、判別には使いません。

コアは、接続のたびに Device ID をログに記録します（`vendor::device_id_text`。チップメーカーの ID にはその旨を付記します）。デバイスが公開しているメーカー独自のサービスから、該当するメーカーも記録します（`vendor::makers_by_service`）。開発者モードでは、**無線** タブのデバイスのカードに Device ID が表示されます（`RemoteChip.device_id`）。ユーザーは、まだ知られていない ID をここで確認して報告できます。

表の Sony 以降のモジュールは、すべて次のとおりです。

- 開発者モードでのみ動作し、実際のヘッドホンではまだ試していない
- 表の下で説明する、共通のコーデック切り替えの仕組みを使う

これらのモジュールと Huawei のモジュールは、プロファイルでコーデックを選んだときだけ動作します。自動のときは動作しません。

| ベンダー | 動作するとき | モジュールが行うこと |
|:-------|:----------|:---------------------|
| **Huawei / Honor** | プロファイルが LDAC を要求していて、イヤホンが LDAC を通知しないとき | イヤホンの「音質優先」モードをオンにして、接続し直す。それでも LDAC が現れなければ、もともとこのモードがオフだったイヤホンではオフに戻す |
| **OPPO** | LHDC V5 で配信するとき（選んだときも自動のときも） | イヤホンに 1 回だけ Hi-Res を要求し、その後に通知される内容を読むために 1 回だけ接続し直す。結果はデバイスのコーデックの情報（`device_codecs.json`）と一緒に記録され、`device.forget_codecs` で消すまで残る。Hi-Res を要求しても何も増えなければ、もともと Hi-Res がオフだったイヤホンではオフに戻す |
| **vivo / iQOO** | アダプターが LE Audio で配信できる場合に、[LE Audio の確認](#le-audio-check)の前。Device ID が別のメーカーを示していても、vivo 独自のサービスがあれば対象になる（TWS 5 Pro の Device ID は、チップメーカーの Bestechnic を示す） | ゲームモードをオンにする。イヤホンが LE Audio を提供するのは、ゲームモードのときだけであるため。確認で LE Audio が見つからなければ、もともとゲームモードがオフだったイヤホンではオフに戻す。BlueCaster でイヤホンを LE Audio で使う場合は、ゲームモードをオンのままにする |
| **Sony** | プロファイルが LDAC を要求していて、ヘッドホンが LDAC を通知しないとき | 接続モードを音質優先にして、接続し直す。変更時にヘッドホンが再起動することがあるため、再接続は最長 15 秒間試みる。それでも LDAC が現れなければ、元のモードに戻す |
| **Nothing / CMF** | プロファイルが LDAC または LHDC V5 を要求していて、イヤホンがそのコーデックを通知しないとき | ハイレゾコーデックの設定をそのコーデックにして、接続し直す。変更時にイヤホンが再起動することがあるため、再接続は最長 15 秒間試みる。そのコーデックがないとわかっている機種では何もしない。それでもコーデックが現れなければ、元の値に戻す |
| **Soundcore** | プロファイルが LDAC を要求していて、イヤホンが LDAC を通知しないとき | イヤホンの LDAC の設定をオンにして、Sony のモジュールと同じように接続し直す。それでも LDAC が現れなければ、設定をオフに戻す。サービスの UUID は末尾の桁が機種ごとに異なるため、UUID の先頭部分だけで照合し、イヤホンの SDP レコードにある UUID を開く |
| **EarFun** | プロファイルが LDAC、aptX、aptX HD、aptX Adaptive のいずれかを要求していて、イヤホンがそのコーデックを通知しないとき | シリアルポートサービスでイヤホンのコーデックの設定を読み取り、そのコーデックを提示させる値（LDAC または aptX 系）を書き込む。変更時にイヤホンは再起動する。Sony と同じように接続し直し、それでもコーデックが現れなければ元の値に戻す。シリアルポートサービスを持つデバイスは多いため、読み取りに EarFun の形式で応答しないデバイスには何も書き込まない |
| **Technics** | プロファイルが LDAC を要求していて、イヤホンが LDAC を通知しないとき | イヤホンが返す機種名を読み取り、既知の Technics の機種の場合だけ処理を続ける。制御用のサービスはチップメーカーのもので、ほかのメーカーのイヤホンは同じコマンドを別の用途に使っているため。続いて、接続モードを LDAC が使えるモードにする。マルチポイントの設定は読み取るだけで、3 台のデバイスが許可されている場合は何も書き込まない |
| **Edifier** | プロファイルが LDAC を要求していて、ヘッドホンが LDAC を通知しないとき | Edifier 独自のサービス（またはシリアルポートサービス）で、Edifier の 2 種類のパケット形式のどちらかを使い、LDAC の設定をオンにする。オンにするとヘッドホンが LDAC しか受け付けなくなることがあるため、LDAC が現れなければ設定をオフに戻す |
| **Audio-Technica** | プロファイルが LDAC を要求していて、ヘッドホンが LDAC を通知しないとき | Realtek のチップを搭載した機種で、優先コーデックを LDAC にする。それでも LDAC が現れなければ、元の優先コーデックに戻す。ほかのチップの機種では、読み取りだけを行う |
| **UGREEN** | プロファイルが LDAC を要求していて、ヘッドホンが LDAC を通知しないとき | シリアルポートサービスで Hi-Res の設定をオンにする。ただし、状態を読み取ってチェックサムが正しかった場合に限る。設定を元に戻すとき、ヘッドホンがデュアル接続とゲームモードをオフにしていれば、それらもオンに戻す |
| **Cambridge Audio** | プロファイルが LDAC を要求していて、イヤホンが LDAC を通知しないとき | Cambridge Audio 独自の GAIA ベンダー ID を使い、イヤホンの有効なコーデックの一覧を読み取ってから、LDAC を追加する。元からあるコーデックは削除しない。このイヤホンでは、LDAC をオンにするとマルチポイントがオフになる。モジュールはマルチポイントの設定を書き込まない。LDAC が現れなければ、追加した LDAC だけを削除する |
| **FiiO** | プロファイルが LDAC、aptX、aptX HD、AAC のいずれかを要求していて、レシーバーがそのコーデックを通知しないとき | FiiO Control は、チェックを付けていないコーデックをすべてオフにする。そのため、モジュールはレシーバーのコーデックの一覧にそのコーデックを追加する。元からあるコーデックは削除しない。それでもコーデックが現れなければ、元の一覧に戻す。変更するのは、モジュールがデバイスの種類を知っているレシーバーだけで、ほかのレシーバーでは読み取りだけを行う |
| **SoundPEATS** | プロファイルが LDAC を要求していて、イヤホンが LDAC を通知しないとき。既知の ID がないため、**常に** のときだけ | シリアルポートサービスで LDAC の設定をオンにする。ただし、イヤホンが返すファームウェアの文字列が SoundPEATS の形式だった場合に限る。マルチポイントがオンのときは何も書き込まない |
| **QCY** | プロファイルが LDAC を要求していて、イヤホンが LDAC を通知しないとき。既知の ID がないため、**常に** のときだけ。アダプターの LE 側が必要（LE Audio または補聴器がオン） | クラシックのアドレスが含まれる LE アドバタイズでイヤホンを見つけ、GATT で LDAC の設定をオンにする |
| **Moondrop** | プロファイルが LDAC を要求していて、イヤホンが LDAC を通知しないとき。既知の ID がないため、**常に** のときだけ | Moondrop のアプリと同じコーデックの設定で LDAC をオンにする。ただし、イヤホンの機能の一覧に Moondrop のコーデック機能がある場合に限る |

**開発者 > ストリーム > ベンダー** では、各モジュールを使う条件（自動、常に、使わない）を変更でき、ベンダーごとのオプションも設定できます。

新しいモジュールは、ストリームに独自のコードを追加せず、共通の処理に組み込みます。追加するのは、`CodecSwitch`（その設定で使えるようになるコーデック、`ask`、`set_back`）を持つ `Vendor` のエントリーです。ストリームは、プロファイルで選んだコーデックに対応する切り替えを持つ、最初のメーカーのモジュールに要求します。設定を変えても現れなかったコーデックや、すでに設定済みだったコーデックは記録します（`device_codecs.json` の `switch_asked`）。そのため、接続のたびにヘッドホンへ要求することはありません。`untested` の印が付いたモジュールは、開発者モードでのみ動作します。

#### クラシックデバイスの LE Audio の確認（`le_gatt_check`） {#le-audio-check}

LE Audio に対応していても、それをアドバタイズしないイヤホンがあります。クラシックデバイスのペアリングで LE のキーも得られた場合、BlueCaster は最初のストリームを開始する前に、LE Audio に対応しているかどうかを確認します。

- BlueCaster は LE で接続し、GATT サービスを読み取ります。PACS と ASCS を持つデバイスには LE Audio 側の情報を追加し、クラシック側と合わせて 1 台のデバイスとして保存します。
- 結果は `device_codecs.json` に記録するので、確認はペアリングごとに 1 回だけです。確認に失敗した場合は、以降の接続でやり直します（合計で最大 3 回）。

選んだコーデックが使えずに別のコーデックで配信しているとき、メーカーのアプリの設定が原因でそのコーデックが隠れていることがあります。Device ID またはメーカー独自のサービスから該当するメーカー（`vendor::APP_HINTS`）だとわかれば、その配信中、ホームに確認すべきアプリが表示されます。ほかの画面では、コーデックの警告マークにアプリの名前が表示されます。この案内はベンダーのプロトコルを使わないため、すべてのユーザーに表示されます。

### ペアリング（`link_keys`、`win-sys::bt_keys`） {#pairings-link_keys-win-sysbt_keys}

- **リンクキー**は `link_keys.txt` に保存します。
- **Windows からの取り込み**: デバイスを追加するとき、BlueCaster が使用中のアダプター用に Windows の Bluetooth スタックが保持していたキーを、コアが取り込めます。
  - `bluecaster-driver.exe windows-keys` がキーを読み取ります（UAC の確認は 1 回）。
  - BlueCaster がすでに持っているキーは、そのまま残します。
  - 取り込んだオーディオデバイスは、Windows での名前で保存します。
- **開発者モード**では、デバイスのリンクキーと、デバイスが公開する SDP サービスを表示します。

#### 鍵のファイルの暗号化 {#key-file-encryption}

- `pairing\` の鍵のファイル（リンクキー、LE のボンディング情報、コーディネートセット、Windows から引き継いだ LE のキー、置き換えた Windows のキー）は、DPAPI で Windows のユーザーごとに暗号化します（`win-sys::dpapi`）。
- ほかのユーザーは読み取れません。ファイルを別の PC にコピーしても、その PC では読み取れません。
- 以前のバージョンの平文のファイルは、読み込んだあと暗号化して書き直します。
- Linux と macOS では、デスクトップのキーリングまたは macOS のキーチェーンに保存した鍵で、これらのファイルを暗号化します（`os-host::secret_store`）。キーリングのない Linux では平文のままですが、読み取れるのはそのユーザーだけです。
- 復号できないファイルは `<name>.undecryptable` として残し、そのデバイスはペアリングし直します。
- BTstack の LE の TLV は、BlueCaster 自身が保持します（`bt-store` の `TlvFile`。内容は `btstack_tlv_windows` が書いていたものと同じ）。
- 復元のときに管理者権限のヘルパーが読む `keys_for_windows.json` は、平文のままです。ヘルパーが別の管理者アカウントで動くことがあるためです。このファイルはヘルパーの終了時に削除します。

### オーディオエンコーダー {#audio-encoders}

| エンコーダー | ライブラリ | ビットレート | 特徴 |
|---------|---------|---------|----------|
| LHDC V5 | lhdcv5-enc（AOSP エンコーダーの C 移植） | 400/500/900/1000 kbps（Low/Medium/Medium-High/High）、シンクが通知する最大以下、ABR 160–400 kbps | 16/24 bit、5 ms フレーム、2 バイトのメディアペイロードヘッダー、RTP ヘッダー。シンクが通知していれば低遅延（20 ms ではなく 10 ms ごとにエンコード。ABR がオフなら、下記のキューガードも加わる） |
| LDAC | libldac (AOSP) | 330/660/990 kbps | High/Medium/Low（HQ/SQ/MQ）モード、ABR |
| aptX Adaptive | aptx-adaptive（AKS-Logic/aptx-adaptive-linux の純 Rust のエンコーダー、MIT） | High 427 kbps、Low Latency 265 kbps（R2 のシンク: 270）。ABR で 364/318 に下がる（R2: 270/204） | 48 kHz ステレオ（選んだときは、96 kHz を通知する R2 のシンクへ High で 96 kHz: 646/340/255 kbps）、24 bit。メディアパケット 1 つにコーデックのパケット 1 つ、BlueCaster 自身の RTP ヘッダー付き。High で ABR。自動では LHDC V5 と LDAC の次に選ぶ |
| Opus | libopus 1.6.1 | 256 kbps（ステレオ。モノラルは半分） | Android の A2DP Opus: 48 kHz、20 ms フレーム（シンクが 10 ms だけならそれ）、メディアペイロードに収まる上限付きの制約付き VBR、1 パケットに 1 フレーム、1 バイトのメディアペイロードヘッダー、RTP ヘッダー |
| SSC | ssc-enc（オープンソースの SSC エンコーダー。libopus 1.1 の CELT がベース） | 192 kbps（96 kHz: 584）。ABR で 128/88 に下がる（96 kHz: 291/152）。無制限フラグのないシンクへは最大 128 | Samsung Scalable / Seamless Codec: 44.1/48 kHz 16 bit、48 kHz 24 bit、96 kHz 24 bit、ステレオ。864 サンプルのフレームで、4 バイトのヘッダーがビットレートを示す。1 パケットに 1 フレーム（291 kbps と 152 kbps では 2 フレーム）、メディアペイロードヘッダーなし、RTP ヘッダー（タイムスタンプはパケット数を数える） |
| aptX HD | libopenaptx | 529/576 kbps | 24 bit 入力、固定レート、RTP ヘッダー |
| aptX | libopenaptx | 352/384 kbps（44.1/48 kHz） | 16 bit ステレオ、RTP ヘッダーなし |
| aptX LL | libopenaptx | 352/384 kbps | 約 32 ms の遅延、RTP ヘッダーなし、パケットは約 7.5 ms 以下 |
| AAC | fdk-aac | 最大 256 kbps（シンクが通知するビットレート以下） | AAC-LC、LATM トランスポート |
| SBC XQ | 同じ SBC エンコーダー | 約 385/505/552 kbps | デュアルチャネル、bitpool 47 / 43（44.1 / 48 kHz、High）。シンクの SBC がデュアルチャネルと 29 以上の bitpool を許すときだけ（bitpool は PipeWire と同じくシンクの最大で抑える）。SBC のストリームエンドポイント、メディアペイロードヘッダー、RTP ヘッダーを共用 |
| SBC | Bluedroid エンコーダーの Rust 移植 | 最大約 345 kbps | A2DP の必須のベースライン。C 版とビット単位で一致（すべての設定でテスト） |
| FastStream | 同じ SBC エンコーダー | 198/216 kbps（44.1/48 kHz） | CSR のベンダーコーデック、音楽の方向のみ（音声の戻りのチャネルなし）: SBC ジョイントステレオ bitpool 29、フレームを 72 バイトに埋め、1 パケットに 3 フレーム、メディアペイロードヘッダーも RTP ヘッダーもなし（PipeWire と同じ）。自動では選ばない |
| LC3 | liblc3 | 1 チャネルあたり 32–124 kbps | LE Audio: 16/24/32/48 kHz、16 ビット、7.5 ms または 10 ms のフレーム、1 チャネルに 1 フレーム。アイソクロナスチャネルで送信し、RTP ヘッダーなし |
| LC3 LL | 同じ LC3 エンコーダー | 1 チャネルあたり 64–124 kbps | 32/48 kHz の低遅延プリセット。ヘッドセットが GMAP に対応していれば GMAP のもの、それ以外は BAP のもの |
| ゲームモード | le-game-codec | ステレオで 328 kbps、またはイヤホン片側につき 138 kbps | LE Audio、48 kHz: 5 ms のステレオフレーム、またはイヤホン片側ごとに 6.25 ms のフレーム。開発者モードのみ。自動では選ばれない |

#### LHDC V5 のキューガード {#lhdc-v5-queue-guard}

低遅延がオンで、ABR がオフのときに働きます。

- **開始**: エンコーダーは 500 kbps で開始し、最初に下げるまでは、落ち着いた状態が 10 秒続くたびにビットレートを 1 段上げます。
- **下げる**: 送信キューのパケットが 1 秒間の平均で 12 個以上の間、エンコーダーはビットレートを 1 段下げます（1000、900、500 kbps の順。間隔は 2 s 以上）。
- **上げる**: 下げたあとは、落ち着いた状態が 20 秒続くと、エンコーダーはビットレートを 1 段上げます。
- **待ち時間の延長**: 上げた段が 30 s もたなければ、次に上げるまでの待ち時間を 2 倍にします（最長 10 分）。上げた段が 30 s 以上もてば、待ち時間は 20 s に戻ります。

#### LHDC V5 の ABR {#lhdc-v5-abr}

- **段階**: Android と同じ段階で、160〜400 kbps です（96 kHz と 192 kHz では 256〜400 kbps）。
- **下げる**: Android と同じです。4 パケット送るごとに、送信キューの平均が 0 を超えていれば、ビットレートを最も低い段階まで下げます。
- **配信の開始時**: 配信の最初の 3 s は、キューの平均が 4 パケット以上のときだけビットレートを下げます。
- **上げる**: BlueCaster 独自の方法です。Android は 1 段階ごとに 3000 パケット（約 1 分）待ちます。BlueCaster は、キューが空の状態が 5 s 続くごとに 1 段階上げます。
- **再試行**: キューが詰まった段階は、SBC と同じ待ち時間のあとに再試行します。待ち時間は 10 s で、その段階で詰まるたびに 2 倍になり、最長 2 分です。

#### 拡張 ABR {#extended-abr}

開発者モードの `abr_extended` です。

- **LHDC V5**:
  - 400 kbps より上に、エンコーダーのレート（480 / 500、900、1000 kbps）の段階が加わります。上限はシンクの最大と MTU です。
  - ABR は、引き続き 400 kbps から始まります。
  - 400 kbps より上では、キューの平均が 1 秒間で 12 パケット以上になると 1 段階下げ、次に下げるまで 1 s 待ちます。
  - 400 kbps より上では、キューに 3 パケットまでたまっていても上げます。
  - これより短いバーストは、このレートでは普通のことなので、詰まりとは数えません。
  - 400 kbps 以下では、引き続き Android と同じく最も低い段階まで下げます。
- **LDAC**: libldac の ABR をそのまま使い、独自の上げ方を加えます。
  - キューが空のまま 1 秒経つごとに、段階（MQ、396、492 kbps、SQ、HQ）を 1 つ上げます。
  - SBC と同じ方法で、詰まった段階を記憶します。

#### エンコーダーのインターフェイス {#encoder-interface}

- すべてのエンコーダーは `codec::Encoder` トレイトを実装しています。エンコーダーは、入力の PCM 形式と 1 回の呼び出しで使うフレーム数を示し、コーデックのフレームを返します。コーデックを追加する手順は[開発者向けノート](../codec-dev)をご覧ください。
- libopenaptx は、4 ステレオサンプル単位でパックされた 24 bit リトルエンディアン PCM を受け取ります。
  - aptX のラッパーが、16 bit または 32 bit のサンプルをこの形式に変換します。
  - モノラルの入力は、両チャネルに複製します。

## ベンダーコーデックの情報要素 {#vendor-codec-information-elements}

標準以外のコーデックは、AVDTP で Vendor Specific として登録します。

| コーデック | Vendor ID | Codec ID |
|-------|-----------|----------|
| LHDC V5 | Savitech (0x0000053A) | 0x4C35 |
| LDAC | Sony (0x0000012D) | 0x00AA |
| aptX Adaptive | Qualcomm (0x000000D7) | 0x00AD |
| Opus | Google (0x000000E0) | 0x0001 |
| aptX HD | Qualcomm (0x000000D7) | 0x0024 |
| aptX | APT (0x0000004F) | 0x0001 |
| aptX Low Latency | CSR (0x0000000A) または Qualcomm (0x000000D7) | 0x0002 |
| FastStream | CSR (0x0000000A) | 0x0001 |
| Opus 05 | The Linux Foundation（0x000005F1、PipeWire） | 0x1005 |
| SSC | Samsung (0x00000075) | 0x0103 |

AAC と SBC は、A2DP の仕様で定義された標準のコーデック ID を使います。

### 要素のサイズと構成 {#element-sizes-and-layout}

コーデック情報要素のサイズ（6 バイトの Vendor ID / Codec ID を含む）:

- **aptX**: 7 バイト（バイト 6 = サンプルレート / チャネルモード）
- **aptX HD**: 11 バイト（バイト 6 は aptX と同じ、加えて予約の 4 バイト）。ステレオが必須
- **aptX LL**: 8 バイト。シンクが拡張（"new caps"）フラグを立てていれば 17 バイト。
  - BlueCaster は aptX LL のエンドポイントを 1 つだけ登録し、シンクが使った Vendor ID でストリームを設定します。
- **LHDC V5**: 11 バイト（Android `a2dp_vendor_lhdcv5_constants.h`）。ステレオのみ。
  - バイト 6: サンプルレート（0x20 44.1k、0x10 48k、0x04 96k、0x01 192k）
  - バイト 7: ビット深度（0x04 16 bit、0x02 24 bit）と、シンクの最小 / 最大ビットレートの制限
  - バイト 8: コーデックのサブバージョン（0x01 = V5 ver.1）と 0x10 = 5 ms フレーム
  - バイト 9-10: オプションの機能（低遅延、ロスレス、JAS、AR、META）
  - LHDC V5 の設定で低遅延がオンになっていて、シンクが低遅延を通知していれば、BlueCaster は低遅延を要求します（バイト 9、0x40）。ほかの機能はどれも提示しません。
  - シンクのビットレートの制限は、Android と同じく設定にそのまま返し、エンコーダーにも適用します。
  - メディアパケットには 2 バイトのペイロードヘッダーが付きます: フレーム数 << 2（遅延のビットは 0）とシーケンス番号。
- **FastStream**: 8 バイト（PipeWire `a2dp_faststream_t`）。
  - バイト 6: 方向（0x01 シンク = 音楽、0x02 ソース = 音声）
  - バイト 7: 下位 4 ビットがシンクのレート（0x2 44.1k、0x1 48k）、上位 4 ビットがソースのレート（0x2 16k）
  - BlueCaster は音楽の方向だけを提示し、設定します。
- **Opus**: 7 バイト（Android `a2dp_vendor_opus_constants.h`）。
  - バイト 6: ビット 2..0 がチャネルモード（0x01 モノラル、0x02 ステレオ、0x04 デュアルモノラル）、ビット 4..3 がフレーム長（0x08 10 ms、0x10 20 ms）、ビット 7 が 48 kHz
  - BlueCaster はモノラルとステレオ、10 ms と 20 ms を提示し、20 ms ステレオで設定します（モノラルは、モノラルの入力をそれに対応するシンクへ送るときだけ）。
  - メディアパケットには、1 バイトのペイロードヘッダー（下位 4 ビットがフレーム数 1）に続けて Opus のパケットを 1 つ入れます。
- **aptX Adaptive**: 40 バイト。
  - BTstack の能力のイベントではシンクのコーデック情報が 30 バイトに切られますが、BlueCaster が使う値はすべてその中にあります。
  - SET_CONFIGURATION: 48 kHz でソースタイプ 2（ホストのエンコーダー: 再生のタイミングはシンク自身が決める）、ステレオ。
  - R1 のシンクにはシンク自身の目標遅延のバイトを返します。LL0 は少なくとも 80 ms に上げ、HQ の遅延が 0 なら 200 ms にします。
  - R2 のシンクには、ソース自身の R2 ブロックを送ります。

### RTP ヘッダー {#rtp-header}

**RTP ヘッダーの有無**:

| RTP ヘッダー | コーデック |
|:-----------|:-------|
| 12 バイトの RTP ヘッダー | LDAC、aptX HD、AAC、SBC、SBC XQ、LHDC V5、Opus |
| RTP ヘッダー **なし**（Android や PipeWire と同じ）。L2CAP MTU 全体を aptX のフレームに使える | aptX、aptX LL、FastStream |
| BlueCaster 自身の 12 バイトの RTP ヘッダー（BTstack は付けない） | aptX Adaptive |

**aptX Adaptive** は、メディアパケット 1 つにコーデックのパケットを 1 つ入れ、BlueCaster 自身の RTP ヘッダーを付けて送ります。

- ペイロードタイプ 96
- シーケンス番号はパケットごとに +1
- タイムスタンプ = パケットのチャネルあたりのサンプル数（時刻ではない）
- SSRC = シンクの遅延モード（HQ 0x000000A3、LL 0x000000A1）
- ペイロードは 16 ビット単位でバイトを入れ替えます。
- HQ のパケットは 656 バイト（12 ms）、LL のパケットは 348 バイト（10 ms）です。

## 設定とファイル {#settings-and-files}

すべてのファイルは設定フォルダーに保存します。場所は、Windows では `%APPDATA%\BlueCaster`、Linux では `~/.config/bluecaster`（または `$XDG_CONFIG_HOME/bluecaster`）、macOS では `~/Library/Application Support/BlueCaster` です。環境変数 `BLUECASTER_CONFIG_DIR` で別のフォルダーを指定できます。

| パス | 内容 |
|:-----|:---------|
| `settings.json` | アプリの設定。`schema_version` 付き。不明なキーも削除せずに残す |
| `ui-state.json` | 起動をまたいで残すウィンドウの状態: **後で** で先送りした更新、**対応しているコーデックのみ表示** の選択、閉じたお知らせ |
| `profiles.json` | プロファイル |
| `eq_presets.json` | イコライザーの保存済みプリセット（全デバイス共通） |
| `devices\devices.txt` | 既知のデバイス |
| `devices\le_audio_devices.txt` | LE Audio: デバイス一覧の LE Audio の項目 |
| `devices\play_record.json` | 各デバイスが問題なく再生できた時間（コーデックとアダプターの機種ごと）。デバイスレポートをお願いするかどうかの判断に使い、PC の外には送信しない |
| `devices\le_audio_sets.txt` | LE Audio: 保存済みデバイスのコーディネートセット（メンバーのアドレスのみ。左右のイヤホンは 1 台のデバイスとして扱う） |
| `devices\device_codecs.json` | クラシックの各デバイスが前回の接続で提示した内容（OPPO のイヤホンに Hi-Res を要求したか、LE Audio の確認を済ませたか、メーカーの設定を変えても現れなかったコーデックも記録する） |
| `pairing\link_keys.txt` | リンクキー。v1 や 2.0.x でペアリングしたヘッドホンは、ペアリングし直さずに再接続する |
| `pairing\le_audio_bonds.tlv`、`pairing\le_audio_csip.txt` | LE Audio: LE のボンディング情報（GATT サーバーが保持する CCC の値を含む）とコーディネートセット |
| `pairing\windows_le_keys.txt`、`pairing\replaced_windows_keys.json` | Windows から引き継いだ LE のキー（スタックが取り込むまで）と、**元のドライバーに戻す** で置き換えた Windows のキー |
| `adapters\adapter_caps.json` | スタックが各アダプターについて知ったこと（LE Audio への対応、アドレス、HCI のバージョン、Windows でのアダプターの名前、Linux と macOS では USB シリアル番号も） |
| `adapters\driver\<instance id>.json` | BlueCaster がドライバーを変更した各アダプターの、元のドライバー |
| `firmware\` | ファームウェアのファイル（`*.bin`、`*.hcd`、`ibt-*`。Intel のものは linux-firmware と同じ配置で `firmware\intel\` にも）。以前のバージョンが設定フォルダーに直接置いていたファイルはここに移す |
| `logs\<YYYY-MM-DD>\core.log`、`ui.log`、`driver.log` | コア、ウィンドウ、ドライバーのヘルパーのログ。1 日 1 フォルダー（UTC）。マスクはしない |
| `hci_<date>_<time>.pklg` | 自分で開始した HCI キャプチャ（診断）。診断パッケージには、マスクされたキャプチャ（音声、アドレス、名前、ペアリングキー、キーボードとマウスの入力を含まないもの）だけが入る |
| `logs\hci\*.pklg` | HCI キャプチャ: ストリームが失敗したときや接続が切れたときに書き出すフライトレコーダーのもの（最新の 10 個） |
| `logs\probe\` | チップのプローブとチップスクリプトのレポート（最新の 10 個） |
| `logs\crash\` | クラッシュレポート: クラッシュごとにテキストファイル、Windows ではミニダンプ（`*.dmp`）も（プログラムごとに最新の 5 個） |
| `logs\bundles\*.zip` | 診断パッケージ（最新の 3 個） |
| `backup\v1\` | v2 の初回起動時に一度だけ作る、v1 の設定のコピー |
| `backup\v2\` | 3.0.0 の初回起動時に一度だけ作る、2.0.x の設定とペアリングのコピー |
| `backup\profiles-before-codecs.json` | コーデック画面が 1 台のデバイスの複数のプロファイルを 1 つにまとめる前の `profiles.json`（一度だけ書き出す） |

### ほかのフォルダー {#other-folders}

- **プログラムのフォルダー**: `%LOCALAPPDATA%\BlueCaster\`。3 つのプログラム、アンインストーラー、`licenses\`（`licenses\README.txt`、`licenses\bluecaster\LICENSE...`、`licenses\third-party\...`）が入っています。
- **ファームウェアのダウンロードのキャッシュ**: `%TEMP%\bluecaster-cache`。

### 以前のバージョンからの更新 {#upgrading-from-earlier-versions}

- v1 と 2.0.x からあるファイルは、形式を変えていません。
- 2.0.x は `%APPDATA%\A2DPWB` を使っていました。3.0.0 は初回起動時にそのフォルダーの名前を変え、ファイルを上の表のフォルダーに振り分けます。

## ビルドシステム {#build-system}

- **Cargo** でプログラムをビルドします。CMake は不要です。
  - 各 `-sys` クレートが、`build.rs` で `extern/` の git サブモジュールにある C ライブラリを MSVC でコンパイルします。
  - CMake でビルドするのは、開発者向けツールの `tools/a2dp_decode` だけです。
- **TypeScript の型**（サードパーティのツール向け）: `cargo test -p ipc export_bindings` が Rust の型から IPC プロトコルの TypeScript の型を生成し、`crates/platform/ipc/bindings` に出力します。
- **言語ファイル**（`app/lang/*.json`）: ウィンドウとコアのトレイメニューの両方で使います。
- **リリース**: `installer/build-release.ps1` が、インストーラー（Inno Setup、`installer/BlueCaster.iss`）、ポータブル zip、シンボルの zip、更新用のマニフェストを作成します。macOS では、`packaging/macos/build-bundle.sh` がアプリバンドルと `.dmg` を作成します。Linux では、`packaging/linux/build-deb.sh` が 2 つの Debian パッケージを作成します。`bluecaster-core` にはコアとそのヘルパー、`bluecaster` にはウィンドウが入っています。デスクトップのないコンピューターに必要なのは `bluecaster-core` だけです。[ビルド](building)を参照してください。

## 重要な注意事項 {#important-considerations}

- **アダプターの互換性**: Realtek（最も検証済み）、CSR、Intel、Broadcom、MediaTek など（[検証済みの機器](hardware)）。
  - Realtek のアダプターと、ブートローダーモードの Intel のアダプターは、起動時にファームウェアのアップロードが必要です。
  - 一部のアダプターは、ファームウェアによって出せるビットレートが制限されます。
  - Bluetooth 5.0 以上の USB アダプターは、一般に LDAC で安定して動作します。
- **2 つ目のアダプターを推奨**: Windows には内蔵の Bluetooth を残し、BlueCaster には専用の USB アダプターを使います。
- **自動のコーデック選択の優先順位**（音質順、issue #86）: LHDC V5 > LDAC > aptX Adaptive > Opus > aptX HD > aptX > aptX LL > AAC > SBC XQ > SBC。
  - FastStream、Opus 05、SSC は、選んだときだけ使います。
