---
title: ビルド
layout: default
parent: ホーム
nav_order: 3
---

# ソースからビルド
{: .no_toc }

## 目次
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## 必要なもの {#requirements}

- **Rust**。[rustup](https://rustup.rs/) で入れます。このプロジェクトで使うバージョン（`rust-toolchain.toml` で指定）は、初回ビルド時に自動でインストールされます
- **Visual Studio 2022 以降**（Build Tools でも可）と「C++ によるデスクトップ開発」ワークロード。C のライブラリ（BTstack、コーデック）を MSVC でコンパイルするために必要です
- **Git**（サブモジュールの取得）
- `build.ps1` / `build.bat` 用に **PowerShell 7**（`pwsh`。`winget install Microsoft.PowerShell`）
- チェック（`tools/check_lang.py`）と[エミュレーターテスト](#emu)用に **Python 3.11 以降**
- **ARM64 版をビルドするとき**:
  - Visual Studio のコンポーネント「MSVC v143 - VS 2022 C++ ARM64 ビルド ツール」
  - x64 の PC では、さらに「Windows 用 C++ Clang コンパイラ」。rustls の `ring` が ARM64 のコードを clang でアセンブルするためです。`installer/build-release.ps1` は Visual Studio の clang を自動で見つけます。

## クイックビルド {#quick-build}

```bash
git clone --recursive https://github.com/SeiyaFunaokaJP/BlueCaster.git
cd BlueCaster
pwsh ./build.ps1
```

エクスプローラーで `build.bat` をダブルクリックしても同じです。`build.bat` は `build.ps1` を実行し、指定したスイッチをそのまま渡します（`build.bat -Test`）。スイッチを付けない場合、コンソールウィンドウは何かキーを押すまで開いたままです。

`build.ps1` は、3 つのプログラムを `target/release/` に作成します。

| プログラム | 役割 |
|:--------|:-----|
| `bluecaster-core.exe` | 常駐するコア: Bluetooth、音声、トレイ。`bluecaster-core.exe --cli` を使うと、ウィンドウなしで配信できます |
| `bluecaster.exe` | ウィンドウ |
| `bluecaster-driver.exe` | WinUSB ドライバーの割り当てと復元を行う、管理者権限のヘルパー |

{: .note }
3 つのプログラムは同じフォルダーに置いてください。

### スイッチ {#switches}

| スイッチ | 動作 |
|:-------|:-------|
| `-Debug` | 開発プロファイル、`target/debug/` |
| `-Test` | [テスト](#tests)のチェックも実行（`check_layers.py` を除く） |
| `-Decoder` | デコーダーツールもビルド |
| `-Emu` | [エミュレーターテスト](#emu)も実行。`-Emu -Codecs sbc,ldac` で指定したコーデックだけをテスト |
| `-Release -Arch x64` または `-Release -Arch arm64` | リリーススクリプトだけを実行。[リリースパッケージ](#release-packages)を参照 |

**スクリプトを使わない場合**（`build.ps1` が実行するコマンド）:

```bash
cargo build --release -p bluecaster-core-exe -p bluecaster-driver -p bluecaster-ui
```

## Linux でのビルド {#linux}

Linux では、コマンドラインプログラムの `bluecaster-core` と、そのヘルパーの `bluecaster-hci-open` をビルドできます。ウィンドウはありません。Ubuntu 24.04 または Debian では、必要なパッケージをインストールしてからビルドします。

```bash
sudo apt install build-essential cmake pkg-config libpipewire-0.3-dev libclang-dev
cargo build --release -p bluecaster-core-exe -p bluecaster-hci-open
```

音声を取り込むテストには、`pipewire`、`pipewire-bin`、`wireplumber` パッケージも必要です。テストは、デスクトップのセッションとは別の、専用の PipeWire セッションで実行されます。

```bash
python3 tools/emu/pipewire_session.py cargo test -p audio-capture --test pipewire -- --test-threads 1
```

プログラムは `target/release/bluecaster-core --cli` で起動します。アダプターへのアクセスの設定と、送る音声の選び方は、[セットアップ](setup#linux)で説明しています。

## macOS でのビルド {#macos}

アプリには macOS 14.6 以降が必要です。Xcode のコマンドラインツール（`xcode-select --install`）と Rust をインストールしてからビルドします。

```bash
export MACOSX_DEPLOYMENT_TARGET=14.6
cargo build --release -p bluecaster-core-exe -p bluecaster-ui
```

`BlueCaster.app` を `.dmg` にまとめるには、cargo-about をインストールしてバンドル用スクリプトを実行します。

```bash
cargo install cargo-about --locked
sh packaging/macos/build-bundle.sh
```

`.dmg` は `target/dist` に保存されます。署名と、アプリを初めて開いたときの表示については、`installer/README.md` を参照してください。

## `--recursive` なしでクローン済みの場合 {#if-you-already-cloned-without---recursive}

```bash
git submodule update --init --recursive
```

- ライブラリを更新する pull のあとも、このコマンドを実行してください。
- `extern/` のライブラリが `extern/versions.txt` に記載されたコミットと異なると、ビルドは停止します。それでも別のバージョンでビルドする方法は、エラーメッセージに表示されます。

## プロジェクト構成 {#project-structure}

```
BlueCaster/
├── app/
│   ├── src/
│   │   ├── core/           bluecaster-core.exe: resident core, tray, IPC server, --cli
│   │   ├── ui/             bluecaster.exe: the window and the tray flyout (GPUI)
│   │   ├── driver/         bluecaster-driver.exe: WinUSB assign / restore (elevated)
│   │   └── hci-open/       bluecaster-hci-open: takes over a controller from the kernel (Linux)
│   ├── lang/               Localization (en.json is the source; tools/check_lang.py checks the others)
│   └── resources/          Icon and manifest
├── crates/                 Libraries, one folder per layer
│   ├── audio/              audio-capture, audio-render, audio-devices, audio-driver-proto, pcm-link, resample, test-signal
│   ├── codecs/             codec, codec-api, codec-sbc … codec-g722, a2dp-caps, a2dp-sink, aptx-adaptive (aptX Adaptive encoder), le-game-codec,
│   │                       sbc-voice-sys and the encoders' -sys crates
│   ├── processing/         pipeline, media-queue, le-stream, multi-output, chain-api, spatial-matrix, dsp, speaker-layout
│   ├── profiles/           le-audio, auracast, voice-link, lan-audio, hid-types, hid-input, input-helper, link-api, vendor-control
│   ├── stack/              bt-api, bt-config, bt-store, bt-host, btstack-sys, bt-stack-host, bt-stack, bt-engine, bt-proto
│   ├── transport/          bt-hci, bt-chips, hci-transport, driver-proto, driver-logic, driver-info, hci-open-proto, hci-socket-sys
│   ├── platform/           win-sys, mac-sys, linux-sys, os-api, os-host, ipc, service-trust, session-host, extern-version
│   ├── app/                core (bluecaster-core), ui-model and ui-host (the window's logic)
│   └── vendored/           nusb, gpui-pre-windows, accesskit-windows (patched third-party crates)
├── Cargo.toml              Cargo workspace
├── drivers/                BlueCaster's own Windows drivers, in development, each a separate workspace
│   ├── bluecaster-usb/     USB driver for the Bluetooth adapter
│   └── bluecaster-audio/   Virtual audio cable
├── installer/              Release script, Inno Setup script, updater notes (installer/README.md)
├── packaging/              Linux: udev rule and scripts for adapter access; macOS: app bundle script
├── compat/                 MSVC compatibility headers for the AOSP code
├── docs/                   Documentation (this site)
├── extern/                 Third-party C libraries (git submodules)
│   ├── btstack/            BTstack Bluetooth stack
│   ├── libldac/            AOSP LDAC encoder
│   ├── libopenaptx/        aptX / aptX HD / aptX LL encoder
│   ├── fdk-aac/            Fraunhofer AAC encoder
│   ├── lhdcv5-enc/         LHDC V5 encoder
│   ├── opus/               libopus (Opus encoder)
│   └── ssc-enc/            SSC encoder (Samsung Scalable Codec)
└── tools/
    ├── a2dp_decode/        bluecaster_decode: checks / decodes the media stream in an HCI capture (.pklg)
    ├── bluecaster-emu/     Virtual Bluetooth adapters for tests without hardware
    ├── bluecaster-emu-test/ Test runner that replaces emu/run_test.py step by step
    ├── bt-virtual-controller/ Virtual Bluetooth controllers, the library behind bluecaster-emu
    ├── emu/                End-to-end test against a virtual Bluetooth sink (Python)
    ├── linux_sink/         bluecaster_sink: measuring A2DP receiver on Linux (Python, Bumble)
    ├── nrf5340-hci/        Firmware that turns an nRF5340 DK into an adapter for Auracast
    ├── sign-update/        Signs the installer for in-app updates
    ├── ui-shot/            Takes screenshots of the window's screens
    ├── check_lang.py       Checks the language files
    └── check_layers.py     Checks the dependencies between the crate layers
```

## テスト {#tests}

```bash
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
python tools/check_lang.py
python tools/check_layers.py
```

`cargo test --workspace` はウィンドウもテストします。各画面のルール、翻訳、表示の書式は `ui-model` にあり、ウィンドウを開かずにテストできます。

### コアやアダプターなしで画面を確認する {#screens-without-a-core-or-an-adapter}

次の環境変数を設定して、`bluecaster.exe` を起動します。

| 環境変数 | 動作 |
|:---------|:-------|
| `BLUECASTER_UI_DEMO` | コアの状態のスナップショットを入れた JSON ファイルのパス。ファイルの形式は `app/src/ui/src/demo.rs` に説明があります |
| `BLUECASTER_UI_ROUTE` | 特定の画面を開く |
| `BLUECASTER_UI_SIZE` | ウィンドウのサイズを指定する |

## リリースパッケージ {#release-packages}

```powershell
pwsh installer/build-release.ps1 -Arch x64
```

スクリプトは、次のファイルを `target/dist` に出力します。

- インストーラー（`BlueCaster-<version>-win64-setup.exe`）
- ポータブル版の zip
- シンボルの zip（クラッシュダンプ用の `.pdb` ファイル）
- 更新用のマニフェスト

**必要なもの**: Inno Setup 7.1.0（`winget install JRSoftware.InnoSetup.7 --version 7.1.0`）。

アプリ内更新の署名などの詳細は、`installer/README.md` を参照してください。

## 実機なしでのテスト（tools/emu） {#emu}

`tools/emu` は、BlueCaster からすべてのコーデックを同じ PC 上の仮想 Bluetooth シンクに配信します。アダプターもヘッドホンも不要です。

- Windows、Linux、macOS で動作します。以下のコマンドは Windows 用です。CI が実行するのは、Linux では SBC と[デバッグピア](../debug-peer)の一部のケース、macOS では SBC のケース 1 つだけです。
- デコーダーツール用に **CMake**（Visual Studio に同梱）が必要です。

```bash
python tools/emu/setup_env.py                       # once: creates tools/emu/.venv with pinned packages
cmake -S tools/a2dp_decode -B build/a2dp_decode     # once: the decoder tool
cmake --build build/a2dp_decode --config Release
cargo build --release -p bluecaster-core-exe
python tools/emu/run_test.py                        # every codec and negotiation case
python tools/emu/run_test.py --jobs 8               # same, but 8 cases at a time
```

### 仕組み {#how-it-works}

```mermaid
flowchart LR
    subgraph emu["emu_sink.py (Bumble)"]
        c1["仮想コントローラー 1"] <-->|"プロセス内のリンク"| c2["仮想コントローラー 2"]
        c2 <--> sink["A2DP シンク"]
    end
    core["bluecaster-core.exe<br>--cli"] <-->|"H4 over TCP<br>(127.0.0.1)"| c1
    core -->|"bluecaster.pklg"| dec["bluecaster_decode"]
    sink -->|"sink.pklg"| dec
```

1. `emu_sink.py` は、プロセス内のリンクでつないだ 2 つの [Bumble](https://github.com/google/bumble) 仮想コントローラーを動かします。
   - このシンクは SBC（SBC XQ 対応）、AAC、aptX、aptX HD、aptX LL、LDAC、LHDC V5、FastStream、Opus、Opus 05、aptX Adaptive、SSC を提示します。
2. `run_test.py` は、コーデックごとに `bluecaster-core.exe --cli` を開発用のオプション付きで実行します。
   - `--hci-tcp`: WinUSB の代わりに仮想コントローラーを使う
   - `--test-tone`: システムの音の代わりに左 1 kHz / 右 1.5 kHz のトーン
   - `--duration`
   - `--hci-capture`
   - 環境変数 `BLUECASTER_CONFIG_DIR` で別の設定フォルダーを指定します。そのため、仮想シンクとのペアリングが実際のリンクキーに影響することはありません。
3. 最後に、両方の HCI キャプチャを `bluecaster_decode` で検査します（シンク側には `--received` を付けます）。

### 合格の条件 {#when-a-codec-passes}

次の条件をすべて満たすと、そのコーデックは合格です。

- 指定したコーデックでネゴシエーションされた
- 送信側と受信側のどちらでも `bluecaster_decode` が問題を見つけない
- BlueCaster が送ったメディアパケットとフレームをシンクがすべて受信し、指定した長さの 90% 以上の音声が送信された
- デコードした音声が両側で一致し、テストトーンと合っている（オープンソースのデコーダーがない LDAC、LHDC V5、aptX Adaptive を除く）

### オプション {#options}

| オプション | 説明 |
|:-------|:------------|
| `--codecs sbc aac ...` | これらのコーデック（`sbc sbcxq aac aptx aptxhd aptxll ldac lhdcv5 faststream opus opus05`）またはネゴシエーションのケース（サンプルレート、低い bitpool、SBC のフレーム設定、aptX Adaptive、SSC、...。`-h` で一覧を表示）だけをテスト。既定: すべて |
| `--le-audio [case ...]` | 代わりに LE Audio のケースを実行（既定: すべて） |
| `--auracast [case ...]` | 代わりに Auracast のケースを実行（既定: すべて） |
| `--scan [case ...]` | 代わりにデバイス検索のケースを実行（`eir`、`name-request`、`le-audio`） |
| `--sink [case ...]` | 代わりに A2DP シンクツールのケースを実行。模擬のスマートフォンが、各コーデックのストリームを BlueCaster に送信する。音量、ヘッドホンへの同時配信、BlueCaster どうしの接続もテストする |
| `--link [case ...]` | 代わりにリンクのケースを実行（切断、再接続、デバイス側から開く接続。`-h` で一覧を表示） |
| `--voice [case ...]` | 代わりにヘッドセットマイク（HFP）のケースを実行 |
| `--le-pairing [case ...]` | 代わりに、1 台のデバイスを LE と Classic の両方でペアリングするケースを実行 |
| `--multi [case ...]` | 代わりに、複数のヘッドホンを使うケースを実行 |
| `--asha [case ...]` | 代わりに補聴器のケースを実行 |
| `--hid [case ...]` | 代わりにキーボードとマウスのケースを実行 |
| `--peer [case ...]` | 代わりに[デバッグピア](../debug-peer)のケースを実行 |
| `--jobs <n>` | 同時に実行するケースの数（既定 1） |
| `--duration <s>` | コーデックごとの配信時間（秒。既定 5） |
| `--max-packet <bytes>` | BlueCaster に渡す値（最大メディアパケットサイズ。[使い方](usage)を参照） |
| `--bluecaster <exe>` | テストするコア（既定 `target/release/bluecaster-core.exe`） |
| `--decoder <exe>` | デコーダーツール（既定 `<build-dir>/a2dp_decode/<config>/bluecaster_decode.exe`） |
| `--rust-controller <program>` | Bumble の代わりに、指定した `bluecaster-emu` の仮想アダプターでケースを実行（一部のケースのみ。一覧は `-h` で表示） |
| `--build-dir <dir>`、`--config <cfg>` | デコーダーツールをビルドした場所（既定 `build`、`Release`） |
| `--base-port <port>` | 最初の TCP ポート（既定 9101。LE Audio のケースは +100）。複数のテストを同時に実行するときに変更する |
| `--out <dir>` | 出力先のフォルダー（既定 `tools/emu/out`） |

### 結果 {#results}

- コーデックごとに、`tools/emu/out/<codec>/` にキャプチャ（`bluecaster.pklg`、`sink.pklg`）、ログ、`bluecaster_decode` のレポート、デコードした WAV ファイルが保存されます。
- すべてのコーデックが合格すると、終了コードは 0 になります。

{: .note }
仮想リンクには無線部分がありません。エンコード、パケット化、AVDTP / L2CAP のシグナリング、独立した Bluetooth スタック（Bumble）との相互接続は確認できます。電波の状態、実機でのタイミング、実際のヘッドホンでの再生は確認できません。

Bumble のパッケージはテスト用のツールで、BlueCaster には含まれません（THIRD_PARTY_LICENSES.md を参照）。

### Linux の受信機（emu_vhci.py） {#linux-receiver-emu_vhcipy}

`emu_vhci.py` は、同じことを Linux の Bluetooth スタックに対して行います。

- Linux 上で、`emu_vhci.py` が `/dev/vhci` を通じて BlueZ に仮想アダプターを接続します。
- 測定用受信機 `tools/linux_sink` は、そのアダプターを実際のアダプターと同じように使います。
- これにより、受信機を実機なしでテストできます。メディアパケットの欠落や遅延も再現できます（`--drop`、`--stall`）。
- 詳しくは `tools/linux_sink/README.md` を参照してください。

## 依存関係 {#dependencies}

Rust のクレートは Cargo が取得します。バージョンは `Cargo.lock` で固定し、ライセンスは `cargo deny check` で確認します。

| ライブラリ | 取得方法 | 固定バージョン | ライセンス |
|:--------|:-------|:---------------|:--------|
| BTstack | git サブモジュール | v1.8.3-39-g9edb5d82e | BTstack License（非商用条項付きの BSD-3-Clause 類似ライセンス） |
| Bluedroid SBC コーデック | エンコーダーは Rust に移植。デコーダーとマイク用の mSBC コーデックは BTstack 同梱のもの | BTstack に準拠 | Apache-2.0 |
| rijndael | BTstack に同梱（`3rd-party/rijndael`） | BTstack に準拠 | パブリックドメイン |
| liblc3 (lc3-google) | BTstack に同梱（`3rd-party/lc3-google`） | BTstack に準拠 | Apache-2.0 |
| micro-ecc | BTstack に同梱（`3rd-party/micro-ecc`） | BTstack に準拠 | BSD-2-Clause |
| libldac (AOSP) | git サブモジュール | android-15.0.0_r36-4-geeee1a3 | Apache-2.0 |
| libopenaptx | git サブモジュール | 0.2.0（更新しないこと） | LGPL-2.1+ |
| fdk-aac | git サブモジュール | v3.0.0 | FDK AAC License |
| LHDC V5 エンコーダー | git サブモジュール | 固定したコミット | Apache-2.0 |
| libopus | git サブモジュール | v1.6.1 | BSD-3-Clause |
| SSC エンコーダー | git サブモジュール | 固定したコミット | BSD-3-Clause |
| GPUI、Rust のクレート | Cargo | `Cargo.lock` | MIT / Apache-2.0 など（リリースの `licenses/third-party/rust-crates.txt`） |

{: .warning }
BTstack をリンクしているため、自分でビルドした BlueCaster も、個人的かつ非商用の目的でのみ使用・再配布できます。BlueCaster のソースコード自体が Apache-2.0 / MIT のデュアルライセンスであっても同じです。

ライセンスの詳細は [THIRD_PARTY_LICENSES.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/THIRD_PARTY_LICENSES.md) を参照してください。
