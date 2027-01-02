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
- チェック（`tools/check_lang.py`）用に **Python 3.11 以降**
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
| `bluecaster-driver.exe` | アダプターのドライバーの割り当てと、元のドライバーへの復元を行う、管理者権限のヘルパー。既定では WinUSB、`--method driver` を付けると BlueCaster 独自のドライバーを割り当てます。[`audio-cable` コマンド](../virtual-audio-driver-dev#commands-of-bluecasters-helper)では、まだ実験段階の BlueCaster 独自の仮想オーディオケーブルを管理できます |

{: .note }
3 つのプログラムは同じフォルダーに置いてください。

`bluecaster-driver.exe assign <instance-id> --method driver` を使うには、プログラムと同じ場所の `driver` フォルダーに BlueCaster 独自のドライバーのパッケージが必要です。`build.ps1` はこのパッケージをビルドしません。このドライバーはまだ実験段階です。詳しくは[開発者向けノート](../driver-method-dev)をご覧ください。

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

Linux では、ウィンドウ（`bluecaster`）、コマンドラインプログラム（`bluecaster-core`）、そのヘルパー（`bluecaster-hci-open`）をビルドできます。実際の Linux デスクトップでのウィンドウの動作は、まだ確認していません。Ubuntu 24.04 または Debian では、必要なパッケージをインストールしてからビルドします。

```bash
sudo apt install build-essential cmake pkg-config libpipewire-0.3-dev libclang-dev \
    libwayland-dev libxkbcommon-x11-dev libfontconfig-dev fonts-dejavu-core
cargo build --release -p bluecaster-ui -p bluecaster-core-exe -p bluecaster-hci-open
```

音声の取り込みや再生のテストには、`pipewire`、`pipewire-bin`、`wireplumber` パッケージも必要です。テストは、デスクトップのセッションとは別の、専用の PipeWire セッションで実行されます。

```bash
cargo build --release -p bluecaster-emu-test
target/release/bluecaster-emu-pipewire cargo test -p audio-capture -p audio-render --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p audio-devices --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p bluecaster-core --test pipewire_volume -- --test-threads 1
```

ウィンドウは `target/release/bluecaster` で開きます。ウィンドウを閉じても、音声は止まりません。BlueCaster を終了するには、`target/release/bluecaster-core --quit` を実行します。

コマンドラインで使う場合は、`target/release/bluecaster-core --cli` を実行します。アダプターへのアクセスの設定と、送る音声の選び方は、[セットアップ](setup#linux)で説明しています。

BlueCaster をアプリのメニューに表示するには、[Debian パッケージ](setup#linux-package)をビルドしてインストールします。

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
│   │   ├── driver/         bluecaster-driver.exe: adapter driver assign / restore, virtual audio cables (elevated)
│   │   └── hci-open/       bluecaster-hci-open: takes over a controller from the kernel (Linux)
│   ├── lang/               Localization (en.json is the source; tools/check_lang.py checks the others)
│   └── resources/          Icon and manifest
├── crates/                 Libraries, one folder per layer
│   ├── audio/              audio-capture, audio-render, audio-devices, audio-driver-proto, pcm-link, resample, test-signal
│   ├── codecs/             codec, codec-api, codec-sbc … codec-g722, a2dp-caps, a2dp-sink, aptx-adaptive (aptX Adaptive encoder), le-game-codec,
│   │                       sbc-voice-sys and the encoders' -sys crates
│   ├── processing/         pipeline, media-queue, le-stream, multi-output, chain-api, spatial-matrix, dsp, speaker-layout
│   ├── profiles/           le-audio, auracast, voice-link, lan-audio, hid-types, hid-input, hid-bridge, input-helper, link-api, vendor-control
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
├── packaging/              Linux: Debian package script, desktop and service files, udev rule, scripts for adapter access; macOS: app bundle script
├── compat/                 MSVC compatibility headers for the AOSP code
├── docs/                   Documentation (this site)
├── extern/                 Third-party C libraries (git submodules)
│   ├── btstack/            BTstack Bluetooth stack
│   ├── libldac/            AOSP LDAC encoder
│   ├── libopenaptx/        aptX / aptX HD / aptX LL encoder
│   ├── fdk-aac/            Fraunhofer AAC encoder
│   ├── lhdcv5-enc/         LHDC V5 encoder
│   ├── opus/               libopus (Opus encoder)
│   ├── ssc-enc/            SSC encoder (Samsung Scalable Codec)
│   └── libldacdec/         LDAC decoder
└── tools/
    ├── a2dp_decode/        bluecaster_decode: checks / decodes the media stream in an HCI capture (.pklg)
    ├── bluecaster-emu/     Virtual Bluetooth adapters for tests without hardware
    ├── bluecaster-emu-*/   Emulated Bluetooth devices, and the test runner (bluecaster-emu-test)
    ├── bluecaster-lea-probe/ LE Audio ヘッドホンとして動作し、送信側の設定内容と送信データを記録するツール
    ├── bluecaster-sink/   Linux を実行する 2 台目の PC で使う測定用 A2DP 受信機
    ├── bt-virtual-controller/ Virtual Bluetooth controllers, the library behind bluecaster-emu
    ├── emu/                Scenarios and virtual machine scripts for the emulator tests
    ├── nrf5340-hci/        Firmware that turns an nRF5340 DK into an adapter for Auracast
    ├── sign-update/        Signs the installer for in-app updates
    ├── ui-shot/            Takes screenshots of the window's screens
    ├── check_docs.py       Checks the links and the translations of docs/
    ├── check_lang.py       Checks the language files
    ├── check_layers.py     Checks the dependencies between the crate layers
    ├── check_lproj.py      Checks the permission texts of the macOS app
    └── check_macos.sh      Checks the macOS code on Linux
```

## テスト {#tests}

```bash
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
python tools/check_docs.py
python tools/check_lang.py
python tools/check_layers.py
python tools/check_lproj.py
```

`cargo test --workspace` はウィンドウもテストします。各画面のルール、翻訳、表示の書式は `ui-model` にあり、ウィンドウを開かずにテストできます。

Linux または WSL では、`sh tools/check_macos.sh` を実行すると、macOS 用のコードを Clippy でチェックできます。Mac は必要ありません。CI でも、プルリクエストごとにこのスクリプトを実行します。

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

## 実機なしでのテスト {#emu}

`bluecaster-emu-test` は、BlueCaster の音声を、同じ PC 上でエミュレートしたヘッドホンに配信します。Bluetooth アダプターもヘッドホンも不要です。

- Windows、Linux、macOS で動作します。以下のコマンドは Windows 用です。
- デコーダーツールには **CMake**（Visual Studio に同梱）が必要です。

```bash
cmake -S tools/a2dp_decode -B build/a2dp_decode     # once: the decoder tool
cmake --build build/a2dp_decode --config Release
cargo build --release -p bluecaster-core-exe -p bluecaster-emu -p bluecaster-emu-headset -p bluecaster-emu-test
target/release/bluecaster-emu-test "codecs/*"             # every codec
target/release/bluecaster-emu-test "codecs/*" --jobs 8    # the same, 8 cases at a time
target/release/bluecaster-emu-test sbc ldac               # only these cases
```

### 仕組み {#how-it-works}

```mermaid
flowchart LR
    subgraph emu["bluecaster-emu"]
        c1["仮想アダプター 1"] <-->|"仮想リンク"| c2["仮想アダプター 2"]
    end
    core["bluecaster-core.exe<br>--cli"] <-->|"H4 over TCP<br>(127.0.0.1)"| c1
    c2 <--> sink["エミュレートしたヘッドホン<br>(bluecaster-emu-headset)"]
    core -->|"bluecaster.pklg"| dec["bluecaster_decode"]
    sink -->|"sink.pklg"| dec
```

1. `bluecaster-emu` が仮想アダプターを 2 つ用意します。1 つは BlueCaster 用、もう 1 つはエミュレートしたヘッドホン用です。
2. `bluecaster-emu-test` がケースごとに `bluecaster-core.exe --cli` を起動します。BlueCaster はシステムの音の代わりにテストトーン（左 1 kHz、右 1.5 kHz）を再生します。
3. BlueCaster が送ったデータとヘッドホンが受け取ったデータを `bluecaster_decode` で検査します。

設定フォルダーはケースごとに分かれているため、実際のペアリングキーには影響しません。

### 合格の条件 {#when-a-codec-passes}

次の条件をすべて満たすと、そのコーデックは合格です。

- BlueCaster とヘッドホンの間で、指定したコーデックが選ばれた
- 送信側と受信側のどちらでも `bluecaster_decode` が問題を見つけない
- ヘッドホンがすべてのパケットを受信し、指定した長さの 90% 以上が送信された
- デコードした音声が両側で一致し、テストトーンと合っている。LDAC、LHDC V5、aptX Adaptive は `bluecaster_decode` でデコードできないため、音声は比較しない

### オプション {#options}

| オプション | 説明 |
|:-------|:------------|
| `<case> ...` | 指定したケースだけを実行。`*` は任意の文字列に一致し、`"link/*"` でグループ全体を選択 |
| `--list` | すべてのケースをグループ別に表示 |
| `--jobs <n>` | 同時に実行するケースの数（既定 1） |
| `--duration <s>` | ケースごとの配信時間（秒。既定 5） |
| `--bluecaster <file>` | テストする `bluecaster-core` |
| `--decoder <file>` | デコーダーツール（既定 `build/a2dp_decode/Release/bluecaster_decode.exe`） |
| `--out <folder>` | 出力先のフォルダー（既定 `tools/emu/out`） |

すべてのオプションは `--help` で確認できます。ほかにも、LE Audio、Auracast、ヘッドセットのマイク、補聴器、キーボードなどをテストするグループがあります。各グループの内容と必要なプログラムは[テストプログラムの説明](../emu-test-dev)を参照してください。

### 結果 {#results}

- `tools/emu/out/<case>/` に、Bluetooth のキャプチャ、ログ、`bluecaster_decode` のレポート、デコードした WAV ファイルが保存されます。
- 失敗したケースがなければ、終了コードは 0 になります。

{: .note }
仮想リンクは無線を使いません。このテストでは、電波が悪いときの BlueCaster の動作や、実際のヘッドホンでの再生は確認できません。

### Linux の受信機 {#linux-receiver}

`bluecaster-emu` は、Linux 自体に仮想アダプターを追加することもできます。測定用受信機 `tools/bluecaster-sink` はそのアダプターを実際のアダプターと同じように使うため、受信機を実機なしでテストできます。詳しくは `tools/bluecaster-sink/README.md` を参照してください。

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
| LHDC V5 デコーダー | `crates/codecs/lhdcv5-dec-sys` 内のコピー | コピーした版 | Apache-2.0 |
| LDAC デコーダー (libldacdec) | git サブモジュール | 固定したコミット | MIT |
| libopus | git サブモジュール | v1.6.1 | BSD-3-Clause |
| SSC エンコーダー | git サブモジュール | 固定したコミット | BSD-3-Clause |
| GPUI、Rust のクレート | Cargo | `Cargo.lock` | MIT / Apache-2.0 など（リリースの `licenses/third-party/rust-crates.txt`） |

{: .warning }
BTstack をリンクしているため、自分でビルドした BlueCaster も、個人的かつ非商用の目的でのみ使用・再配布できます。BlueCaster のソースコード自体が Apache-2.0 / MIT のデュアルライセンスであっても同じです。

ライセンスの詳細は [THIRD_PARTY_LICENSES.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/THIRD_PARTY_LICENSES.md) を参照してください。
