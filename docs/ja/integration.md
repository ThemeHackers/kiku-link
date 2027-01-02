---
title: 連携（IPC）
layout: default
parent: ホーム
nav_order: 2.7
---

# 連携（IPC）
{: .no_toc }

サードパーティのツールは、BlueCaster のコアと通信して次のことができます。

- ストリームの状態の表示
- プロファイルの開始と停止
- 音量の設定
- BlueCaster の Bluetooth リンクを通した、ヘッドホン自身のサービスの利用

こうしたツールは[連携するツール](works-with)に載せています。

{: .warning }
> プロトコルは、バージョン間で変わる可能性があります。仕様の正となるのは [`crates/platform/ipc/src/protocol.rs`](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/crates/platform/ipc/src/protocol.rs) と、そこから生成した [`crates/platform/ipc/bindings`](https://github.com/SeiyaFunaokaJP/BlueCaster/tree/main/crates/platform/ipc/bindings) の TypeScript の型です。

## 目次
{: .no_toc .text-delta }

1. TOC
{:toc}

## 接続 {#connecting}

コア（`bluecaster-core.exe`）は、ウィンドウを開いているかどうかにかかわらず、BlueCaster の実行中は常に動いています。Windows では、コアは実行しているユーザー用の名前付きパイプで待ち受けます。Linux と macOS では、代わりに [Unix ドメインソケット](#socket)で待ち受けます。

パイプの名前は次のとおりです。

```
\\.\pipe\bluecaster-<user SID>
```

- `<user SID>` はログオンしているユーザーの SID 文字列（`S-1-5-21-...`）で、`whoami /user` などで確認できます。
- コアとパイプはユーザーごとにあります。パイプの DACL はそのユーザーだけを許可し、リモートのクライアントは拒否します。
- パイプはバイトモードです。
- 複数のクライアントが同時に接続できます（BlueCaster のウィンドウもその 1 つです）。
- コアが動いているかどうかは、コアの mutex ではなくパイプで確認してください。パイプがなければ、コアは動いていません。
- `BLUECASTER_INSTANCE=<name>` を付けて起動した開発ビルドは、代わりに `\\.\pipe\bluecaster-<SID>-<name>` で待ち受けます。そのため、インストール済みの BlueCaster と同時に動かせます。

{: .note }
2.0.x までは、パイプの名前は `\\.\pipe\a2dpwb-<user SID>` でした。BlueCaster 3.0.0 は **両方** の名前で待ち受け、古い名前でも 3.0.0 のリリース後少なくとも 6 か月は待ち受けます。クライアントはまず `bluecaster-<user SID>` を試し、見つからなければ古い名前を使ってください。プロトコルのバージョンは 1 のままです。

### Linux と macOS のソケット {#socket}

Linux と macOS への対応は実験的なものです。コアは `bluecaster-core` で起動し、`bluecaster-core --quit` で終了します。コアは、Unix ドメインのストリームソケットで待ち受けます。

| システム | パス |
|:-------|:-----|
| Linux | `$XDG_RUNTIME_DIR/bluecaster/core.sock` |
| `XDG_RUNTIME_DIR` がない Linux | `<settings folder>/run/core.sock` |
| macOS | `<settings folder>/run/core.sock` |

- 設定フォルダー（settings folder）は、Linux では `~/.config/bluecaster`（または `$XDG_CONFIG_HOME/bluecaster`）、macOS では `~/Library/Application Support/BlueCaster` です。`BLUECASTER_CONFIG_DIR` を設定すると、どちらのシステムでもその値が優先されます。
- フレーム、ハンドシェイク、リクエストは Windows と同じです。Windows 専用の機能のリクエストにはエラーが返ります。
- 接続できるのは、同じユーザーとして動いているプログラムだけです。フォルダーのモードは `0700`、ソケットのモードは `0600` です。コアは、各クライアントのユーザー ID も確認します。
- コアが動いているかどうかは、ソケットに接続して確認してください。コアがクラッシュするとソケットファイルが残ることがあるため、ファイルがあるだけではコアが動いているとは限りません。
- `BLUECASTER_INSTANCE=<name>` を付けて起動したコアは、同じフォルダーの `core-<name>.sock` で待ち受けます。

### サービスのパイプ {#the-service-pipe}

BlueCaster サービスは、サインイン画面で Bluetooth のキーボードとマウスを使えるようにする、開発者モードの試作機能です。サービスをインストールした PC では、コアは Windows サービスとして動きます。この場合、ユーザーごとのパイプはありません。代わりに、コアはすべてのユーザーに共通のパイプを 1 つ提供します。

```
\\.\pipe\bluecaster-service
```

#### パイプを見つけて開く {#finding-and-opening-the-pipe}

- まず `bluecaster-<user SID>` を試し、見つからなければ `bluecaster-service` を試してください。
- サービスは古い名前のパイプを提供しません。
- フレーム、ハンドシェイク、リクエストは、どちらのパイプでも同じです。
- パイプは `GENERIC_READ | FILE_WRITE_DATA` だけで開いてください。パイプのモードを変える場合は、`FILE_WRITE_ATTRIBUTES` を加えます。

{: .warning }
サービスのパイプは、`GENERIC_WRITE` を要求するクライアントを拒否します。`GENERIC_WRITE` には、パイプの別のインスタンスを作成する権限（`FILE_CREATE_PIPE_INSTANCE`）が含まれるためです。Python の `open(..., "r+b")` は `GENERIC_WRITE` を要求するので、代わりに `CreateFileW` を使ってください（`ctypes` 経由など）。

#### 接続先を確認する {#checking-the-server}

接続先が本当に BlueCaster かどうかは、パイプのサーバープロセス ID（`GetNamedPipeServerProcessId`）と `BlueCaster` サービスのプロセス ID（`QueryServiceStatusEx`）を比べて確認してください。サービスが停止している間は、別のプログラムが同じ名前のパイプを作成できます。

#### 動作が異なるリクエスト {#requests-that-behave-differently}

| エラー | 返るとき | 対処 |
|:--|:--|:--|
| `ipc.needs_admin` | 開発者モード、アダプターのドライバー、キーボードとマウスの追加など、PC 全体に関わる変更のリクエスト。ツールから管理者の承認を与えることはできない | BlueCaster のウィンドウで変更するよう、ユーザーに依頼する。BlueCaster のウィンドウが Windows に承認を求める |
| `ipc.not_in_service` | コアがサービスとして動いているときの一部のリクエスト。`app.quit` もその 1 つ（キーボードとマウスを使えるように、サービスは動き続ける必要があるため） | 代わりに `app.close` を使う。`app.close` はストリーミングを止め、BlueCaster のウィンドウとトレイのアイコンを閉じる |

### フレーム {#frames}

メッセージは、どちらの方向も 1 つのフレームで送ります。

1. JSON の長さ（**u32 リトルエンディアン**）
2. JSON（UTF-8）

4 MiB を超えるフレームは拒否されます。

### ハンドシェイク {#handshake}

1. クライアントは、接続してから 5 秒以内に `hello` を送ります。
   ```json
   {"type": "hello", "protocol": 1, "client": "mytool/1.2.0"}
   ```
   `client` には任意の名前とバージョンを指定します。この値はコアのログに記録されます。
2. コアは `welcome` で応答します。プロトコルのバージョンが違う場合や hello がない場合は、`reject` で応答してパイプを閉じます。
   ```json
   {"type": "welcome", "protocol": 1, "server": "bluecaster-core/3.1.9", "features": ["rfcomm", "media_button", "tool_controls", ...]}
   {"type": "reject", "reason": "protocol 2 not supported (core speaks 1)"}
   ```
3. コアは準備が整うと、状態全体を含む `snapshot` を送り、その後は `event` を送ります。コアの起動直後は、`snapshot` が届くまでに数秒かかることがあります。リクエストは `snapshot` を受け取ってから送ってください。

プロトコルのバージョンは完全に一致する必要があります。互換性を保った機能の追加は、バージョンではなく `features` で通知します（[互換性](#compatibility)を参照）。

```mermaid
sequenceDiagram
    participant C as クライアント
    participant B as bluecaster-core
    C->>B: hello (protocol 1)
    alt プロトコルが一致
        B-->>C: welcome (features)
        B-->>C: snapshot (状態すべて、rev)
        loop 接続中（順不同）
            B-->>C: event (rev + 1)
            C->>B: request (id)
            B-->>C: response (同じ id)
        end
        B-->>C: bye (コアの終了時)
    else プロトコルが違う、または 5 秒以内に hello がない
        B-->>C: reject, パイプを閉じる
    end
```

## 状態とイベント {#state-and-events}

```json
{"type": "snapshot", "rev": 41, "state": {"adapter": {...}, "devices": [...], "stream": {...}, "profiles": [...], "active_profile": "WH-1000XM5", "settings": {...}, ...}}
{"type": "event", "rev": 42, "event": {"kind": "stream", "value": {"state": "streaming", "profile": "WH-1000XM5", "info": {"codec": "ldac", "bitrate_kbps": 990, ...}, "volume": 80, ...}}}
```

クライアントが独自に状態を管理する必要はありません。最後に受け取ったスナップショットを保持し、イベントのたびにそれに反映します。状態のイベントは、それぞれスナップショットの **ある部分を丸ごと置き換えます**。

| イベントの `kind` | 置き換えるもの |
|:--|:--|
| `adapter` | `adapter` |
| `devices` | `devices` |
| `scanning`、`le_scanning` | `scanning`、`le_scanning` |
| `stream` | `stream`（状態、メッセージ、プロファイル、コーデックの情報、音量、バッテリー） |
| `profiles` | `profiles` と `active_profile` |
| `settings` | `settings` |
| `update` | `update` |
| `capture` | `capture` |
| `hid_check` | `hid_checks` と `hid_rolled_back` |
| `v1_running`、`verbose`、`crashes`、`works_report`、`hotkeys_failed`、`tray`、`tray_menu`、`audio_endpoints`、`outputs`、`outputs_channel`、`sink`、`le_sink`、`pc_link`、`gaia`、`rate_test`、`hid_devices`、`hid_candidates`、`hid_passkey`、`hid_health` | 同じ名前のフィールド |

- `stream.state` は `idle`、`connecting`、`streaming`、`reconnecting`、`error` のいずれかです。
- その理由は、`stream.message` が[メッセージキー](#errors-and-messages)で示します。
- 状態のイベントは、購読しなくてもすべてのクライアントに届きます。
- イベントは何かが変わったときにだけ届くので、長い間何も届かないこともあります。

### 使用中のアダプター {#the-active-adapter}

`adapter.active` は、BlueCaster が使用中の USB アダプターです。アダプターを開いていないとき（最初のスキャンや接続の前、Bluetooth の再起動中）は `null` になります。

```json
"active": {"display_name": "RTL8761BU (0x2357:0x0604)", "windows_name": "TP-Link UB500 Adapter", "vid": 9047, "pid": 1540, "vendor": "Realtek", "chip": "RTL8761BU", "bt_version": "5.1"}
```

- `vid` と `pid` は数値です。
- `windows_name`、`chip`、`bt_version` は `null` になることがあります。
- `chip` がわかるのは Realtek のアダプターだけです。

### コーデックの一覧 {#codec-catalogue}

`codec_catalogue` は、コアが持つコーデックの一覧です。BlueCaster のコーデックカード 1 枚につき 1 件あります。コアの実行中に変わることはないため、イベントはありません。古いコアはこのフィールドを送りません。

```json
{"id": "lhdcv5", "codec": "lhdcv5", "name": "LHDC V5", "built_in": true, "developer": false, "auto": true, "qualities": [{"id": "hq", "kbps": "1000", ...}, ...], "abr": true, "rates": [0, 44100, 48000, 96000, 192000], "depths": [0, 16, 24], "options": [{"key": "lhdcv5_low_latency", "kind": "bool"}], ...}
```

- `id` は、プロファイルの `codec_settings` と `codec_order` で使うカードのキーです。
- `codec` は、プロファイルの `codec` に指定する値です。`id` と異なるのは、aptX Adaptive の低遅延モードである `aptxadll` だけです（`codec` は `aptxad`、プロファイルの `quality` は `ll`）。
- このビルドで送信できないコーデックは、`built_in` が `false` になります。`developer` は、開発者モードが必要なコーデックを示します。
- `rates` と `depths` の `0` は「自動」を表します。
- `options` は、そのコーデック固有の設定の一覧です。キーは、プロファイルとその `codec_settings` の各項目で使われます。

### リビジョン {#revisions}

- 状態のイベントは、どれも次のリビジョン（`rev` + 1）を持ちます。
- 番号が飛んだ場合はイベントを取りこぼしています。`state.snapshot` を送って新しいスナップショットを取得してください。
- クライアントの読み取りが遅すぎる場合も、コアは要求を待たずに新しい `snapshot` を送ります。
- 状態以外のイベント（`link`、`log`、`receiver`、`rfcomm_data`、`rfcomm_closed`、`gatt_notification`、`gatt_closed`、`media_button`、`notification`、`ui_close`）は現在のリビジョンを持ち、リビジョンを進めません。

コアは終了時にイベント `bye` を送り、パイプを閉じます。

`ui_close` は、BlueCaster のウィンドウに閉じるよう求めるイベントです。コアはサービスとして動き続けます。ツールはこのイベントを無視して構いません。

`notification` は、BlueCaster のウィンドウが macOS の通知として表示するメッセージを伝えるイベントです。ツールはこのイベントを無視して構いません。

## リクエスト {#requests}

```json
{"type": "request", "id": 7, "method": "stream.start", "params": {"profile": "WH-1000XM5"}}
{"type": "response", "id": 7, "result": null, "error": null}
```

- `id` はクライアントが決める任意の数値です。レスポンスにも同じ `id` が入ります。
- リクエストは並行して処理されるので、レスポンスがリクエストと違う順番で届くことがあります。
- パラメーターのないメソッドでは `params` を省きます。
- 状態を変えるリクエストには、変更が完了してから応答します。その変更はイベントでも届きます。
- クライアントは、レスポンスではなくイベントをもとに状態を表示してください。

### エラーとメッセージ {#errors-and-messages}

```json
{"type": "response", "id": 8, "result": null, "error": {"code": "rfcomm.not_connected", "message": {"key": "ipc.error.rfcomm_not_connected", "args": []}}}
```

- `code` はプログラム向けの値です（`adapter.driver_missing`、`app.streaming`、...）。
- `message` は BlueCaster の言語ファイル（[`app/lang`](https://github.com/SeiyaFunaokaJP/BlueCaster/tree/main/app/lang)）の翻訳キーと printf 形式の引数です。状態に含まれるステータスのテキストも同じ形式です。
- ツールは、言語ファイルでキーを引いても、コードに応じて独自のテキストを表示しても構いません。

### メソッド {#methods}

ツール向けのメソッド:

| メソッド | パラメーター | 結果 |
|:--|:--|:--|
| `state.snapshot` | -- | `Snapshot` |
| `stream.start` | `profile` | `null`。実行中のストリームがあれば先に止める |
| `stream.stop` | -- | `null` |
| `stream.set_volume` | `volume`（AVRCP の絶対音量 0-127） | `null` |
| `stream.volume_step` | `delta`（-127～127） | 新しい音量。[簡易操作](#quick-controls)を参照 |
| `profile.set_active` | `name` | `null` |
| `profile.set_headset_mic` | `name`（省略可）、`mode`（`off`、`auto`、`on`） | `null`。[簡易操作](#quick-controls)を参照 |
| `profile.set_mic_muted` | `name`（省略可）、`muted`（bool） | `null`。[簡易操作](#quick-controls)を参照 |
| `profile.set_media_eq` | `name`（省略可）、`enabled`（bool） | `null`。[簡易操作](#quick-controls)を参照 |
| `device.scan` | `seconds`（3-600） | `Device[]`。`devices` イベントとしても届く |
| `device.scan_stop` | -- | `null`。実行中の `device.scan` が応答を返す |
| `audio.devices` | -- | `AudioDevice[]`（キャプチャのソース） |
| `diag.subscribe` | `logs`（レベルまたは `null`）、`link`（bool）、`receiver`（bool、省略可） | `null`。この接続への `log` / `link` / `receiver` イベントの送信を開始または停止する |
| `diag.info` | `{"mask": bool}`（省略可） | `DiagInfo`（「診断情報をコピー」のテキスト） |
| `rfcomm.open`、`rfcomm.send`、`rfcomm.close` | [RFCOMM パススルー](#rfcomm-passthrough)を参照 | |
| `gatt.devices`、`gatt.open`、`gatt.read`、`gatt.write`、`gatt.subscribe`、`gatt.close` | [GATT パススルー](#gatt-passthrough)を参照 | |

{: .note }
`diag.subscribe` では毎回 `logs` と `link` の両方を送ってください。呼び出すたびに両方が設定されるため、`logs` を省くとログのイベントはオフになります。

設定を 1 つだけ変えるときは、`profile.save` や `settings.set` ではなく[簡易操作](#quick-controls)を使ってください。

#### 注意して使うメソッド {#use-with-care}

BlueCaster のウィンドウが使う次のメソッドは、ツールでは注意して使ってください。

- `profile.save` / `profile.delete`
- `settings.set`: 設定を **すべて** 置き換えます。最新の `settings` に変更を加えて送ってください。一部だけのオブジェクトは決して送らないでください。
- `device.forget` / `device.rename`
- `adapter.*`:
  - `adapter.assign_winusb`、`adapter.assign`、`adapter.restore_driver`、`adapter.repair` は UAC の確認を出します。
  - 開発者モードのチップのツールである `adapter.probe` と `adapter.run_script` は、Bluetooth スタックを止めます。
- `app.quit`

#### ウィンドウ専用のメソッド {#window-only-methods}

上に挙げていないメソッドは、すべてウィンドウ自身の画面のためのもので、予告なく変わることがあります。たとえば、次のメソッドです。

- ほかの `stream.*` と `settings.*`
- ほかの `device.*`（`device.import_windows_pairings` は UAC の確認を出します）
- ほかの `audio.*`、`diag.*`、`app.*`
- `auracast.*`、`outputs.*`、`measure.*`、`hid.*`、`receiver.*`

パラメーターと結果を含む全一覧は、`protocol.rs` の `Method` 列挙型にあります。

## RFCOMM パススルー {#rfcomm-passthrough}

`welcome.features` に `"rfcomm"` があるとき（2.0.2-beta.10 以降）に使えます。RFCOMM パススルーを使うと、ツールは BlueCaster の既存のリンクを通して、ヘッドホン自身の RFCOMM サービス（メーカーの操作アプリ: バッテリー、ノイズコントロール、EQ）を利用できます。BlueCaster 経由で接続したヘッドホンは、Windows 自身からは見えません。

```mermaid
sequenceDiagram
    participant C as クライアント
    participant B as bluecaster-core
    participant H as ヘッドホン
    C->>B: rfcomm.open (address, uuid)
    B->>H: RFCOMM チャネルを開く
    B-->>C: channel_id, mtu
    loop チャネルが開いている間
        C->>B: rfcomm.send (channel_id, data)
        B->>H: データ（1 フレーム最大 mtu）
        H-->>B: データ
        B-->>C: rfcomm_data (channel_id, data)
    end
    C->>B: rfcomm.close (channel_id)
```

### チャネルを開く {#opening-a-channel}

`rfcomm.open {address, uuid}` → `{channel_id, mtu}`

- `address` は配信中のデバイスである必要があります。コアがこのために接続やペアリングを行うことはありません（`rfcomm.not_connected`）。
- `uuid` は 128 ビットの完全な UUID か、Bluetooth のベース UUID 上の 16 ビットの `"xxxx"` です。
- ほかの open の処理を待つ場合も、応答は 20 秒以内に返ります。少なくとも 25 秒は待ってください。
- エラー: `rfcomm.not_connected`、`rfcomm.service_not_found`、`rfcomm.service_reserved`、`rfcomm.open_failed`、`rfcomm.busy`。
- ヘッドセットとハンズフリーのサービス（`1108`、`1112`、`111E`、`111F`）は、どちらの UUID の形式で指定しても `rfcomm.service_reserved` で拒否されます。BlueCaster がヘッドセットマイクに使うためです。
- RFCOMM パススルーには Classic（A2DP）の接続が必要です。LE Audio で接続したデバイスでは、`rfcomm.open` は常に `rfcomm.not_connected` を返します。こうしたデバイスには [GATT パススルー](#gatt-passthrough)を使ってください。
- 多くのヘッドホンは、制御用のサービスに 1 つのクライアントしか接続できません。クライアントがヘッドホンへのチャネルを開くと、BlueCaster は自身の制御用チャネルを閉じます。クライアントのパイプ接続が終わると、BlueCaster はこのチャネルを開き直します。
- クライアントがヘッドホンを制御している間、BlueCaster には、ヘッドホンがクライアントに報告したノイズコントロール、イコライザー、マルチポイントの設定が表示されます。ユーザーは BlueCaster でこれらの設定を変更できません。

### 送信と受信 {#sending-and-receiving}

`rfcomm.send {channel_id, data}` → `null`

- `data` は base64（標準、パディングあり）で、1 リクエストあたり最大 64 KiB です。
- コアはデータをリクエストの順に、最大 `mtu` のフレームで送ります。
- エラー: `rfcomm.no_channel`、`rfcomm.busy`（キューがいっぱいで、送信されていない）、`rfcomm.timeout`（送信されたかどうか不明。再送せず、チャネルを開き直してください）。
- 受信したデータは、`rfcomm_data` イベント `{channel_id, data}` として、そのチャネルを開いた接続にだけ届きます。

{: .warning }
ファームウェアの更新など、大量のデータはゆっくり送ってください。チャネルは音声と同じ無線リンクを使うため、大量のデータを速く送ると音が途切れることがあります。

### チャネルを閉じる {#closing-a-channel}

`rfcomm.close {channel_id}` → `null`。それまでに送ったデータの送信が終わってから応答します。`rfcomm_closed` は届きません。

チャネルは、パイプの接続が終わったときにも閉じます。また、`rfcomm_closed` イベント `{channel_id, reason}` とともに閉じることもあります。

| `reason` | 意味 |
|:--|:--|
| `remote` | デバイスがチャネルを閉じた、またはリンクが切れた |
| `disconnected` | A2DP の接続が終わった |
| `stopped` | Bluetooth スタックが停止した |
| `overflow` | クライアントが 1 MiB を超える受信データを読まずに残した |

## GATT パススルー {#gatt-passthrough}

`welcome.features` に `"gatt"` があるときに使えます。RFCOMM パススルーが Classic のデバイスで行うことを、GATT パススルーは LE のデバイスで行います。ツールは、BlueCaster がすでに持っている LE リンクを通して、ヘッドホン自身の GATT サービス（例: Qualcomm GAIA、`00001100-d102-11e1-9b23-00025b00a5a5`）を利用できます。

利用できるのは、ベンダーのサービスだけです。128 ビットの UUID と、`FD00`～`FFFF` のメンバー UUID（例: Fast Pair、`FE2C`）が該当します。Bluetooth SIG の標準サービス（LE Audio、バッテリー、デバイス情報など、`FD00` 未満の 16 ビット UUID）と補聴器のサービス（`FDF0`）は、BlueCaster 専用です。これらを指定すると、`gatt.open` は `gatt.service_reserved` で拒否します。**開発者 > ツール > GAIA** など、BlueCaster 自身のツールがその時点で使っているベンダーのサービスも、同じように拒否されます。

UUID は `rfcomm.open` と同じ形式で指定します。コアは、小文字の 128 ビットの完全な UUID で応答します。

### デバイスとサービスを見つける {#finding-the-device-and-its-services}

`gatt.devices` → `GattDevice[]`: BlueCaster に接続している LE デバイスの一覧です。各デバイスは `{address, name, services}` の形式です。`services` には `gatt.open` で開けるサービスが入り、サービスごとにキャラクタリスティック `{uuid, properties}` が含まれます。`properties` の値は、`read`、`write`、`write_without_response`、`notify`、`indicate` の組み合わせです。

LE Audio で接続したイヤホンは、左右で 1 台ずつ、2 台のデバイスになります。ベンダーのサービスは、片方だけにある場合も、両方にある場合もあります。

### セッションを開く {#opening-a-session}

`gatt.open {address, service}` → `{session_id, characteristics}`

- `address` は、BlueCaster に接続している LE デバイス（`gatt.devices`）である必要があります。コアがこのために接続やペアリングを行うことはありません（`gatt.not_connected`）。
- エラー: `gatt.not_connected`、`gatt.service_not_found`、`gatt.service_reserved`。

### 読み取り、書き込み、通知 {#reading-writing-and-notifications}

`characteristic` には、セッションの `characteristics` にあるキャラクタリスティックの UUID を指定します。各リクエストには、デバイスが応答してから応答します。同じ接続のリクエストは、順番に処理されます。

| メソッド | パラメーター | 結果 |
|:--|:--|:--|
| `gatt.read` | `session_id`、`characteristic` | `{data}`（base64）。長い値も全体を読み取る |
| `gatt.write` | `session_id`、`characteristic`、`data`（base64、最大 512 バイト）、`without_response`（bool、省略可） | `null`。デバイスが応答する Write Request を送る。`without_response` を指定すると Write Command を送る（最大で ATT MTU - 3 バイト） |
| `gatt.subscribe` | `session_id`、`characteristic` | `null`。通知（notification）をオンにする。indication だけに対応するキャラクタリスティックでは、indication をオンにする |
| `gatt.close` | `session_id` | `null`。`gatt_closed` は届かない |

- 通知は、`gatt_notification` イベント `{session_id, characteristic, data}` として、そのセッションを開いた接続にだけ届きます。
- エラー: `gatt.no_session`、`gatt.no_characteristic`、`gatt.failed`（デバイスの ATT エラー。例: `0x03` 書き込み不可）、`gatt.timeout`（時間内に応答がなく、リクエストが完了したかどうか不明）、`gatt.bad_request`。
- `gatt.close` のあとも、デバイス側の通知はオンのままです。コアがクライアントへの転送を止めます。
- 2 つのクライアントが同じサービスを開いた場合は、どちらにもそのサービスの通知がすべて届きます。

{: .warning }
RFCOMM と同じく、LE リンクは音声も運びます。大量のデータはゆっくり送ってください。

### セッションの終了 {#end-of-a-session}

セッションは、パイプの接続が終わったときにも終了します。また、`gatt_closed` イベント `{session_id, reason}` とともに終了することもあります。

| `reason` | 意味 |
|:--|:--|
| `disconnected` | デバイスとの LE リンクが切れた |
| `stopped` | Bluetooth スタックが停止した |
| `overflow` | クライアントが 1 MiB を超える通知を読まずに残した |

## ヘッドホンのボタン {#headphone-buttons}

`welcome.features` に `"media_button"` があるときに使えます。ヘッドホンのボタンが押されたときと離されたときに、すべてのクライアントに `media_button` イベントが届きます。購読は不要です。

```json
{"type": "event", "rev": 42, "event": {"kind": "media_button", "value": {"button": "play", "pressed": true, "le_audio": false}}}
```

| フィールド | 値 |
|:--|:--|
| `button` | `play`、`pause`、`stop`、`next`、`previous`、`fast_forward`、`rewind`、`volume_up`、`volume_down`、`mute` のいずれか。それ以外のボタンは通知されない |
| `pressed` | ボタンが押されたときは `true`、離されたときは `false`。LE Audio のヘッドホンは、押したときだけ通知する |
| `le_audio` | LE Audio のヘッドホンから届いたイベントでは `true` |

- ヘッドホンは、再生中かどうかを自分で判断して `play` か `pause` を送ります。この判断は最新でないことがあります。再生と一時停止を切り替えるだけなら、両方を同じように扱ってください。
- BlueCaster は、再生/一時停止、次へ、前へ、停止をこれまでどおりメディアキーとして Windows に渡します。Linux では、これらのボタンでメディアプレーヤーを直接操作します。macOS には、ボタンの操作をまだ渡しません。ツールがボタンを自分で処理する場合は、**オーディオデバイス > オーディオデバイスのボタンで再生を操作** をオフにするようユーザーに案内してください。この設定がオフでもイベントは届きます。

## 簡易操作 {#quick-controls}

`welcome.features` に `"tool_controls"` があるときに使えます。どのメソッドも設定を 1 つだけ変えるので、ツールがプロファイル全体を送る必要はありません。

これらのメソッドに互換性のない変更を加えるときは、`"tool_controls"` を新しい機能名に置き換えます。これにより、ツールはコアが対応しているバージョンを判別できます。

### すべての簡易操作に共通 {#for-every-quick-control}

- `name` は保存済みのプロファイルの名前です。省略すると、ストリーミング中のプロファイルが対象になります。何もストリーミングしていなければ、アクティブなプロファイルが対象です。
- 存在しない名前を指定すると `profile.not_found` が返ります。
- 変更はプロファイルに保存され、BlueCaster のウィンドウで変えたときと同じようにストリームに反映されます。すべてのクライアントに `profiles` イベントが届きます。
- 今と同じ値を送っても何も変わりません。

### マイク {#microphone}

- `profile.set_headset_mic` は、ウィンドウにあるマイクのモードボタンと同じように動きます。
  - `off` は、モードをそのままにしてマイクをミュートします。
  - `auto` と `on` は、そのモードに切り替えてミュートを解除します。
  - 開発者モードがオフのとき、`on` には `developer.off` が返ります。
- `profile.set_mic_muted` は、モードを変えずにヘッドセットマイクをミュートまたはミュート解除します。
- マイクの 2 つのメソッドは、そのデバイスのヘッドセットマイクが設定されるまで `profile.no_mic_output` を返します。
- デバイスの接続中は、マイクの 2 つのメソッドは `stream.busy` を返します。

### イコライザーと音量 {#eq-and-volume}

- `profile.set_media_eq` は、ストリームを再接続せずに再生用のイコライザーをオンまたはオフにします。イコライザーのポイントはそのまま残ります。
- `stream.volume_step` はヘッドホンの音量を `delta` だけ変え、新しい音量（0-127）を返します。
  - 基準は、ヘッドホンが最後に通知した音量です。
  - 何もストリーミングしていないとき、またはヘッドホンがまだ音量を通知していないときは、`stream.volume_unknown` が返ります。
  - `delta` が -127～127 の範囲外なら、`stream.bad_volume_step` が返ります。

## 互換性 {#compatibility}

- **機能。** 追加された機能を使う前に、`welcome.features` を確認してください。2.0.2-beta.10 より前のコアには、このフィールドがありません。
- **不明なリクエスト。** コアが解釈できないリクエスト（不明なメソッド、不正なパラメーター）には、エラー `ipc.bad_request` で応答し、接続は開いたままにします。
  - 2.0.2-beta.10 より前のコアは、代わりに接続を閉じます。
  - それ以外の解釈できないフレームを受け取った場合は、接続を閉じます。
- **起動中のリクエスト。** `snapshot` が届くまでの間、待機させておけるリクエストは、クライアントごとに最大 16 件、合計 256 KiB までです。それを超えるリクエストには、コアがエラー `ipc.busy` で応答します。1 件で 256 KiB を超えるリクエストはこのエラーにはならず、コアの起動が完了してから応答します。
- **新しいフィールド。** コアは、状態やイベントに今後もフィールドを追加します。
  - 不明なフィールドは無視し、それを理由にメッセージを拒否しないでください。
  - イベントの種類も同じように追加されます。知らない `kind` のイベントは読み飛ばしてください。
- **3.0.0 での名前の変更**（[#193](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/193)）:
  - コアは 3.0.0 のリリース後も少なくとも 6 か月は、同じプロトコルで `\\.\pipe\a2dpwb-<SID>` でも待ち受けます。廃止する際は、事前にリリースノートで告知します。
  - コアの mutex は `Local\BlueCaster_Core` になります。同じ期間は `Local\A2DPWB_v2_Core` も保持し、両方の廃止は同時に告知します。

## 例 {#example}

ストリームの状態を表示し、その変化を追跡する最小限の Python クライアント（標準ライブラリのみ）:

```python
import json, struct, subprocess

sid = subprocess.run(["whoami", "/user", "/fo", "csv", "/nh"],
                     capture_output=True, text=True).stdout.strip().split(",")[1].strip('"')
pipe = open(rf"\\.\pipe\bluecaster-{sid}", "r+b", buffering=0)

def send(msg):
    b = json.dumps(msg).encode()
    pipe.write(struct.pack("<I", len(b)) + b)

def read_exact(n):
    buf = b""
    while len(buf) < n:
        chunk = pipe.read(n - len(buf))
        if not chunk:
            raise EOFError
        buf += chunk
    return buf

def recv():
    (n,) = struct.unpack("<I", read_exact(4))
    return json.loads(read_exact(n))

send({"type": "hello", "protocol": 1, "client": "example/0.1"})
welcome = recv()
assert welcome["type"] == "welcome", welcome
snap = recv()
print("stream:", snap["state"]["stream"]["state"])
while True:
    m = recv()
    if m["type"] == "event" and m["event"]["kind"] == "stream":
        s = m["event"]["value"]
        print("stream:", s["state"], (s.get("info") or {}).get("codec"))
    elif m["type"] == "event" and m["event"]["kind"] == "bye":
        break
```

Linux と macOS では、パイプを開く代わりにソケットに接続します。例のほかの部分は同じです。

```python
import os, socket, sys

runtime = os.environ.get("XDG_RUNTIME_DIR", "")
if sys.platform == "darwin":
    path = os.path.expanduser("~/Library/Application Support/BlueCaster/run/core.sock")
elif os.path.isabs(runtime):
    path = os.path.join(runtime, "bluecaster", "core.sock")
else:
    path = os.path.expanduser("~/.config/bluecaster/run/core.sock")
sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
sock.connect(path)
pipe = sock.makefile("rwb", buffering=0)
```

インストール済みの BlueCaster に影響を与えずにツールを試すには、`BLUECASTER_INSTANCE` と `BLUECASTER_CONFIG_DIR` を設定して開発ビルドを実行し（[ビルド](building)を参照）、そのパイプまたはソケットに接続してください。
