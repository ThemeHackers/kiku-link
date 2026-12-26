---
title: Derleme
layout: default
parent: Ana sayfa
nav_order: 3
---

# Kaynak koddan derleme
{: .no_toc }

## İçindekiler
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Gereksinimler {#requirements}

- [rustup](https://rustup.rs/) ile kurulan **Rust**. Projenin kullandığı sürüm (`rust-toolchain.toml` dosyasında belirtilen) ilk derlemede otomatik olarak kurulur.
- "C++ ile masaüstü geliştirme" iş yükünü içeren **Visual Studio 2022 veya üzeri** (ya da Build Tools). C kitaplıklarını (BTstack, codec'ler) MSVC derler
- **Git** (alt modüller için)
- `build.ps1` / `build.bat` için **PowerShell 7** (`pwsh`) (`winget install Microsoft.PowerShell`)
- Denetimler (`tools/check_lang.py`) ve [öykünücü testi](#emu) için **Python 3.11 veya üzeri**
- **ARM64 derlemeleri için**:
  - "MSVC v143 - VS 2022 C++ ARM64 build tools" Visual Studio bileşeni
  - x64 bilgisayarda ayrıca "C++ Clang Compiler for Windows". rustls'in kullandığı `ring`, ARM64 kodunu clang ile derler. `installer/build-release.ps1`, Visual Studio'nun clang'ını otomatik olarak bulur.

## Hızlı derleme {#quick-build}

```bash
git clone --recursive https://github.com/SeiyaFunaokaJP/BlueCaster.git
cd BlueCaster
pwsh ./build.ps1
```

Ya da Dosya Gezgini'nde `build.bat` dosyasına çift tıklayın. `build.bat`, `build.ps1` betiğini çalıştırır ve anahtarları betiğe aktarır (`build.bat -Test`). Anahtar verilmezse konsol penceresi bir tuşa basılana kadar açık kalır.

`build.ps1`, üç programı `target/release/` klasörüne derler:

| Program | Görevi |
|:--------|:-----|
| `bluecaster-core.exe` | Arka planda çalışan çekirdek: Bluetooth, ses, bildirim alanı. `bluecaster-core.exe --cli` pencere olmadan akış yapar |
| `bluecaster.exe` | Pencere |
| `bluecaster-driver.exe` | WinUSB sürücüsünü atayan ve geri yükleyen, yönetici haklarıyla çalışan yardımcı program |

{: .note }
Üç programı da aynı klasörde tutun.

### Anahtarlar {#switches}

| Anahtar | Etkisi |
|:-------|:-------|
| `-Debug` | Dev profili, `target/debug/` |
| `-Test` | Ayrıca `check_layers.py` dışında [Testler](#tests) bölümündeki denetimleri çalıştırır |
| `-Decoder` | Ayrıca kod çözücü aracını derler |
| `-Emu` | Ayrıca [öykünücü testini](#emu) çalıştırır; `-Emu -Codecs sbc,ldac` yalnızca bu codec'leri test eder |
| `-Release -Arch x64` veya `-Release -Arch arm64` | Yalnızca sürüm betiğini çalıştırır, bkz. [Sürüm paketleri](#release-packages) |

**Betik olmadan** (`build.ps1` betiğinin çalıştırdığı komut):

```bash
cargo build --release -p bluecaster-core-exe -p bluecaster-driver -p bluecaster-ui
```

## Linux'ta derleme {#linux}

Linux'ta komut satırı programı `bluecaster-core`'u ve yardımcı programı `bluecaster-hci-open`'ı derleyebilirsiniz. Pencere yoktur. Ubuntu 24.04 veya Debian'da gerekli paketleri yükleyin, ardından derleyin:

```bash
sudo apt install build-essential cmake pkg-config libpipewire-0.3-dev libclang-dev
cargo build --release -p bluecaster-core-exe -p bluecaster-hci-open
```

Ses yakalayan testler için `pipewire`, `pipewire-bin` ve `wireplumber` paketleri de gerekir. Testler, masaüstünüzün oturumundan ayrı, kendi PipeWire oturumlarında çalışır:

```bash
python3 tools/emu/pipewire_session.py cargo test -p audio-capture --test pipewire -- --test-threads 1
```

Programı `target/release/bluecaster-core --cli` komutuyla başlatın. Bağdaştırıcı erişiminin nasıl ayarlanacağı ve gönderilecek sesin nasıl seçileceği [kurulum kılavuzunda](setup#linux) açıklanır.

## macOS'ta derleme {#macos}

Uygulama için macOS 14.6 veya üzeri gerekir. Xcode'un komut satırı araçlarını (`xcode-select --install`) ve Rust'ı yükleyin, ardından derleyin:

```bash
export MACOSX_DEPLOYMENT_TARGET=14.6
cargo build --release -p bluecaster-core-exe -p bluecaster-ui
```

`BlueCaster.app`'i bir `.dmg` dosyasında paketlemek için cargo-about'u yükleyin ve paketleme betiğini çalıştırın:

```bash
cargo install cargo-about --locked
sh packaging/macos/build-bundle.sh
```

`.dmg` dosyası `target/dist` klasörüne kaydedilir. İmzalama ve kullanıcıların uygulamayı ilk açtıklarında ne gördükleri `installer/README.md` dosyasında açıklanır.

## Depoyu `--recursive` olmadan kopyaladıysanız {#if-you-already-cloned-without---recursive}

```bash
git submodule update --init --recursive
```

- Bir kitaplığı güncelleştiren her pull işleminden sonra komutu yeniden çalıştırın.
- `extern/` altındaki bir kitaplık `extern/versions.txt` dosyasında belirtilen commit'te değilse derleme durur. Hata iletisi, başka bir sürümle yine de nasıl derleme yapılacağını açıklar.

## Proje yapısı {#project-structure}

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

## Testler {#tests}

```bash
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
python tools/check_lang.py
python tools/check_layers.py
```

`cargo test --workspace` pencereyi de test eder. Ekranların kuralları, çeviriler ve biçimlendirme `ui-model` içindedir ve bu kodun testleri için pencere gerekmez.

### Çekirdek veya bağdaştırıcı olmadan ekranlar {#screens-without-a-core-or-an-adapter}

`bluecaster.exe` programını şu ortam değişkenleriyle başlatın:

| Değişken | Etkisi |
|:---------|:-------|
| `BLUECASTER_UI_DEMO` | Çekirdeğin durumunun anlık görüntüsünü içeren bir JSON dosyasının yolu. Dosyanın biçimi `app/src/ui/src/demo.rs` içinde açıklanır |
| `BLUECASTER_UI_ROUTE` | Tek bir ekranı açar |
| `BLUECASTER_UI_SIZE` | Pencere boyutunu ayarlar |

## Sürüm paketleri {#release-packages}

```powershell
pwsh installer/build-release.ps1 -Arch x64
```

Betik, `target/dist` klasörüne şu dosyaları yazar:

- Kurulum programı (`BlueCaster-<version>-win64-setup.exe`)
- Taşınabilir ZIP arşivi
- Sembol ZIP arşivi (kilitlenme dökümleri için `.pdb` dosyaları)
- Güncelleştirici bildirim dosyası

**Gereksinim:** Inno Setup 7.1.0 (`winget install JRSoftware.InnoSetup.7 --version 7.1.0`).

Uygulama içi güncelleştirmelerin imzalanması ve diğer ayrıntılar `installer/README.md` dosyasında açıklanır.

## Donanım olmadan test (tools/emu) {#emu}

`tools/emu`, BlueCaster'dan her codec ile aynı bilgisayardaki sanal bir Bluetooth alıcısına akış yapar. Bağdaştırıcı veya kulaklık gerekmez.

- Windows, Linux ve macOS'ta çalışır. Aşağıdaki komutlar Windows içindir. CI, Linux'ta yalnızca birkaç SBC ve [hata ayıklama eşi](../debug-peer) senaryosunu, macOS'ta ise yalnızca bir SBC senaryosunu çalıştırır.
- Kod çözücü aracı için **CMake** gerekir (Visual Studio ile birlikte gelir).

```bash
python tools/emu/setup_env.py                       # once: creates tools/emu/.venv with pinned packages
cmake -S tools/a2dp_decode -B build/a2dp_decode     # once: the decoder tool
cmake --build build/a2dp_decode --config Release
cargo build --release -p bluecaster-core-exe
python tools/emu/run_test.py                        # every codec and negotiation case
python tools/emu/run_test.py --jobs 8               # same, but 8 cases at a time
```

### Nasıl çalışır {#how-it-works}

```mermaid
flowchart LR
    subgraph emu["emu_sink.py (Bumble)"]
        c1["Sanal denetleyici 1"] <-->|"işlem içi<br>bağlantı"| c2["Sanal denetleyici 2"]
        c2 <--> sink["A2DP alıcısı"]
    end
    core["bluecaster-core.exe<br>--cli"] <-->|"TCP üzerinden H4<br>(127.0.0.1)"| c1
    core -->|"bluecaster.pklg"| dec["bluecaster_decode"]
    sink -->|"sink.pklg"| dec
```

1. `emu_sink.py`, aynı işlem içinde birbirine bağlı iki [Bumble](https://github.com/google/bumble) sanal denetleyicisi çalıştırır.
   - Alıcı SBC (SBC XQ destekli), AAC, aptX, aptX HD, aptX LL, LDAC, LHDC V5, FastStream, Opus, Opus 05, aptX Adaptive ve SSC sunar.
2. `run_test.py`, her codec için `bluecaster-core.exe --cli` programını geliştirme seçenekleriyle çalıştırır:
   - `--hci-tcp`: WinUSB yerine sanal denetleyici
   - `--test-tone`: sistem sesi yerine solda 1 kHz / sağda 1,5 kHz
   - `--duration`
   - `--hci-capture`
   - `BLUECASTER_CONFIG_DIR` ortam değişkeni, BlueCaster'ı ayrı bir ayarlar klasörüne yönlendirir. Böylece sanal alıcıyla eşleştirme, gerçek bağlantı anahtarlarınıza hiçbir zaman dokunmaz.
3. Ardından `bluecaster_decode`, iki HCI yakalamasını da denetler (alıcı tarafını `--received` ile).

### Bir codec ne zaman testi geçer {#when-a-codec-passes}

Aşağıdaki koşulların tümü sağlandığında codec testi geçer:

- istenen codec üzerinde anlaşılmıştır
- `bluecaster_decode`, gönderen veya alan tarafta hiçbir sorun bulmaz
- alıcı, BlueCaster'ın gönderdiği tüm medya paketlerini ve çerçeveleri almıştır ve istenen ses süresinin en az %90'ı gönderilmiştir
- çözülen ses iki tarafta da aynıdır ve test sinyaliyle eşleşir (açık kaynak kod çözücüsü olmayan LDAC, LHDC V5 ve aptX Adaptive hariç)

### Seçenekler {#options}

| Seçenek | Açıklama |
|:-------|:------------|
| `--codecs sbc aac ...` | Yalnızca bu codec'leri (`sbc sbcxq aac aptx aptxhd aptxll ldac lhdcv5 faststream opus opus05`) veya anlaşma senaryolarını (örnekleme hızları, düşük bitpool değerleri, SBC çerçeve yapılandırmaları, aptX Adaptive, SSC, ...; `-h` bunları listeler) test eder; varsayılan: tümü |
| `--le-audio [case ...]` | Bunun yerine LE Audio senaryolarını çalıştırır (varsayılan: tümü) |
| `--auracast [case ...]` | Bunun yerine Auracast senaryolarını çalıştırır (varsayılan: tümü) |
| `--scan [case ...]` | Bunun yerine cihaz tarama senaryolarını çalıştırır (`eir`, `name-request`, `le-audio`) |
| `--sink [case ...]` | Bunun yerine A2DP alıcı aracının senaryolarını çalıştırır: benzetimli bir telefon her codec'in akışını BlueCaster'a yeniden gönderir. Ses düzeyi, aynı anda kulaklığa akış ve BlueCaster'dan BlueCaster'a akış da test edilir |
| `--link [case ...]` | Bunun yerine bağlantı senaryolarını çalıştırır (bağlantı kesilmeleri, yeniden bağlanmalar, cihazın açtığı bağlantılar; `-h` bunları listeler) |
| `--voice [case ...]` | Bunun yerine kulaklık seti mikrofonu senaryolarını çalıştırır (HFP) |
| `--le-pairing [case ...]` | Bunun yerine tek bir cihazı hem LE hem Classic üzerinden eşleştiren senaryoları çalıştırır |
| `--multi [case ...]` | Bunun yerine birden fazla kulaklık içeren senaryoları çalıştırır |
| `--asha [case ...]` | Bunun yerine işitme cihazı senaryolarını çalıştırır |
| `--hid [case ...]` | Bunun yerine klavye ve fare senaryolarını çalıştırır |
| `--peer [case ...]` | Bunun yerine [hata ayıklama eşi](../debug-peer) senaryolarını çalıştırır |
| `--jobs <n>` | Aynı anda çalıştırılacak senaryo sayısı (varsayılan 1) |
| `--duration <s>` | Codec başına saniye cinsinden akış süresi (varsayılan 5) |
| `--max-packet <bytes>` | BlueCaster'a aktarılır (en büyük medya paketi boyutu, bkz. [Kullanım](usage)) |
| `--bluecaster <exe>` | Test edilecek çekirdek (varsayılan `target/release/bluecaster-core.exe`) |
| `--decoder <exe>` | Kod çözücü aracı (varsayılan `<build-dir>/a2dp_decode/<config>/bluecaster_decode.exe`) |
| `--rust-controller <program>` | Senaryoları Bumble'ınkiler yerine bu `bluecaster-emu`'nun sanal bağdaştırıcılarında çalıştırır (yalnızca bazı senaryolar; `-h` bunları listeler) |
| `--build-dir <dir>`, `--config <cfg>` | Kod çözücü aracının derlendiği yer (varsayılan `build`, `Release`) |
| `--base-port <port>` | İlk TCP bağlantı noktası (varsayılan 9101; LE Audio senaryoları +100 kullanır). Birden çok testi aynı anda çalıştırmak için değiştirin |
| `--out <dir>` | Çıktı klasörü (varsayılan `tools/emu/out`) |

### Sonuçlar {#results}

- Her codec için `tools/emu/out/<codec>/` klasöründe yakalamalar (`bluecaster.pklg`, `sink.pklg`), günlükler, `bluecaster_decode` raporları ve çözülen WAV dosyaları bulunur.
- Tüm codec'ler testi geçtiğinde çıkış kodu 0 olur.

{: .note }
Sanal bağlantıda radyo yoktur. Test; kodlamayı, paketlemeyi, AVDTP / L2CAP sinyallemesini ve bağımsız bir Bluetooth yığınıyla (Bumble) birlikte çalışabilirliği denetler. Radyo koşullarını, gerçek donanımdaki zamanlamayı veya gerçek kulaklıkların sesi nasıl çaldığını denetlemez.

Bumble paketleri yalnızca test araçlarıdır ve BlueCaster'ın parçası değildir (bkz. THIRD_PARTY_LICENSES.md).

### Linux alıcısı (emu_vhci.py) {#linux-receiver-emu_vhcipy}

`emu_vhci.py`, aynı işi Linux Bluetooth yığını için yapar.

- Linux'ta `emu_vhci.py`, `/dev/vhci` üzerinden BlueZ'ye sanal bir bağdaştırıcı ekler.
- Ardından ölçüm alıcısı `tools/linux_sink`, bu bağdaştırıcıyı gerçek bir bağdaştırıcı gibi kullanır.
- Böylece alıcı donanım olmadan, isteğe bağlı olarak kaybolan veya geciktirilen medya paketleriyle (`--drop`, `--stall`) test edilir.
- Bkz. `tools/linux_sink/README.md`.

## Bağımlılıklar {#dependencies}

Rust crate'lerini Cargo indirir. Crate sürümleri `Cargo.lock` içinde sabitlenir ve `cargo deny check` lisanslarını denetler.

| Kitaplık | Yöntem | Sabitlenen sürüm | Lisans |
|:--------|:-------|:---------------|:--------|
| BTstack | git alt modülü | v1.8.3-39-g9edb5d82e | BTstack License (ticari olmayan kullanım koşulu içeren, BSD-3-Clause benzeri) |
| Bluedroid SBC codec'i | kodlayıcı Rust'a taşındı; kod çözücü ve mikrofonun mSBC codec'i BTstack'teki kopyadan | BTstack'teki gibi | Apache-2.0 |
| rijndael | BTstack ile birlikte gelir (`3rd-party/rijndael`) | BTstack'teki gibi | Kamu malı (Public domain) |
| liblc3 (lc3-google) | BTstack ile birlikte gelir (`3rd-party/lc3-google`) | BTstack'teki gibi | Apache-2.0 |
| micro-ecc | BTstack ile birlikte gelir (`3rd-party/micro-ecc`) | BTstack'teki gibi | BSD-2-Clause |
| libldac (AOSP) | git alt modülü | android-15.0.0_r36-4-geeee1a3 | Apache-2.0 |
| libopenaptx | git alt modülü | 0.2.0 (güncelleştirmeyin) | LGPL-2.1+ |
| fdk-aac | git alt modülü | v3.0.0 | FDK AAC License |
| LHDC V5 kodlayıcısı | git alt modülü | sabitlendiği gibi | Apache-2.0 |
| libopus | git alt modülü | v1.6.1 | BSD-3-Clause |
| SSC kodlayıcısı | git alt modülü | sabitlendiği gibi | BSD-3-Clause |
| GPUI, Rust crate'leri | Cargo | `Cargo.lock` | MIT / Apache-2.0 ve diğerleri (sürümdeki `licenses/third-party/rust-crates.txt`) |

{: .warning }
BTstack programa bağlandığından, derlediğiniz her BlueCaster kopyası yalnızca kişisel ve ticari olmayan amaçlarla kullanılabilir ve yeniden dağıtılabilir. BlueCaster'ın kaynak kodunun kendisi Apache-2.0 veya MIT çift lisansıyla sunulsa da bu kısıtlama geçerlidir.

Lisansların tüm ayrıntıları için [THIRD_PARTY_LICENSES.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/THIRD_PARTY_LICENSES.md) dosyasına bakın.
