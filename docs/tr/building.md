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
- Denetimler (`tools/check_lang.py`) için **Python 3.11 veya üzeri**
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
| `bluecaster-driver.exe` | Bir bağdaştırıcıya sürücü atayan ve önceki sürücüyü geri yükleyen, yönetici haklarıyla çalışan yardımcı program: varsayılan olarak WinUSB'yi, `--method driver` ile BlueCaster'ın kendi sürücüsünü atar. [`audio-cable` komutları](../virtual-audio-driver-dev#commands-of-bluecasters-helper), BlueCaster'ın henüz deneysel olan kendi sanal ses kablolarını yönetir |

{: .note }
Üç programı da aynı klasörde tutun.

`bluecaster-driver.exe assign <instance-id> --method driver` komutu için programın yanındaki `driver` klasöründe BlueCaster'ın kendi sürücü paketi bulunmalıdır. `build.ps1` bu paketi derlemez. Henüz deneysel olan bu sürücü [geliştirici notunda](../driver-method-dev) açıklanır.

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

Linux'ta pencereyi (`bluecaster`), komut satırı programını (`bluecaster-core`) ve onun yardımcı programını (`bluecaster-hci-open`) derleyebilirsiniz. Pencere henüz gerçek bir Linux masaüstünde test edilmedi. Ubuntu 24.04 veya Debian'da gerekli paketleri yükleyin, ardından derleyin:

```bash
sudo apt install build-essential cmake pkg-config libpipewire-0.3-dev libclang-dev \
    libwayland-dev libxkbcommon-x11-dev libfontconfig-dev fonts-dejavu-core
cargo build --release -p bluecaster-ui -p bluecaster-core-exe -p bluecaster-hci-open
```

Ses yakalayan ve çalan testler için `pipewire`, `pipewire-bin` ve `wireplumber` paketleri de gerekir. Testler, masaüstünüzün oturumundan ayrı, kendi PipeWire oturumlarında çalışır:

```bash
cargo build --release -p bluecaster-emu-test
target/release/bluecaster-emu-pipewire cargo test -p audio-capture -p audio-render --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p audio-devices --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p bluecaster-core --test pipewire_volume -- --test-threads 1
```

Pencereyi `target/release/bluecaster` komutuyla açın. Pencereyi kapattığınızda ses kesilmez. BlueCaster'dan çıkmak için `target/release/bluecaster-core --quit` komutunu çalıştırın.

BlueCaster'ı komut satırından kullanmak için `target/release/bluecaster-core --cli` komutunu çalıştırın. Bağdaştırıcı erişiminin nasıl ayarlanacağı ve gönderilecek sesin nasıl seçileceği [kurulum kılavuzunda](setup#linux) açıklanır.

BlueCaster'ın uygulama menüsünde görünmesi için [Debian paketlerini](setup#linux-package) oluşturup yükleyin.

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
    ├── bluecaster-lea-probe/ LE Audio kulaklığı gibi davranır; kaynağın yaptığı ayarları ve gönderdiği verileri kaydeder
    ├── bluecaster-sink/   Linux çalıştıran ikinci bir bilgisayar için ölçüm amaçlı A2DP alıcısı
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

## Testler {#tests}

```bash
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
python tools/check_docs.py
python tools/check_lang.py
python tools/check_layers.py
python tools/check_lproj.py
```

`cargo test --workspace` pencereyi de test eder. Ekranların kuralları, çeviriler ve biçimlendirme `ui-model` içindedir ve bu kodun testleri için pencere gerekmez.

Linux'ta veya WSL'de `sh tools/check_macos.sh`, macOS kodunu Clippy ile denetler. Bunun için Mac gerekmez. CI bu betiği her pull request'te çalıştırır.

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

## Donanım olmadan test {#emu}

`bluecaster-emu-test`, BlueCaster'dan aynı bilgisayardaki öykünülmüş bir kulaklığa ses akışı yapar. Bluetooth bağdaştırıcısı veya kulaklık gerekmez.

- Windows, Linux ve macOS'ta çalışır. Aşağıdaki komutlar Windows içindir.
- Kod çözücü aracı için **CMake** gerekir (Visual Studio ile birlikte gelir).

```bash
cmake -S tools/a2dp_decode -B build/a2dp_decode     # once: the decoder tool
cmake --build build/a2dp_decode --config Release
cargo build --release -p bluecaster-core-exe -p bluecaster-emu -p bluecaster-emu-headset -p bluecaster-emu-test
target/release/bluecaster-emu-test "codecs/*"             # every codec
target/release/bluecaster-emu-test "codecs/*" --jobs 8    # the same, 8 cases at a time
target/release/bluecaster-emu-test sbc ldac               # only these cases
```

### Nasıl çalışır {#how-it-works}

```mermaid
flowchart LR
    subgraph emu["bluecaster-emu"]
        c1["Sanal bağdaştırıcı 1"] <-->|"sanal bağlantı"| c2["Sanal bağdaştırıcı 2"]
    end
    core["bluecaster-core.exe<br>--cli"] <-->|"TCP üzerinden H4<br>(127.0.0.1)"| c1
    c2 <--> sink["Öykünülmüş kulaklık<br>(bluecaster-emu-headset)"]
    core -->|"bluecaster.pklg"| dec["bluecaster_decode"]
    sink -->|"sink.pklg"| dec
```

1. `bluecaster-emu` iki sanal bağdaştırıcı sağlar: biri BlueCaster, diğeri öykünülmüş kulaklık içindir.
2. `bluecaster-emu-test`, her senaryo için `bluecaster-core.exe --cli` programını başlatır. BlueCaster, sistem sesi yerine bir test sinyali (solda 1 kHz, sağda 1,5 kHz) çalar.
3. `bluecaster_decode`, BlueCaster'ın gönderdiklerini ve kulaklığın aldıklarını denetler.

Her senaryonun kendi ayar klasörü vardır. Testler gerçek eşleştirme anahtarlarınıza hiçbir zaman dokunmaz.

### Bir codec ne zaman testi geçer {#when-a-codec-passes}

Aşağıdaki koşulların tümü sağlandığında codec testi geçer:

- BlueCaster ve kulaklık, istenen codec üzerinde anlaşmıştır.
- `bluecaster_decode` iki tarafta da sorun bulmaz.
- Kulaklık tüm paketleri almıştır ve istenen sürenin en az %90'ı gönderilmiştir.
- Çözülen ses iki tarafta da aynıdır ve test sinyaliyle eşleşir. `bluecaster_decode` LDAC, LHDC V5 ve aptX Adaptive seslerini çözemediğinden bunlar karşılaştırılmaz.

### Seçenekler {#options}

| Seçenek | Açıklama |
|:-------|:------------|
| `<case> ...` | Yalnızca bu senaryoları çalıştırır. `*` herhangi bir metinle eşleşir, `"link/*"` bütün bir grubu seçer |
| `--list` | Tüm senaryoları gruplara göre listeler |
| `--jobs <n>` | Aynı anda çalıştırılacak senaryo sayısı (varsayılan 1) |
| `--duration <s>` | Senaryo başına saniye cinsinden akış süresi (varsayılan 5) |
| `--bluecaster <file>` | Test edilecek `bluecaster-core` |
| `--decoder <file>` | Kod çözücü aracı (varsayılan `build/a2dp_decode/Release/bluecaster_decode.exe`) |
| `--out <folder>` | Çıktı klasörü (varsayılan `tools/emu/out`) |

`--help` tüm seçenekleri gösterir. Diğer gruplar LE Audio, Auracast, kulaklık mikrofonu, işitme cihazları, klavyeler ve daha fazlasını test eder. [Test programı notu](../emu-test-dev), her grubu ve gereken programları açıklar.

### Sonuçlar {#results}

- `tools/emu/out/<case>/` klasöründe Bluetooth yakalamaları, günlükler, `bluecaster_decode` raporları ve çözülen WAV dosyaları bulunur.
- Hiçbir senaryo başarısız olmadığında çıkış kodu 0 olur.

{: .note }
Sanal bağlantı radyo sinyali kullanmaz. Testler, sinyal zayıfken BlueCaster'ın nasıl davrandığını veya gerçek kulaklıkların sesi nasıl çaldığını göstermez.

### Linux alıcısı {#linux-receiver}

`bluecaster-emu`, Linux'un kendisine de sanal bir bağdaştırıcı sağlayabilir. Ölçüm alıcısı `tools/bluecaster-sink` bu bağdaştırıcıyı gerçek bir bağdaştırıcı gibi kullanır. Böylece alıcıyı donanım olmadan test edebilirsiniz. Bkz. `tools/bluecaster-sink/README.md`.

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
| LHDC V5 kod çözücüsü | `crates/codecs/lhdcv5-dec-sys` içindeki kopya | kopyalandığı gibi | Apache-2.0 |
| LDAC kod çözücüsü (libldacdec) | git alt modülü | sabitlendiği gibi | MIT |
| libopus | git alt modülü | v1.6.1 | BSD-3-Clause |
| SSC kodlayıcısı | git alt modülü | sabitlendiği gibi | BSD-3-Clause |
| GPUI, Rust crate'leri | Cargo | `Cargo.lock` | MIT / Apache-2.0 ve diğerleri (sürümdeki `licenses/third-party/rust-crates.txt`) |

{: .warning }
BTstack programa bağlandığından, derlediğiniz her BlueCaster kopyası yalnızca kişisel ve ticari olmayan amaçlarla kullanılabilir ve yeniden dağıtılabilir. BlueCaster'ın kaynak kodunun kendisi Apache-2.0 veya MIT çift lisansıyla sunulsa da bu kısıtlama geçerlidir.

Lisansların tüm ayrıntıları için [THIRD_PARTY_LICENSES.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/THIRD_PARTY_LICENSES.md) dosyasına bakın.
