---
title: Mimari
layout: default
parent: Ana sayfa
nav_order: 4
---

# Mimari
{: .no_toc }

## İçindekiler
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Genel bakış {#overview}

BlueCaster, yüksek kaliteli Bluetooth codec'lerini Windows'a getirir. BlueCaster varsayılan olarak Windows ile birlikte gelen WinUSB sürücüsünü kullanır. Bu nedenle ayrı bir çekirdek modu sürücüsü yüklemeniz gerekmez.

- **Codec'ler**: LHDC V5, LDAC, aptX Adaptive, aptX HD, aptX Low Latency, aptX, Opus, AAC, SBC XQ ve SBC; ayrıca LE Audio üzerinden LC3.
- **Windows'un kendi Bluetooth yığını**: A2DP için yalnızca SBC, klasik aptX ve AAC'yi (yalnızca Windows 11'de) destekler. Diğer codec'leri BlueCaster ekler.
- **Aktarım**: varsayılan olarak **BTstack + WinUSB**. Bu durumda BlueCaster'ın tüm kodu kullanıcı modunda çalışır, bu nedenle sürücü imzalamaya gerek yoktur.
  - BlueCaster'ın bağdaştırıcı için kendi çekirdek modu sürücüsü, geliştirici modunda deneysel bir seçenek olarak geliştiriliyor. Bu sürücü WinUSB'nin yerini alır. Ayrıntılar [geliştirici notunda](../driver-method-dev).
- **Dil**: BlueCaster, 2.0 sürümünden beri Rust ile yazılmaktadır.
  - Değiştirilemeyen C kitaplıkları (BTstack ve codec kodlayıcıları) kaynak koddan derlenir ve küçük FFI crate'leri üzerinden çağrılır.
  - SBC kodlayıcısı dahil geri kalan her şey Rust'tır.

## İşlemler {#processes}

BlueCaster en fazla üç program olarak çalışır:

| Program | Ne zaman çalışır | Ne yapar |
|:--------|:-----|:-----|
| `bluecaster-core.exe` | BlueCaster çalıştığı sürece (pencere, Başlat menüsü veya **Windows ile başlat** tarafından başlatılır) | Bluetooth, ses yakalama ve kodlama, profiller ve ayarlar, bildirim alanı simgesi ve menüsü, IPC sunucusu. `--cli`, aynı çekirdeği bunun yerine bir konsolda çalıştırır |
| `bluecaster.exe` | Yalnızca bir pencere açıkken (son pencere kapatıldıktan 3 dakika sonra çıkar) | Ana pencere ve bildirim alanı açılır paneli (Rust, GPUI). Kendine ait durum tutmaz |
| `bluecaster-driver.exe` | Sürücü değişikliği veya anahtar içe aktarma için kısa süreliğine, yönetici haklarıyla (UAC) | Bir bağdaştırıcıya WinUSB'yi (veya BlueCaster'ın deneysel olan kendi sürücüsünü) atar, bağdaştırıcının önceki sürücüsünü geri yükler veya Windows Bluetooth'unun bir bağdaştırıcı için sakladığı bağlantı anahtarlarını okur (`windows-keys`), ardından çıkar. Ayrıca BlueCaster'ın kendi sanal ses sürücüsünün kablolarını yönetir ([`audio-cable`](../virtual-audio-driver-dev#commands-of-bluecasters-helper), deneysel) |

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
    ui["bluecaster.exe:<br>pencere ve bildirim alanı<br>açılır paneli<br>(GPUI)"]
    src["Windows sesi:<br>sistem geri döngüsü /<br>sanal cihaz /<br>tek uygulama"]
    subgraph core["bluecaster-core.exe"]
        ctl["Bildirim alanı menüsü /<br>IPC sunucusu / CLI (--cli)"] --> svc["Çekirdek hizmeti:<br>bağlantı durum makinesi,<br>codec seçimi, profiller,<br>yeniden bağlanma"]
        svc --> cap["WASAPI yakalama"]
        cap -- PCM --> enc["Kodlama hattı"]
        enc --> bt["BTstack"]
    end
    ui <-->|"kullanıcıya özel<br>adlandırılmış kanal"| ctl
    src --> cap
    bt -->|"WinUSB (nusb)"| usb["USB Bluetooth bağdaştırıcısı<br>(WinUSB sürücüsü)"]
    usb -. Bluetooth .-> hp["Kulaklık / hoparlör"]
    svc -->|UAC| drv["bluecaster-driver.exe<br>(yönetici haklarıyla):<br>bağdaştırıcı sürücüsünü atama / geri yükleme,<br>Windows bağlantı anahtarlarını okuma"]
    drv -->|SetupAPI| usb
```

- **Çekirdek bir Windows hizmeti değildir.**
  - Çekirdek, oturum açmış kullanıcının sıradan bir işlemi olarak çalışır, çünkü WASAPI geri döngüsü o kullanıcının oturumundaki sesi yakalar.
  - Oturum başına bir mutex yalnızca tek bir örneğe izin verir. Çekirdek ikinci kez başlatıldığında pencere açılır.
  - [BlueCaster hizmeti](integration#the-service-pipe) bu kuralın istisnasıdır. Bu hizmet, oturum açma ekranında Bluetooth klavye ve fareleri kullanmak için bir geliştirici modu prototipidir. Çekirdeği hizmet çalıştırır, sesi ise kullanıcının oturumundaki bir oturum aracısı yakalar ve çalar.
- **Bildirim alanı çekirdeğe aittir.**
  - Bildirim alanı simgesinin sağ tık menüsü (aç, cihazlar, akış ve bağdaştırıcı işlemleri, çıkış) pencereyi başlatmadan anında açılır.
  - Sol tık, Ayarlar'a bağlı olarak açılır paneli veya ana pencereyi açar.
- **Pencere yalnızca durumu gösterir.**
  - Pencere, çekirdeğin durumunun bir anlık görüntüsünü, ardından her değişikliği alır.
  - Pencereyi kapatmak veya pencerenin çökmesi sesi durdurmaz.
  - Kapatma pencereyi yalnızca gizler, bu nedenle pencere bildirim alanından anında yeniden açılır.
- **Linux ve macOS, Windows'tan farklıdır.**
  - Linux'ta çekirdek, simgesini yalnızca masaüstünde bildirim alanı varsa gösterir. Simgeye tıklamak pencereyi açar. Simge de pencere de henüz gerçek bir Linux masaüstünde test edilmedi.
  - Wayland'da bir pencerenin öne gelip gelemeyeceğine masaüstü karar verir. Simgeye tıkladığınızda çekirdek, masaüstünün iznini (etkinleştirme belirteci) pencereye iletir. Masaüstü belirteç sağlamazsa pencere diğer pencerelerin arkasında kalabilir.
  - macOS'ta bildirim alanı simgesi yerine menü çubuğunda bir simge vardır. Bu simgeyi kullanarak BlueCaster'dan çıktığınızda çekirdek de durur.
  - macOS'ta çekirdeğin bildirimlerini pencere işlemi gösterir, kısayol tuşlarını da o kaydeder. Çünkü macOS bu iki özelliği yalnızca uygulamalara sunar. Oturum açıldığında başlatma, bildirimler ve kısayol tuşları henüz bir Mac'te test edilmedi.
  - `bluecaster-core`, `--cli` olmadan başlatıldığında çalışmaya devam eder ve diğer programlar çekirdeği yuvası üzerinden denetler.
  - Yuvaya yalnızca tek bir çekirdek sahip olabilir. İkinci bir çekirdek başlatılırsa BlueCaster'ın zaten çalıştığını bildirir.
  - `bluecaster-core --quit`, Ctrl+C ve `SIGTERM` akışı durdurur, bağdaştırıcıyı serbest bırakır ve yuvayı kaldırır.
- **Komut satırı aynı çekirdeği kullanır.** `bluecaster-core.exe --cli`, çekirdeği bildirim alanı ve IPC olmadan çalıştırır. Emülatör testi bu modu kullanır.

## Aktarım: BTstack + WinUSB {#transport-btstack--winusb}

BlueCaster, Windows Bluetooth yığınını hiç kullanmaz ve doğrudan bir USB Bluetooth bağdaştırıcısıyla iletişim kurar.

- **WinUSB**: Microsoft'un imzalı genel USB sürücüsü.
- **BTstack**: kaynak kodu erişilebilir bir Bluetooth yığını (ticari olmayan lisans). BTstack; HCI, L2CAP, AVDTP ve A2DP'yi kullanıcı modunda uygular.

**Avantajlar**:
- Sürücü imzalama maliyeti yok
- Test imzalama modu gerekmez
- Secure Boot'u devre dışı bırakmak gerekmez
- Tüm kod kullanıcı modunda çalışır (hata ayıklama daha kolay)

**Dezavantajlar**:
- Ayrı bir USB Bluetooth bağdaştırıcısı gerekir (Windows'un yerleşik Bluetooth'undan bağımsız)
- Bağdaştırıcı WinUSB kullandığı sürece Windows'un kendi Bluetooth'u bu bağdaştırıcıyı kullanamaz; [Windows ile paylaşım](../shared-radio-dev) bunun istisnasıdır (deneysel, geliştirici modu)
- USB bağdaştırıcısı cihazları bir taramayla (GAP inquiry) bulur veya kullanıcı cihazın adresini elle girer

**Nasıl çalışır**:
1. Kullanıcı bir USB Bluetooth bağdaştırıcısına uygulamada (**Bağdaştırıcılar > WinUSB sürücüsüyle değiştir**, bkz. [Sürücü atama](#driver-assignment)) veya Zadig ile WinUSB atar
2. `hci-transport` crate'i, bağdaştırıcıyı `nusb` ile WinUSB üzerinden açar ve HCI aktarımı olarak BTstack'e bağlar

```mermaid
sequenceDiagram
    participant App as BlueCaster (BTstack)
    participant Ad as USB bağdaştırıcısı
    participant Sink as Kulaklık
    App->>Ad: WinUSB üzerinden açma,<br>HCI Reset / başlatma
    opt Bağdaştırıcıya üretici yazılımı gerekiyor
        App->>Ad: Üretici yazılımı yükleme
    end
    App->>Sink: ACL bağlantısı
    Note over App,Sink: İlk bağlantıda SSP Just Works<br>(bağlantı anahtarı kaydedilir)
    App->>Sink: L2CAP kanalı, PSM 0x0019<br>(AVDTP sinyalleşmesi)
    App->>Sink: AVDTP DISCOVER / GET_CAPABILITIES
    Sink-->>App: Akış uç noktaları ve codec'ler
    App->>Sink: SET_CONFIGURATION<br>(seçilen codec), OPEN, START
    loop Akış sürerken
        App->>Sink: L2CAP üzerinden AVDTP medya paketleri
    end
```

### USB kurtarma adımları {#usb-recovery-steps}

USB aktarımı, gerçek bağdaştırıcıların v1'de ihtiyaç duyduğu kurtarma adımlarını korur. Böylece sonraki oturum boşta bir denetleyiciyle başlar:

- Bağdaştırıcıyı açarken olay ve ACL kanallarını sıfırlar
- Başarısız bir olay okumasını yeniden dener
- HCI komutlarına zaman aşımı uygular
- Bağdaştırıcıyı kapatırken HCI Reset gönderir (hâlâ önyükleyicisinde olan bir denetleyici hariç)

### USB üzerinde BlueCaster'ın kendi yığını {#bluecasters-own-stack-on-usb}

BlueCaster'ın kendi yığını (`bt-stack-host`) aynı USB aktarımını kullanır. Windows dışındaki tek yığın budur. Windows'ta `BLUECASTER_STACK=rust` ortam değişkeni, geliştirme için bu yığını seçer.

- **Linux**: Aktarım, bağdaştırıcıyı usbfs üzerinden Linux çekirdeğinin Bluetooth sürücüsünden devralır ve kapanırken bağdaştırıcıyı bu sürücüye geri verir. Kulaklık seti mikrofonu izokron transferleri kullanır. BlueCaster ile gelen `nusb` kopyasına bu transferlerin desteği eklenmiştir.
- **macOS**: Aktarım, bağdaştırıcıya IOKit üzerinden erişir. Kulaklık seti mikrofonu, Linux'ta olduğu gibi izokron transferleri kullanır. Mikrofon henüz bir bağdaştırıcıyla test edilmedi.
- **Üretici yazılımı**: `bt-stack`, denetleyiciyi kurmadan önce `bt-chips` içindeki yonga yükleyicilerini çalıştırır. `realtek_common` çoğu Realtek yongasını (RTL8761B ve diğerleri) kapsar. `bt-stack`, yükleyicisi olmayan Realtek yongalarını reddeder.
- **Paket sırası**: Olaylar ve ACL verileri farklı USB uç noktalarından gelir, bu nedenle sırasız gelebilir. `bt-engine`, yeni bir bağlantının verilerini o bağlantıyı bildiren olay gelene kadar bekletir.
- **LE Audio**: `bt-stack-host` ayrıca LE Audio, Auracast yayınları ve işitme cihazları (ASHA) üzerinden ses çalmayı destekler. LE Audio alıcısı aracı da bu yığında çalışır. Bu bölüm şimdiye kadar yalnızca emülatörle çalıştırıldı. `bt-engine`, bulk kanalından alınan ISO verilerini akış tanıtıcısından (handle) tanır.

### Çekirdeğin Bluetooth sürücüsü üzerinde BlueCaster'ın kendi yığını (Linux) {#bluecasters-own-stack-over-the-kernels-bluetooth-driver-linux}

Bu yolda bağdaştırıcı Linux çekirdeğinin Bluetooth sürücüsünde kalır ve üretici yazılımını bu sürücü yükler. BlueCaster, denetleyiciyle HCI paketlerini kullanıcı kanalı modundaki ham bir HCI yuvası üzerinden alıp verir. Bu mod, denetleyiciyi tek bir programın özel kullanımına verir.

- **Yardımcı program**: Kanalı açmak için `CAP_NET_ADMIN` yetkisi gerekir. Bu yetki yalnızca `bluecaster-hci-open` programında vardır. BlueCaster çekirdeği, yardımcı programı bir yuva çiftinin bir ucunu standart girişi olarak vererek başlatır. Yardımcı program denetleyiciyi kapatır, kanalı açar, yetkiyi bırakır, yuvayı BlueCaster çekirdeğine aktarır ve çıkar. `hci-open-proto`, yardımcı programın bağımsız değişkenlerini ve BlueCaster çekirdeğine verdiği yanıtları tanımlar.
- **Üretici yazılımı**: `bt-stack` yonga yükleyicilerini atlar, bu nedenle Realtek yongaları da çalışır.
- **Paketler**: Her okuma ve her yazma tam bir paket taşır. Yuva, 1023 bayttan fazla veri içeren ACL paketlerini reddeder. Bu nedenle `bt-engine` paketleri bu sınırın içinde tutar.
- **Desteklenmeyen**: Ses bağlantıları. Linux çekirdeği paketleri kabul eder ama bağdaştırıcıya göndermez.
- **Geri verme**: Yuva kapandığında, çökmeden sonra bile, Linux çekirdeği denetleyiciyi kapalı durumda sisteme geri verir. Normal çıkışta BlueCaster önce denetleyiciyi sıfırlar. Çökmeden sonra bağlı kulaklıklar, denetleyici yeniden açılana kadar bağlı kalır.

`bluecaster-emu-test` programının `hci-socket` test grubu, bu yolu Linux çekirdeğindeki sanal bir USB bağdaştırıcısıyla test eder. `usb` grubu, aynı sanal bağdaştırıcıyla usbfs üzerinden ses bağlantılarını test eder.

### İki yol arasında seçim (Linux) {#choosing-between-the-two-paths-linux}

`bluecaster-core` içindeki `adapter_way`, her fiziksel bağdaştırıcıyı bir kez listeler ve nasıl açılacağına karar verir. Linux çekirdeğinin denetleyicisini USB cihazıyla örnek kimliğine göre eşleştirir. USB'ye bağlı olmayan yerleşik bir denetleyici yalnızca Linux çekirdeğinin sürücüsünü kullanabilir.

- **Otomatik**: USB cihazına erişilebiliyorsa ve yonga üretici yazılımı gerektirmiyorsa BlueCaster bağdaştırıcıyı doğrudan açar. Yonga üretici yazılımı gerektiriyorsa BlueCaster, bu yazılımı zaten yüklemiş olan Linux çekirdeği sürücüsünü kullanır. BlueCaster'ın kendi yükleyicileri henüz gerçek donanımda test edilmedi. Yalnızca bir yol çalışıyorsa BlueCaster o yolu kullanır.
- **Zorunlu**: `adapter_way` ayarı (`direct` veya `system`) ya da `--adapter-way` seçeneği tek bir yolu seçer. `--hci-socket hci0` bu seçimi atlar ve belirtilen denetleyiciyi Linux çekirdeğinin sürücüsü üzerinden açar.
- **İki yol da çalışmıyorsa**: Bağdaştırıcı listesi nedeni gösterir. Akış başlatma da aynı iletiyle başarısız olur.
- **Yeniden takma**: BlueCaster, yığın her başladığında yolu yeniden seçer. Linux çekirdeği denetleyiciye farklı bir numara verebileceği için bağdaştırıcı, örnek kimliğiyle hatırlanır.
- **Başarısız üretici yazılımı yüklemesi**: BlueCaster, yolu seçmeden önce üretici yazılımı dosyalarının bulunup bulunmadığını denetler. Dosyaların bağdaştırıcıya yüklenmesi daha sonra başarısız olursa BlueCaster diğer yola geçmez.

## Crate yapısı {#crate-structure}

Kod, tek bir Cargo çalışma alanıdır (`Cargo.toml` deponun kökünde).

- **Kitaplıklar**: `crates/<layer>/<crate>`, her katman için bir klasör.
- **Programlar**: `app/src/core`, `app/src/ui`, `app/src/driver` ve `app/src/hci-open`.
- Depoya dahil edilmiş `aptx-adaptive` crate'i, `codec-aptx-adaptive`'in yol bağımlılığıdır ve çalışma alanının dışında kalır.
- Yalnızca `*-sys` crate'leri (`win-sys` dahil) ve `crates/vendored` içindeki üçüncü taraf crate'ler `unsafe` kod içerebilir. Bu kuralı CI denetler.

Ses, katmanlardan şu sırayla geçer: audio → codecs → processing → profiles → stack → transport. `cargo tree` bugün şu kuralları doğrular:

- transport crate'leri yığına (`btstack-sys`, `bt-host`) bağlı değildir.
- processing crate'leri de yığına bağlı değildir.
- `vendor-control` da yığına bağlı değildir. Bağlı bir cihazla yalnızca `link-api` içindeki trait'ler üzerinden iletişim kurar. Bu trait'leri iki yığın da uygular.
- `bluecaster-core` da çalışan yığını yalnızca `bt-api` üzerinden çağırır. Bir yığının başlatıldığı yapılandırma `bt-config` içindedir. Belirli bir yığının adı yalnızca `stack.rs` içinde geçer: Windows'ta `bt-host` veya BlueCaster'ın kendi `bt-stack-host` yığını. Anahtar dosyalarını `bt-store`, HCI yakalamayı `bt-hci` sağlar.
- Yığın, kodlayıcılara bağlı değildir ve hiçbir codec'i tanımaz. Yığın, akış uç noktalarını ve her yapılandırmayı `bt-api` üzerinden ham codec bilgisi olarak alır ve bir cihazın yeteneklerini de aynı biçimde yukarı iletir.
- Yığın, işletim sistemini çağıran hiçbir crate'e dolaylı olarak bile bağlı değildir. Başlangıçta çekirdek, aktarımı `bt-hci` içindeki `TransportSource` trait'i olarak yığına verir.

Düz oklar, bir crate'ten kullandığı crate'lere doğru gider.

```mermaid
flowchart LR
    core["bluecaster-core"] --> api["bt-api / link-api<br>(trait'ler)"]
    vendor["vendor-control"] --> api
    host["bt-host<br>(BTstack)"] -.->|"uygular"| api
    own["bt-stack-host<br>(BlueCaster'ın yığını)"] -.->|"uygular"| api
    own --> run["bt-stack"]
    run --> eng["bt-engine"] --> proto["bt-proto"]
    host --> mq["media-queue"]
    run --> mq
    pipe["pipeline"] --> mq
    host --> hci["bt-hci<br>(TransportSource)"]
    run --> hci
    usb["hci-transport"] -.->|"uygular"| hci
```

Diğer bağımlılıklar bu sırayı henüz izlemez. Örneğin `auracast`, `stack` içindeki `bt-api` crate'ini kullanır.

İşletim sistemini çağıran kod, bundan sorumlu katmanda kalır:

- platform katmanı
- audio katmanının cihaz crate'leri (`audio-capture`, `audio-render`, `audio-devices`)
- iki işlemin ses için paylaştığı belleği sağlayan `pcm-link`
- bağdaştırıcı bağlantısını sağlayan `hci-transport`
- klavye ve fare girişini Windows'a ileten `input-helper`
- `app/src` içindeki programlar ve pencere programının parçası olan `ui-host`

Diğer crate'ler, işletim sisteminden gerekenleri bir hook veya trait aracılığıyla alır. Uygulamasını, sistemin o bölümünden sorumlu crate sağlar. Başlangıçta `bluecaster-core.exe`, çekirdeğe bir `os-api` uygulaması verir. Çekirdek de hook'ların çoğunu bununla ayarlar (`os_hooks`).

`python tools/check_layers.py` bu kuralları denetler ve CI'da da çalışır. Betik, her istisnayı gerekçesiyle birlikte listeler.

| Klasör | Crate | Ne yapar |
|:--|:--|:--|
| `crates/audio` | `audio-capture` | WASAPI yakalama (`wasapi` crate'i): sistem geri döngüsü, sanal cihaz, tek uygulama (işlem geri döngüsü), BlueCaster'ın kendi sanal kablosu; Linux'ta PipeWire yakalama (`pipewire` crate'i): varsayılan çıkış cihazı, BlueCaster'ın kendi çıkış cihazı, tek uygulama; macOS'ta Core Audio yakalama (`cpal` crate'i): bir çıkış veya giriş cihazı, tek bir uygulama; uygulama listesi, test sesi, duran bir kaynağın yeniden açılması (`supervise`) |
| `crates/audio` | `audio-render` | Çalma: kulaklık seti mikrofonunu ve A2DP alıcı aracının müziğini bir çıkış cihazında çalma (WASAPI, Core Audio veya PipeWire), Linux'ta BlueCaster'ın kendi mikrofon cihazı, WAV dosyaları, ikinci bir çıkışta test sinyalleri |
| `crates/audio` | `audio-devices` | Sistemin ses cihazları: cihaz listeleri, varsayılan cihaz, çıkış ses düzeyi, uygulama başına ses düzeyi (Ses karıştırıcısı, yalnızca Windows ve Linux) |
| `crates/audio` | `audio-driver-proto` | Uygulama ile BlueCaster'ın kendi sanal ses sürücüsü arasındaki iletiler |
| `crates/audio` | `pcm-link` | İki işlem arasında PCM: paylaşılan bellekte kilitsiz bir halka arabellek ve bir uyandırma olayı |
| `crates/audio` | `resample` | Ses API'si örnekleme hızını dönüştürmeyen sistemlerde akış sesinin hızını dönüştürür. Bant sınırlıdır ve bir ses geri çağrısında güvenle çalışabilir |
| `crates/audio` | `test-signal` | Ölçümler için test sinyalleri (ton, tarama, gürültü, tıklama) ve bunların WAV dosyaları |
| `crates/codecs` | `ldac-sys`, `openaptx-sys`, `fdkaac-sys`, `lhdcv5-sys`, `opus-sys`, `ssc-sys`, `lc3-sys` | C kodlayıcılarını derler ve kullanıma sunar. Her kitaplık için ayrı bir crate vardır, böylece her lisans ayrı kalır |
| `crates/codecs` | `ldacdec-sys`, `lhdcv5-dec-sys` | A2DP alıcı aracının LDAC ve LHDC V5 kod çözücülerini derler ve kullanıma sunar |
| `crates/codecs` | `sbc-voice-sys` | BTstack ile gelen codec'leri yığından ayrı derler: SBC kod çözücüsü, mSBC kodlayıcısı ve kod çözücüsü, CVSD paket kaybı gizleme |
| `crates/codecs` | `a2dp-caps` | Kodlayıcılar olmadan A2DP codec'lerinin kimlikleri ve anlaşmanın türleri: codec tablosu (`CodecKind`), SBC ve AAC Codec Information düzeni, `Negotiate` trait'i ve okuduğu `Offer`, yapılandırma türleri, geliştirici modunun geçersiz kılma ayarları |
| `crates/codecs` | `codec-api` | Kodlayıcı sözleşmesi: yapılandırma ve hata türleriyle birlikte `Encoder` trait'i ve codec tanımlayıcısı trait'i `Codec`; tek bir codec'e özgü hiçbir şey içermez |
| `crates/codecs` | `codec-sbc`, `codec-aac`, `codec-aptx`, `codec-aptx-adaptive`, `codec-ldac`, `codec-lhdcv5`, `codec-opus`, `codec-ssc`, `codec-lc3`, `codec-g722` | Her codec ailesi için, ailenin kodlayıcısını içeren bir crate. A2DP ailelerinin crate'leri ayrıca ailenin Codec Information'ını okuyan kodu (her zaman derlenir) ve codec'lerinin tanımlayıcılarını (`Codec`) içerir. SBC kodlayıcısı, Bluedroid kodlayıcısının Rust'a aktarımıdır ve SBC XQ ile FastStream için de kullanılır; G.722 Rust ile yazılmıştır; diğer kodlayıcılar güvenli sarmalayıcılardır |
| `crates/codecs` | `codec` | Kayıt merkezi: her codec'in anlaşmasını ve tanımlayıcısını verir (`codec::negotiation`, `codec::descriptor`), kodlayıcısını oluşturur, bir cihazın sunduklarını tutar (`codec::caps::RemoteCaps`) ve codec'i seçer. Her codec ailesinin, kodlayıcısını derlemeye ekleyen bir feature'ı vardır. Feature kapalıyken BlueCaster codec'i cihazın sundukları arasında yine tanır ama hiçbir zaman kullanmaz |
| `crates/codecs` | `aptx-adaptive` | Rust ile yazılmış aptX Adaptive kodlayıcısı (AKS-Logic/aptx-adaptive-linux'tan alınmıştır, MIT) |
| `crates/codecs` | `le-game-codec` | Oyun modu: LE Audio destekli oyun bağdaştırıcılarının (dongle) oyun codec'i, bir kodlayıcı ve bir kod çözücü |
| `crates/codecs` | `a2dp-sink` | A2DP alıcı aracının alma tarafı: bir kaynağın gönderdiklerini paketlerden çıkarır ve çözer |
| `crates/processing` | `pipeline` | PCM halka arabellekleri, biçim dönüştürme, kanal indirme, kodlama, medya yükleri, gönderim temposu, ABR |
| `crates/processing` | `media-queue` | Kodlanmış sesi kodlama iş parçacıklarından yığına taşır: medya paketi halkası, LE Audio SDU kuyrukları, bağlantı istatistikleri |
| `crates/processing` | `le-stream` | Kodlama iş parçacıkları ile LE Audio kodunun ortak kullandığı bölüm: bir akışın yapılandırması (kanallar, codec, zamanlama) ve ikisi arasındaki kodlanmış ses kuyruğu |
| `crates/processing` | `multi-output` | Tek bir yakalamayı birden çok çıkışa gönderir: çıkışları eşzamanlı tutan gecikmeler, her kulak için bir çıkıştan oluşan çift, çıkışların paylaştığı bit hızı |
| `crates/processing` | `chain-api` | Ses işleme modüllerinin sözleşmesi: ses çıkışlara dağıtılmadan önceki uzamsal işleme için bir trait, tek bir çıkışın işlenmesi için bir trait ve ses çalarken bir modülün ayarlarını değiştirmenin yolu |
| `crates/processing` | `spatial-matrix` | Matris karıştırıcı (geliştirici modu), ilk uzamsal modül: kaynağın kanallarını her çıkış için karıştırır ve çıkışın gecikmesini, polaritesini, ekolayzerini ve crossover filtresini uygular |
| `crates/processing` | `dsp`, `speaker-layout` | Ekolayzer, gürültü kapısı ve sınırlayıcı; her kanalın hoparlörü ve stereoya indirme |
| `crates/profiles` | `le-audio` | LE Audio: BTstack ve Windows olmadan mantık (atanmış numaralar, LTV, PACS / ASCS PDU'ları, ön ayarlar, CSIP / VCP / MCP / CCP modelleri) |
| `crates/profiles` | `auracast` | Auracast yayınları: yayının yapılandırması ve ses düzeyi, iki bağdaştırıcıdan gönderilen 5.1, alıcılara yayını çalmalarını söyleyen yardımcı |
| `crates/profiles` | `voice-link` | Kulaklık seti mikrofonunun sesi: yukarı bağlantı için kanal sayısı azaltılan yakalama ve SCO yükleri üzerinden CVSD / mSBC / LC3-SWB ses codec'leri. `audio-render`, mikrofon sesini seçilen çıkış cihazında çalar veya Linux'ta uygulamalara giriş cihazı olarak sunar |
| `crates/profiles` | `lan-audio` | PC ses bağlantısı: yerel ağ üzerinden bir PC'den diğerine PCM, eşleştirilmiş ve şifreli |
| `crates/profiles` | `hid-types`, `hid-input`, `hid-bridge`, `input-helper` | Klavyeler ve fareler: HID raporları tuş ve fare olaylarına çözülür. Kullanıcının oturumundaki bir yardımcı işlem bunları Windows'a iletir. `hid-types`, `bt-api`'nin kullandığı giriş türlerini içerir. `hid-bridge`, oyun kumandalarını ve dokunmatik yüzeyleri Windows'ta USB cihazı olarak gösterir. |
| `crates/profiles` | `link-api` | Yığının üstündeki kodun bağlı bir cihazla iletişim kurmak için kullandığı API: RFCOMM, L2CAP, GATT ve SDP için birer trait ve veri türleri. Bunların tümü `bt-api` içinde de bulunur |
| `crates/profiles` | `vendor-control` | Kulaklık üreticilerinin kendi denetim protokolleri (gürültü denetimi, ekolayzer, çoklu bağlantı, pil, codec ayarları); RFCOMM, klasik L2CAP ve GATT üzerinden |
| `crates/stack` | `btstack-sys` | BTstack'i `cc` (MSVC) ile derler; elle yazılmış FFI bildirimleri ve güvenli sarmalayıcılar, `btstack_config.h`. BTstack yalnızca kendi çalışma döngüsü iş parçacığında çağrılabilir; bunu `!Send` olan `Stack` belirteci zorunlu kılar |
| `crates/stack` | `bt-host` | BTstack'i komutlar ve türü belirli olaylarla yönetilen kendi iş parçacığında çalıştırır: GAP, A2DP Source, AVRCP, SDP, doğrudan geçiş için RFCOMM kanalları (`rfcomm.*`), bir cihazın SDP hizmetleri, AFH, `bt-chips` içindeki yonga yükleyicilerini, yonga yoklamasını ve yonga betiklerini çalıştırma, LE Audio (`le/`) |
| `crates/stack` | `bt-config` | Yığını başlatmak için gerekenler, yığının kendisi olmadan: `HostConfig`, bağdaştırıcının adı, AFH kanal ilkesi, medya paketlerini atma zaman aşımı |
| `crates/stack` | `bt-api` | Yığının üstündeki kodun kullandığı, yığından bağımsız API: her rol için bir trait (A2DP akışı, ses düzeyi ve düğmeler, ses bağlantısı, LE Audio, yayınlar, işitme cihazları, klavyeler ve fareler, eşleştirme, cihaz arama, RFCOMM, L2CAP, GATT, SDP), bunların veri türleri ve ham codec bilgisi olarak A2DP akış uç noktaları. Trait'leri `bt-host` (`BtHost`) ve `bt-stack-host` (`StackHost`) uygular |
| `crates/stack` | `bt-store` | Eşleştirme dosyaları: bağlantı anahtarları, LE bağları, Windows'tan alınan LE anahtarları, koordineli kümeler, GATT önbelleği ve HID tanımlayıcıları. Bu dosyaları çalışan yığın kullanır; yığın durdurulmuşken ise çekirdek değiştirir |
| `crates/stack` | `bt-stack-host` | `bt-api` arkasında BlueCaster'ın kendi yığını: bağlantı ilkesi, bağlantı anahtarları, olaylar ve günlük satırları |
| `crates/stack` | `bt-stack` | `bt-engine`'i aktarım, HCI yakalama, zamanlayıcılar ve medya kuyruğuyla birlikte kendi iş parçacığında çalıştırır. Önce `bt-chips` içindeki yonga yükleyicilerini çalıştırır. Yonga yoklamasını ve yonga betiklerini de çalıştırır |
| `crates/stack` | `bt-engine` | BlueCaster'ın kendi yığınının G/Ç, iş parçacığı ve saat içermeyen durum makineleri: HCI, ACL bağlantıları, L2CAP, SDP, AVDTP kaynağı ve alıcısı, AVRCP, RFCOMM, HFP, HID ana bilgisayarı ve GATT istemcisi, eşleştirme ve ISO akışlarını içeren LE |
| `crates/stack` | `bt-proto` | `bt-engine` için Bluetooth paketlerini oluşturur ve ayrıştırır: HCI, L2CAP, SDP, AVDTP, AVRCP, RFCOMM, HFP, ATT, SMP, RTP. Durum tutmaz |
| `crates/transport` | `bt-hci` | Yığın ile HCI aktarımları arasındaki sözleşme: paketler, USB denetim istekleri, yığına dönüş yolu; HCI yakalama (`.pklg`) |
| `crates/transport` | `hci-transport` | `nusb` ile (WinUSB, macOS'ta IOKit, Linux'ta usbfs) veya BlueCaster'ın kendi Windows sürücüsü üzerinden USB HCI ("H2"), sanal bir denetleyiciye (`tools/bluecaster-emu`) TCP üzerinden H4 ve Linux'ta `bluecaster-hci-open` programının açtığı ham yuva üzerinden HCI. Ayrıca bir bağdaştırıcıyı sistemin kendi Bluetooth yığınıyla paylaşır (`shared`, deneysel) |
| `crates/transport` | `bt-chips` | HCI başlatmasından önce denetleyiciyi hazırlama: yonga yükleyicileri (`bringup`), üretici yazılımı arama, yonga yoklaması ve yonga betikleri, yonga algılama |
| `crates/transport` | `hci-socket-sys` | Bir denetleyiciyi Linux çekirdeğinin Bluetooth sürücüsünden devralan Linux sistem çağrıları: yuvayı açma, denetleyiciyi kapatma, bağlama (bind). `bluecaster-hci-open` ve test alıcısı `bluecaster-sink` kullanır |
| `crates/transport` | `hci-open-proto` | BlueCaster çekirdeğinin `bluecaster-hci-open` programına verdiği bağımsız değişkenler ve yardımcı programın yanıtları |
| `crates/transport` | `driver-proto` | Uygulama ile BlueCaster'ın kendi USB sürücüsü arasındaki iletiler |
| `crates/transport` | `driver-logic` | BlueCaster'ın kendi USB sürücüsünün Windows'u çağırmadan verdiği kararlar. Böylece bu kararlar sürücü geliştirme seti olmadan test edilebilir. Yalnızca sürücü kullanır |
| `crates/transport` | `driver-info` | Windows'un bir USB bağdaştırıcısı ve sürücüsü hakkında bildikleri, düz veri olarak: kimlikleri ve durumuyla aygıt, sürücü paketlerinin INF dosyaları, Zadig gibi araçların oluşturduğu paketler, yüklü sürücü. `win-sys` bu verileri okur, `bt-chips` ve çekirdek kullanır |
| `crates/platform` | `win-sys` | Rust kitaplığı olmayan Win32 API'leri: MMCSS, varsayılan ses cihazı (IPolicyConfig), WLAN API (AFH), güç bildirimleri, Run anahtarı, medya tuşları, kanalın DACL'si, yetki yükseltme, WinUSB sürücü ataması (SetupAPI) ve Windows'un kendi Bluetooth'u (radyoları, eşleştirilmiş cihazları ve bağlantı anahtarları) |
| `crates/platform` | `mac-sys` | Güvenli bir Rust kitaplığı olmayan macOS API'leri: ses iş parçacıklarının zamanlanması, bir ses cihazının nasıl bağlı olduğu, ses düzeyi, varsayılan cihaz, cihazlar değiştiğinde gelen bildirimler, ortak saat, uyku ve uyanma, güç kaynağı, macOS sürümü, işlemin CPU süresi ve iş parçacıkları, App Nap'in işlem için devre dışı bırakılması, Wi-Fi kanalları, menü çubuğundaki simge, vurgu rengi, kayıt yapan uygulamalar, bir uygulamanın veya cihazın çaldığı sesi kaydeden tap'ler, uygulamanın bildirimleri, her uygulamada çalışan kısayol tuşları ve medya tuşlarına basılması. Diğer sistemlerde boştur |
| `crates/platform` | `linux-sys` | Güvenli bir Rust kitaplığı olmayan Linux hizmetleri: ses iş parçacıklarının önceliğini yükseltir (D-Bus üzerinden RealtimeKit ile veya Linux çekirdeğini doğrudan çağırarak); uyku ve uyanma, sistemle eşleştirilmiş cihazlar, medya oynatıcılar, masaüstü bildirimleri, bildirim alanı simgesi ve Wi-Fi frekansları (NetworkManager'dan) için D-Bus kullanır. Diğer sistemlerde boştur |
| `crates/platform` | `os-api` | Çekirdeğin işletim sisteminden ihtiyaç duydukları: her rol için bir trait (şifreli dosyalar, USB bağdaştırıcıları, Windows'un kendi Bluetooth'u, Wi-Fi, güç, sistem bilgileri, işlem, giriş, adlar) ve veri türleri |
| `crates/platform` | `os-host` | `os-api` trait'lerini uygular: Windows'ta `win-sys`, macOS'ta `mac-sys`, Linux'ta ise `linux-sys`, Linux çekirdeği ve D-Bus ile |
| `crates/platform` | `ipc` | Çekirdek ve pencerenin paylaştığı protokol türleri (serde; TypeScript türleri `ts-rs` ile üretilir), iletilerin çerçevelenmesi ve Linux ile macOS için Unix etki alanı yuvası |
| `crates/platform` | `service-trust` | BlueCaster hizmetinin durumunu Windows'a sorar ve bir kanalın gerçekten hizmete ait olduğunu doğrular |
| `crates/platform` | `session-host` | Oturuma bağlı işleri (cihaz listeleri, yakalama, çalma) tek bir cephe olan `SessionHost` arkasında, ya çekirdeğin işleminde ya da adlandırılmış kanal üzerinden oturum aracısında (`--session-agent`) çalıştırır |
| `crates/platform` | `extern-version` | Derleme sırasında `extern/` içindeki her kitaplığın `extern/versions.txt` dosyasındaki commit'te olduğunu denetler |
| `crates/app` | `bluecaster-core` (`core` klasörü) | Durum makinesi, yeniden bağlanmalar, uyku / devam etme, profiller, ayarlar ve v1'den geçiş, ses düzeyi eşitleme, çıkışı sessize alma, güncelleştirme denetimi, Realtek üretici yazılımı indirme, alıcı test istemcisi, istatistikler |
| `crates/app` | `ui-model` | Pencere olmadan pencerenin mantığı: çekirdeğin durumunun pencereden göründüğü hâli, çeviriler, biçimlendirme ve ekranların kuralları. Bunların tümünü düz `cargo test` kapsar |
| `crates/app` | `ui-host` | Pencere işleminin arayüz dışı işleri: çekirdeğe bağlantı, uygulama içi güncelleştirmeler (imzalar `minisign-verify` ile denetlenir), hizmet eklentisi, tek örnek denetimi ve günlük. Windows dışında hizmet eklentisi yoktur; güncelleştirmeler duyurulur ama yüklenmez |
| `crates/vendored` | `nusb`, `gpui-pre-windows`, `accesskit-windows` | BlueCaster'ın değiştirdiği üçüncü taraf crate'ler; crates.io sürümlerinin yerine kullanılır |
| `app/src` | `bluecaster-core-exe` (`app/src/core`) | `bluecaster-core.exe`: çekirdek, bildirim alanı (`tao` olay döngüsü üzerinde `tray-icon`, Linux'ta D-Bus), IPC sunucusu, `--cli` |
| `app/src` | `bluecaster-ui` (`app/src/ui`) | `bluecaster.exe`: GPUI (`gpui-kit`) üzerine kurulu ekranlar, denetimler ve tema, ayrıca bildirim alanı açılır paneli. macOS'ta menü çubuğunda bir simge (`os/macos`) vardır, açılır panel yoktur. Farklı olan kod `os/windows` ve `os/portable` içindedir |
| `app/src` | `bluecaster-driver` (`app/src/driver`) | `bluecaster-driver.exe`: yönetici haklarıyla çalışan yardımcı program. `audio-cable` komutları, ses sürücüsünün çalışma alanındaki `audio-cables` crate'ini (`drivers/bluecaster-audio/cables`) kullanır |
| `app/src` | `bluecaster-hci-open` (`app/src/hci-open`) | BlueCaster çekirdeği için bir denetleyiciyi Linux çekirdeğinin Bluetooth sürücüsünden devralan Linux yardımcı programı. Bağdaştırıcı paylaşılırken Linux çekirdeğinin sanal denetleyicilere yönelik aygıt düğümünü de açar |

## Ses yolu ve iş parçacıkları {#audio-path-and-threads}

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    out["Sistem ses çıkışı<br>(geri döngü / sanal cihaz /<br>tek uygulama)"]
    out --> cap["capture iş parçacığı:<br>WASAPI, olay güdümlü (genellikle float32, 44,1–96 kHz)"]
    cap -->|"kilitsiz halka<br>arabellek (PCM)"| enc["encode iş parçacığı:<br>dönüştürme, kanal indirme, kodlayıcı,<br>medya yükü + RTP üst bilgisi, ABR"]
    enc -->|"kilitsiz halka<br>arabellek (paketler)"| stack["bt-runloop iş parçacığı: BTstack → AVDTP → L2CAP → HCI"]
    stack --> usb["hci-transport → WinUSB → USB Bluetooth bağdaştırıcısı → radyo"]
    usb -.-> hp["Kulaklık / hoparlör"]
```

| İş parçacığı | Öncelik | İş |
|:-------|:---------|:-----|
| capture | MMCSS "Audio" | WASAPI'yi okur; sessiz aralıkları sessizlikle doldurur |
| encode | MMCSS "Pro Audio" | PCM'yi kodlayıcının giriş biçimine dönüştürür, tam kodlayıcı bloklarını kodlar (kalan kısım sonraki turu bekler) ve çerçeveleri medya yüklerine paketler. Paketlerin eşit aralıklarla gitmesi için yaklaşık 10 ms'lik turlarla çalışır |
| bt-runloop | -- | BTstack'in çalışma döngüsü; L2CAP gönderebildiği anda kuyruktaki bir paketi gönderir. Her paket kuyruğa eklendiğinde gönderim kuyruğu (64 paket), 100 ms (bağdaştırıcı paket atmıyorsa 350 ms) bekleyen paketleri en eskiden başlayarak atar. Yalnızca medya kanalının paketleri boşaltılabilir (flushable) olarak işaretlenir: bağdaştırıcı 100 ms içinde teslim edemediği paketi atar |
| USB | -- | WinUSB aktarımları: her IN kanalında (olaylar, ACL verileri) aynı anda üç okuma, komutlar için bir yazıcı ve ACL verileri için bir yazıcı (aynı anda en fazla 8 aktarım) |
| core | Normal | Durum makinesi, IPC (tokio; RFCOMM doğrudan geçişi için bağlantı başına kuyruklar), ayarlar, istatistikler (4 Hz), güncelleştirme denetimi |

- **Bellek ayırma ve kilit yok**: bir akış çalışmaya başladıktan sonra ses yolu bellek ayırmaz ve kilit almaz.
- **İstatistikler**: çekirdeğin saniyede dört kez okuduğu atomik sayaçlar.
- **BTstack erişimi**: BTstack iş parçacığı güvenli değildir, bu nedenle diğer iş parçacıkları BTstack'e bt-runloop iş parçacığında çalışan komutlar gönderir.

### Linux'ta iş parçacığı önceliği {#thread-priority-on-linux}

Yukarıdaki tablo Windows'taki öncelikleri gösterir. Linux'ta her ses iş parçacığı başlarken daha yüksek bir öncelik ister. `linux-sys` aşağıdaki yöntemleri sırayla dener ve işe yarayan ilk yöntemi kullanır:

1. RealtimeKit'ten alınan gerçek zamanlı öncelik. RealtimeKit, çoğu masaüstü ortamında bulunan bir sistem hizmetidir. Yalnızca bilgisayarın başında oturum açmış kullanıcılar için çalışır, SSH üzerinden çalışmaz.
2. Doğrudan ayarlanan gerçek zamanlı öncelik. Bu yöntem root için ve sınırı (`ulimit -r`) izin veren kullanıcılar için çalışır.
3. RealtimeKit'ten alınan -11 nice değeri.
4. Kullanıcının sınırı (`ulimit -e`) izin veriyorsa doğrudan ayarlanan aynı nice değeri.

Hiçbir yöntem işe yaramazsa iş parçacığı normal önceliğinde kalır. Günlük, her sonucu bir kez gösterir.

| İş parçacıkları | Gerçek zamanlı öncelik |
|:--------|:-------------------|
| Kodlama, Bluetooth yığını, USB aktarımları, HCI soketi | 20 |
| Yakalama (yalnızca sessiz aralıkları doldurur), test sesi, başka bir PC'den alınan ses | 15 |
| PC ses bağlantısının ağ iş parçacıkları | Yok, yalnızca nice değeri |

- **Yakalanan ses**, PipeWire'ın bir iş parçacığına gelir. Bu iş parçacığının önceliğini PipeWire belirler.
- **Kontrolden çıkan iş parçacıkları**: gerçek zamanlı bir iş parçacığı CPU'yu 150 ms boyunca ara vermeden kullanırsa `linux-sys`, BlueCaster'ın tüm ses iş parçacıklarını normal önceliğe döndürür. Ses çalmaya devam eder ve sistemin geri kalanı yanıt vermeyi sürdürür.

## Çekirdek ve IPC {#core-and-ipc}

Pencere, çekirdekle kullanıcının `\\.\pipe\bluecaster-<user SID>` adlandırılmış kanalı üzerinden iletişim kurar. Kanalın DACL'si yalnızca o kullanıcıya izin verir. İletiler, uzunluk önekli JSON çerçeveleridir.

Linux ve macOS'ta çekirdek aynı iletileri, yalnızca kullanıcının açabildiği bir Unix etki alanı yuvası üzerinden sunar. Yuvanın yolu için bkz. [Entegrasyon (IPC)](integration#socket).

### Bağlantı sırası {#connection-sequence}

Pencere, diğer istemciler gibi bağlanır. El sıkışma, olaylar ve istekler için bkz. [Entegrasyon (IPC)](integration#handshake).

- Çekirdek `reject` ile yanıt verirse pencere iki programın farklı sürümlerden olduğunu bildirir.
- Pencere bir revizyonu kaçırırsa yeni bir anlık görüntü ister.

### Hatalar, abonelikler ve diğer istemciler {#errors-subscriptions-and-other-clients}

- **Diğer programlar** aynı kanalı veya yuvayı kullanır; bkz. [Entegrasyon (IPC)](integration).
- **Hatalar** metin değil, parametreli kodlardır (örneğin `adapter.driver_missing`). Pencere hataları çevirir ve çözümü iletinin yanında gösterir.
- **Yüksek hızlı veriler** (bağlantı kalitesi, günlük) yalnızca bir ekran bu verilere abone olduğu sürece gönderilir.

### Bağlantı durum makinesi {#connection-state-machine}

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Connecting: Başlat
    Connecting --> Streaming: akış başladı
    Connecting --> Idle: durduruldu
    Connecting --> Error: başlatma / bağlantı /<br>codec hatası
    Streaming --> Reconnecting: bağlantı koptu
    Reconnecting --> Streaming: yeniden bağlandı
    Reconnecting --> Error: yeniden bağlanma<br>başarısız
    Reconnecting --> Idle: Durdur
    Streaming --> Idle: Durdur
    Error --> Connecting: Yeniden başlat
```

| Durum | Deneme sayısı |
|:----------|:---------|
| Başarısız bağlantı | En fazla 3 |
| Kopan bağlantı: kulaklık kapsama alanı dışında | Hemen 3, ardından yaklaşık 9 dakika içinde 10 deneme daha. Bir geliştirici modu ayarı sonraki denemeleri değiştirir |
| Kopan bağlantı: kapatılıp yeniden bağlanan kulaklık | En fazla 3 |
| Yığın yeniden başlatıldıktan sonra kopan bağlantı (uykudan veya bir bağdaştırıcı çalışmayı bıraktıktan sonra) | En fazla 10 |

BlueCaster, kapatılan veya başka bir cihaza geçen kulaklığa bağlanmayı denemez, çünkü bu, kulaklığın telefonla bağlantısını kesebilir. Bunun yerine kulaklığın yeniden bağlanmasını bekler.

Bilgisayar uyku moduna geçtiğinde çekirdek, kopan bağlantıyı hata saymadan BTstack'i durdurur. Bilgisayar uyandıktan sonra çekirdek yeniden bağlanır.

## Sürücü atama {#driver-assignment}

Windows 8 ve sonraki sürümler, Microsoft tarafından imzalanmış WinUSB sürücüsünü (`winusb.inf`) içerir. `bluecaster-driver.exe`, Aygıt Yöneticisi'ndeki "Sürücüyü güncelleştir > Bilgisayarımdaki kullanılabilir sürücüler listesinden seçmeme izin ver > WinUsb Device" işleminin yaptığını SetupAPI üzerinden yapar:

1. Bağdaştırıcıyı cihaz örneği kimliğiyle açar.
2. WinUSB'nin bağdaştırıcı için bir cihaz arabirimi kaydetmesi amacıyla `Device Parameters` altına bir `DeviceInterfaceGUIDs` değeri yazar.
3. `%SystemRoot%\INF\winusb.inf` dosyasının "WinUsb Device" modelini seçer ve `DiInstallDevice` ile yükler.
   - Yerleşik sürücü imzalı olduğu için sertifika yüklenmez.
   - Zadig / libwdi ise ürettikleri INF'yi kendinden imzalı bir sertifikayla imzalar.
4. **Geri yükleme**: cihazı kaldırır (`DiUninstallDevice`) ve cihazları yeniden numaralandırır.
   - Windows, en yüksek dereceli sürücüyü yeniden seçer (normalde `BthUSB` veya üreticinin sürücüsü).
   - Bağdaştırıcının önceki sürücüsü ayarlar klasörüne (`adapters\driver\`) kaydedilir ve geri yüklemeden sonra sonuç bu kayıtla karşılaştırılır.
   - `restore --records <folder>`, kaydedilmiş tüm bağdaştırıcıları yönetici haklarıyla tek bir çalıştırmada geri yükler. Kaldırma programı bu komutu kullanıcıya sorduktan sonra kullanır.

**Yetki yükseltme**:
- Çekirdek hiçbir zaman yönetici olarak çalışmaz.
- Atama veya geri yükleme için çekirdek, yardımcı programı bir UAC istemiyle (`ShellExecuteEx` "runas") başlatır ve yardımcı programın JSON sonucunu okur.
- Bağdaştırıcıları ve sürücülerini listelemek için yönetici hakları gerekmez.

**BlueCaster'ın kendi sürücüsü** (deneysel, geliştirici modu):
- `assign --method driver`, bağdaştırıcıya WinUSB yerine BlueCaster'ın kendi sürücüsünü yükler. `--method` verilmezse yardımcı program WinUSB atar.
- Sürücü paketi, `bluecaster-driver.exe` dosyasının yanındaki `driver` klasöründe olmalıdır. Henüz hiçbir sürüm bu paketi içermediğinden atama `driver_package_missing` hatasıyla başarısız olur.
- **Geri yükleme** her iki sürücüde de aynı şekilde çalışır.
- Sürücü ve güncel durumu [geliştirici notunda](../driver-method-dev) açıklanır.

```mermaid
sequenceDiagram
    participant Core as bluecaster-core
    participant Drv as bluecaster-driver (yönetici haklarıyla)
    participant Win as Windows (SetupAPI)
    Core->>Drv: UAC istemiyle başlatma
    alt Atama
        Drv->>Win: Device Parameters altında<br>DeviceInterfaceGUIDs
        Drv->>Win: winusb.inf yükleme<br>(WinUsb Device)
    else Geri yükleme
        Drv->>Win: cihazı kaldırma<br>ve yeniden numaralandırma
        Win->>Win: en iyi sürücüsünü yeniden seçer
    end
    Drv-->>Core: sonuç (JSON)
```

## Temel modüller {#key-modules}

### Codec seçimi (`codec::caps`) {#codec-choice-codeccaps}

`codec::caps`, uzak cihazın ne sunduğunu okur ve hangi codec, örnekleme hızı ve kaliteyle akış yapılacağına karar verir.

```mermaid
flowchart TD
    mode{"Profildeki codec"} -->|"Otomatik"| pick["Otomatik'in seçtiği<br>codec ile akış"]
    mode -->|"Belirli bir codec"| offers{"Cihaz bu codec'i<br>sunuyor mu?"}
    offers -->|"Evet"| use["Seçilen codec ile akış"]
    offers -->|"Hayır"| forced{"Yine de kartında seçildi mi?<br>(codec_forced)"}
    forced -->|"Evet"| use
    forced -->|"Hayır (profil veya --fallback)"| pick
    forced -->|"Hayır (komut satırı)"| err["Hata bildirilir"]
```

- **Uzak cihazın yetenekleri**: standart SBC ve AAC öğelerini ve üretici codec'lerini ayrıştırır.
  - aptX LL her iki üretici kimliğiyle de tanınır.
  - aptX Adaptive, R1 ve R2 alıcılarında tanınır ve yalnızca 48 kHz stereo ile kullanılabilir.
- **Codec seçimi**: Otomatik, uzak cihazın sunduğu codec'ler arasından ses kalitesi en yüksek olanı seçer.
  - Uzak cihaz sunmadığı hâlde kendi kartında seçilen bir codec (profilin `codec_forced` değeri) geri dönüş olmadan yine de istenir (`RemoteCaps::forcing`).
  - Kartı, uzak cihazın listelediğinden fazlasını sunan bir codec (`unlisted_options`), `RemoteCaps::unlisted` üzerinden yapılandırılır.
- **Otomatik seçim ayarı** (`auto_codec`, Codec'ler > En yüksek kaliteli codec'i otomatik seç): ayar açıkken her A2DP profili, Otomatik'in varsayılan ayarlarıyla Otomatik olarak akış yapar.
  - Şema 5'ten beri tüm cihazlar için tek bir ayardır.
  - Cihazın profili, ayar kapatıldığında kullanılmak üzere seçtiği codec'i saklar.
- **Codec sırası**: kullanıcının cihazın kartlarını sürükleyerek belirlediği sırayı izler (profilin `codec_order` değeri; `codec::AutoOrder`, boşsa en yüksek ses kalitesi önce).
  - Sıra hem Otomatik'in seçimi hem de seçilen bir codec'in geri dönüşü için geçerlidir; otomatik seçim açıkken de.
  - FastStream, Opus 05 ve SSC hiçbir zaman Otomatik tarafından seçilmez ve geri dönüş olarak kullanılmaz.
- **aptX ailesinin örnekleme hızı**: uzak cihazın bildirdiği hızlardan 44,1 veya 48 kHz. Yakalanan sesi WASAPI yeniden örnekler.
  - aptX Adaptive 48 kHz kullanır. 96 kHz seçildiğinde, kalite Yüksek olduğunda ve alıcı 96 kHz'i listeleyen bir R2 alıcısı olduğunda 96 kHz kullanır.
- **Örnekleme hızı Otomatik olarak ayarlandığında** (otomatik seçim açıkken de): 48 kHz istenir. Alıcı 48 kHz'i listelemiyorsa her codec'in seçicisi, alıcının listelediği en iyi hızı alır (issue #86: listelenen en yüksek hızı veya Windows karıştırma hızını değil).
- **Kalite**: profilin kalitesi, codec'in sunduğu düzeylere eşlenir (`Quality::for_codec`, issue #86):

  | Codec | Kalite düzeyleri |
  |:------|:----------|
  | LDAC | Yüksek / Orta (`sq`) / Düşük (`mq`) |
  | LHDC V5 | Yüksek / Orta-yüksek (`mhq`) / Orta (`sq`) / Düşük (`mq`) |
  | aptX Adaptive | Yüksek / Düşük gecikme |
  | Diğer tüm codec'ler | Yüksek (cihazın kabul ettiği en yüksek bit hızı) |

  Codec'te artık bulunmayan bir kalite (aptX Adaptive'in Standard / Mobile düzeyleri, AAC'nin düşük düzeyleri) Yüksek olarak çalışır.
- **Kaydedilen yetenekler**: `codec::caps`, cihazın sunduğu her codec için cihazın listelediği değerleri kaydeder (`KnownCodecs.caps`: örnekleme hızları, bit derinlikleri, en yüksek bit hızı; `RemoteCaps::listed_*`). Codec ayarları ardından yalnızca bu değerleri sunar. SBC'nin bitpool aralığı zaten kaydediliyordu.

<details markdown="1">
<summary>2.0.2 beta sürümlerinden yükseltme</summary>

2.0.2 beta sürümlerinde tüm cihazlar için tek bir codec sırası vardı: settings.json içindeki `auto_order`. Bu ayar artık yok sayılır.

</details>

### Bluetooth ana bilgisayarı (`bt-host`) {#bluetooth-host-bt-host}

**Sorumluluklar**:

- **Yığın**
  - BTstack'i USB (veya TCP) HCI aktarımıyla kendi iş parçacığında çalıştırmak
  - Akış uç noktalarını kaydetmek: üretici codec'leri (LDAC, aptX HD, aptX, aptX LL, LHDC V5, FastStream, Opus, Opus 05, aptX Adaptive, SSC), ayrıca SBC (SBC XQ de kullanır) ve AAC: toplam 12. BTstack'in sınırı (`MAX_NR_AVDTP_STREAM_ENDPOINTS`), A2DP alıcı aracı ve aynı anda birden çok kulaklık için daha yüksektir
  - SDP kayıtlarını kaydetmek: A2DP Source, AVRCP Controller, AVRCP Target ve HFP Audio Gateway (yalnızca pil düzeyi için, ilgili ayar açıkken)
- **Bağlantılar**
  - SSP eşleştirmesini yönetmek (Just Works, General Bonding; bağlantı anahtarları kalıcı olarak saklanır)
  - Yeniden denemelerin çalışması için bağlantı zaman aşımından sonra yarı açık bir bağlantıyı kapatmak
  - Başarısız bir bağlantıyı yeniden denemek (en fazla 3 deneme) ve nedenleri birbirinden ayırmak: yanıt yok, sessiz bağlantı, bağlantıyı uzak cihaz sonlandırdı, kimlik doğrulama
  - Cihazın artık tanımadığı bir bağlantı anahtarını silmek ve yeniden eşleştirmek
  - Cihaz taraması için GAP inquiry
- **Ses denetimi ve bağlantı kalitesi**
  - AVRCP mutlak ses düzeyi ve kulaklığın düğmeleri
  - AFH ana bilgisayar kanal sınıflandırması ve bağlantı kalitesi görünümü için RSSI / AFH ölçümleri
- **Üretici yazılımı yükleme**
  - BTstack'in yonga seti sürücüleri, çoğu Realtek yongasının üretici yazılımını ve üretici yazılımı klasöründeki Broadcom `.hcd` dosyasını yükler
  - `bt-chips` içindeki yükleyiciler Intel, MediaTek ve Qualcomm (AR30xx dahil) yongalarını, Broadcom'un Windows sürücüsündeki yamayı ve üretici yazılımı yalnızca Realtek'in Windows sürücüsünde bulunan Realtek yongalarını (`realtek_btnic`) kapsar. `bt-host` bunları kendi iş parçacığında çalıştırır
  - Bağdaştırıcılar ekranı, bağdaştırıcı başlarken yükleme ilerlemesini gösterir
- **Geliştirici modu**
  - Yonga yoklaması: bir bağdaştırıcının standart okuma komutlarına verdiği yanıtlar, `logs\probe\` içinde bir JSON raporu olarak
  - Yonga betikleri: metin olarak yazılan ve WinUSB bağdaştırıcısında çalıştırılan istekler
  - Bağlı bir cihazın listelediği SDP hizmetleri
- **HCI yakalama** (`.pklg`); yakalama bağlantının ortasında başlasa bile bağlantı kurulumu dahil

**Kullanılan temel BTstack API'leri**:
- `a2dp_source_create_stream_endpoint()` — Codec uç noktalarını kaydeder
- `a2dp_source_establish_stream()` — A2DP alıcısına bağlanır
- `a2dp_source_set_config_other()` — Üreticiye özgü codec'i yapılandırır
- `a2dp_source_stream_send_media_payload_rtp()` — Kodlanmış sesi RTP üst bilgisiyle gönderir (LDAC, aptX HD, AAC, SBC, SBC XQ, LHDC V5, Opus)
- `a2dp_source_stream_send_media_packet()` — Ham medya paketlerini RTP üst bilgisi olmadan (aptX, aptX LL, FastStream) veya BlueCaster'ın kendi RTP üst bilgisiyle (aptX Adaptive) gönderir

### Ses yakalama (`audio-capture`) {#audio-capture-audio-capture}

Windows'ta `audio-capture`, Windows Audio Session API'yi kullanır:

- **Kaynaklar**: varsayılan çıkış cihazının sistem geri döngüsü, seçilen (sanal) bir cihazın geri döngüsü veya tek bir uygulama ile alt işlemlerinin işlem geri döngüsü (Windows 10 derleme 19041 veya sonrası)
- **Biçim**: cihazın paylaşılan moddaki karıştırma biçimini (genellikle float32) verir. Kodlama hattı bu biçimi kodlayıcı için dönüştürür.
- **Uygulama modu**: uygulamanın başlamasını bekler ve uygulama yeniden başlatıldıktan sonra yakalamaya devam eder
- **macOS'ta** (`src/macos/`) sesi Core Audio üzerinden yakalar (`cpal` crate'i). Bir çıkış cihazını veya uygulamayı yakalamak için macOS 14.6 veya üzeri gerekir.
  - Uygulama modu, uygulamanın işlemlerinin sesini bir Core Audio tap'i üzerinden kaydeder ve işlemlerin başlayıp sona ermesini takip eder. Uygulamanın paketindeki yardımcı programlar da uygulamaya dahildir.
  - Girişi de olan bir çıkış cihazı `mac-sys` içindeki bir tap ile kaydedilir, çünkü `cpal` onun yerine mikrofonu kaydederdi.
  - Bu iki tap türü de henüz bir Mac'te test edilmedi.
- **Linux'ta** (`src/linux/`) sesi PipeWire üzerinden yakalar (`pipewire` crate'i).
  - Uygulama modu, uygulamanın tüm PipeWire akışlarını yakalama akışına bağlar. Uygulamanın sesi kendi çıkış cihazında çalmaya devam eder.
  - Sistem geri döngüsü varsayılan çıkış cihazını kaydeder ve varsayılan cihaz değişince yeni cihaza geçer.
  - Sanal cihaz, BlueCaster'ın kendi sanal ses cihazıdır (yalnızca hoparlör). Cihaz, yakalama akışının kendisidir. Bu nedenle yalnızca yakalama sırasında vardır ve sürücü gerektirmez. Aynı amaçlı [Windows sürücüsü](../virtual-audio-driver-dev) geliştirme aşamasındadır.
  - PipeWire sesi istenen örnekleme hızına dönüştürür ve float32 olarak kendi gerçek zamanlı iş parçacığında verir.
- **Uygulama ses düzeyi** (`audio-devices`): Windows'un ses karıştırıcısı gibi, bir uygulamanın varsayılan çıkıştaki ses düzeyini ve sessize alma durumunu ayarlar. Linux'ta, uygulamanın PipeWire akışlarının ses düzeyini tüm çıkışlarda ayarlar.
  - Bir oturumun ses düzeyi geri döngü yakalamasına da uygulanır.
  - Bu kural, çekirdek **Varsayılan cihaz** kaynağıyla akış yaparken o çıkışı sessize aldığında da geçerlidir (`bluecaster-core::mute_output`).

### Ses çalma (`audio-render`) {#audio-playback-audio-render}

- **Windows'ta** WASAPI üzerinden, paylaşılan modda çalar. Örnekleme hızını Windows dönüştürür.
- **macOS'ta** (`src/macos/`) Core Audio üzerinden (`cpal` crate'i), cihazın geçerli hızında çalar. Örnekleme hızını BlueCaster dönüştürür.
- **Linux'ta** (`src/linux/`) PipeWire üzerinden çalar (`pipewire` crate'i). Örnekleme hızını PipeWire dönüştürür.
  - Cihaz seçilmediyse ses, varsayılan çıkış cihazında çalar ve varsayılan cihaz değişince yeni cihaza geçer.
  - Kulaklık seti mikrofonunun kendi giriş cihazı vardır: **BlueCaster Microphone**. Cihaz, çalma akışının kendisidir. Bu nedenle yalnızca mikrofon açıkken vardır ve sürücü gerektirmez.
  - Hiçbir uygulama bu cihazdan kayıt yapmıyorken BlueCaster mikrofonun sesini okumayı sürdürür, ancak okuduğu sesi kullanmadan atar. Böylece kayda başlayan bir uygulama güncel sesi alır.
  - Çalma şimdiye kadar yalnızca sessiz cihazların bulunduğu bir PipeWire oturumunda test edildi, ses kartı olan bir masaüstünde henüz test edilmedi.

### Üretici protokolleri (`vendor-control`) {#vendor-protocols-bluecaster-corevendor}

Bazı kulak içi kulaklıklar bir codec'i veya bit hızını ancak üreticinin uygulaması, kulaklığın kendi RFCOMM hizmeti üzerinden bir modu açtıktan sonra sunar. Her üretici modülü aynı işlemi BlueCaster'ın bağlantısı üzerinden yapar.

Modüller `vendor-control` crate'indedir. `bluecaster-core` bu crate'i `vendor` adıyla yeniden dışa aktarır. Crate, codec değiştirmeyen modüller de içerir. Bu modüller AirPods, Samsung, Bose, Sennheiser, Pixel Buds, realme, Xiaomi, 1MORE, TOZO, Jabra, Jieli, Baseus, Haylou, Shokz, JBL ve Bowers & Wilkins için gürültü denetimini, ekolayzeri, çoklu bağlantıyı veya pil düzeyini destekler.

Bir modül kendi kulaklıklarını şöyle tanır:

- **Device ID kaydı**: Kayıttaki üretici kimliği belirleyicidir.
- **Kayıt yoksa**: Kulaklık, yalnızca o üreticinin kulaklıklarında bulunan bir hizmeti listeliyorsa o üreticinin sayılır.
- **Kayıtta yonga üreticisinin kimliği varsa**: vivo, Sony, Nothing, Soundcore, Edifier, Sennheiser, realme ve Xiaomi için, Device ID hangi üreticiyi gösterirse göstersin üreticinin kendi hizmeti geçerlidir (`Vendor::service_over_device_id`, `Vendor::claim`). OPPO modülü, varsa her zaman Device ID'ye bakar.
- **Bilinen bir kimlik yoksa**: SoundPEATS, QCY ve Moondrop için codec değiştirmeyi yalnızca Geliştirici > Akış > Üreticiler bölümündeki **Her zaman** seçeneği açar. Bu üreticilerin modülleri, herhangi bir şey yazmadan önce cihazın kendi yanıtlarını denetler.
- **Yoklama**: Ne Device ID ne de bir hizmet üreticiyi belli ediyorsa gürültü denetimi bazı üreticilerin modüllerini sırayla dener (`probe.rs`). Her modül, hiçbir şeyi değiştirmeyen tek bir okuma gönderir ve yalnızca yanıt kendi üreticisinin biçimindeyse devam eder.
- **Cihaz adı hiçbir zaman kullanılmaz**, çünkü kullanıcı adı değiştirebilir.

Çekirdek her bağlantıda Device ID'yi (yonga üreticisinin kimliğini işaretleyen `vendor::device_id_text` ile) ve cihazın hangi üreticilerin kendi hizmetlerini listelediğini (`vendor::makers_by_service`) günlüğe yazar. Geliştirici modu, Device ID'yi Radyo sekmesindeki cihaz kartında gösterir (`RemoteChip.device_id`). Böylece kullanıcılar henüz bilinmeyen kimlikleri bildirebilir.

Tabloda Sony'den başlayarak aşağıdaki tüm modüller:

- yalnızca geliştirici modunda çalışır ve gerçek kulaklıklarla denenmemiştir
- tablonun altında açıklanan genel codec değiştirme adımını kullanır

Bu modüller ve Huawei modülü yalnızca profilde seçilen bir codec için çalışır, Otomatik için hiçbir zaman çalışmaz.

| Üretici | Ne zaman çalışır | Modül ne yapar |
|:-------|:----------|:---------------------|
| **Huawei / Honor** | Profil LDAC istediğinde ve kulaklık LDAC'ı listelemediğinde | Kulaklığın "önce ses kalitesi" modunu açar ve yeniden bağlanır. LDAC yine de görünmezse modül, mod önceden kapalıysa modu yeniden kapatır |
| **OPPO** | LHDC V5 akışı yapılırken (elle seçilmiş veya Otomatik tarafından) | Kulaklıktan bir kez Hi-Res ister ve kulaklığın ardından listelediği codec'leri okumak için bir kez yeniden bağlanır. Sonuç, `device.forget_codecs` silene kadar cihazın codec'leriyle (`device_codecs.json`) birlikte saklanır. Hi-Res bir sonuç getirmezse modül, Hi-Res önceden kapalıysa yeniden kapatır |
| **vivo / iQOO** | Bağdaştırıcı LE Audio akışı yapabiliyorsa [LE Audio denetiminden](#le-audio-check) önce. Device ID başka bir üreticiyi gösterse bile vivo'nun kendi hizmeti geçerlidir (TWS 5 Pro'nun Device ID'si yonga üreticisi Bestechnic'i gösterir) | Kulaklık LE Audio'yu yalnızca oyun modunda sunduğu için oyun modunu açar. Denetim LE Audio bulamazsa modül, oyun modu önceden kapalıysa yeniden kapatır. Kulaklık BlueCaster'da LE Audio kullanıyorsa modül oyun modunu açık tutar |
| **Sony** | Profil LDAC istediğinde ve kulaklık LDAC'ı listelemediğinde | Bağlantı modunu ses kalitesi öncelikli olarak ayarlar ve yeniden bağlanır. Kulaklık bu değişiklik için yeniden başlayabileceğinden bağlanmayı 15 sn'ye kadar dener. LDAC yine de görünmezse modül önceki modu geri yükler |
| **Nothing / CMF** | Profil LDAC veya LHDC V5 istediğinde ve kulaklık bu codec'i listelemediğinde | Hi-res codec ayarını istenen codec'e getirir ve yeniden bağlanır. Kulaklık bu değişiklik için yeniden başlayabileceğinden bağlanmayı 15 sn'ye kadar dener. Codec'i desteklemediği bilinen modellerde hiçbir şey değiştirmez. Codec yine de görünmezse modül önceki değeri geri yükler |
| **Soundcore** | Profil LDAC istediğinde ve kulaklık LDAC'ı listelemediğinde | Kulaklığın LDAC ayarını açar ve Sony modülü gibi yeniden bağlanır. LDAC yine de görünmezse modül ayarı yeniden kapatır. Hizmet UUID'sinin son basamakları modele göre değişir. Bu nedenle modül yalnızca UUID'nin ön ekini karşılaştırır ve kulaklığın SDP kayıtlarında listelenen UUID'yi açar |
| **EarFun** | Profil LDAC, aptX, aptX HD veya aptX Adaptive istediğinde ve kulaklık bu codec'i listelemediğinde | Kulaklığın codec ayarını seri bağlantı noktası hizmeti üzerinden okur ve o codec'in (LDAC veya aptX ailesi) sunulmasını sağlayan değeri yazar. Kulaklık bu değişiklik için yeniden başlar. Sony'de olduğu gibi akış yeniden bağlanır ve codec yine de görünmezse modül önceki değeri geri yükler. Seri bağlantı noktası hizmeti birçok cihazda bulunur. Bu nedenle okumaya EarFun biçiminde yanıt vermeyen bir cihaza hiçbir şey yazılmaz |
| **Technics** | Profil LDAC istediğinde ve kulaklık LDAC'ı listelemediğinde | Kulaklığın bildirdiği modeli okur ve yalnızca bilinen Technics modellerinde devam eder. Denetim hizmeti yonga üreticisine aittir ve başka üreticilerin kulaklıkları aynı komutları farklı işler için kullanır. Modül ardından bağlantı modunu LDAC içeren bir moda getirir. Çoklu bağlantı ayarını yalnızca okur: üç cihaza izin veriliyorsa hiçbir şey yazmaz |
| **Edifier** | Profil LDAC istediğinde ve kulaklık LDAC'ı listelemediğinde | LDAC ayarını Edifier'ın kendi hizmeti (veya seri bağlantı noktası hizmeti) üzerinden, Edifier'ın iki paket biçiminden biriyle açar. Kulaklık bundan sonra yalnızca LDAC kabul edebilir. Bu nedenle LDAC görünmezse modül ayarı yeniden kapatır |
| **Audio-Technica** | Profil LDAC istediğinde ve kulaklık LDAC'ı listelemediğinde | Realtek yongası kullanan modellerde codec tercihini LDAC olarak ayarlar. LDAC yine de görünmezse modül önceki tercihi geri yükler. Başka yonga kullanan modellerde modül yalnızca okur |
| **UGREEN** | Profil LDAC istediğinde ve kulaklık LDAC'ı listelemediğinde | Hi-Res ayarını seri bağlantı noktası hizmeti üzerinden açar, ancak yalnızca durumu geçerli bir sağlama toplamıyla okuduktan sonra. Modül ayarı geri alırken, kulaklık çift bağlantıyı ve oyun modunu kapattıysa bunları yeniden açar |
| **Cambridge Audio** | Profil LDAC istediğinde ve kulaklık LDAC'ı listelemediğinde | Kulaklığın etkin codec listesini okur, ardından Cambridge Audio'nun kendi GAIA üretici kimliğiyle listeye LDAC'ı ekler. Listeden hiçbir zaman codec çıkarmaz. Bu kulaklıklarda LDAC açılınca çoklu bağlantı kapanır; modül çoklu bağlantı ayarını yazmaz. LDAC görünmezse modül yalnızca LDAC'ı geri çıkarır |
| **FiiO** | Profil LDAC, aptX, aptX HD veya AAC istediğinde ve alıcı bu codec'i listelemediğinde | FiiO Control, işaretlenmemiş tüm codec'leri kapatır. Bu nedenle modül, codec'i alıcının codec listesine ekler. Listeden hiçbir zaman codec çıkarmaz ve codec yine de görünmezse önceki listeyi geri yükler. Yalnızca cihaz türünü tanıdığı alıcıları değiştirir, diğerlerini yalnızca okur |
| **SoundPEATS** | Profil LDAC istediğinde ve kulaklık LDAC'ı listelemediğinde. Bilinen kimlik yok: yalnızca **Her zaman** ile | LDAC ayarını seri bağlantı noktası hizmeti üzerinden açar, ancak yalnızca kulaklığın bildirdiği üretici yazılımı dizesi SoundPEATS biçimindeyse. Çoklu bağlantı açıksa modül hiçbir şey yazmaz |
| **QCY** | Profil LDAC istediğinde ve kulaklık LDAC'ı listelemediğinde. Bilinen kimlik yok: yalnızca **Her zaman** ile. Bağdaştırıcının LE tarafı gerekir (LE Audio veya işitme cihazları açık olmalıdır) | Kulaklığı, klasik adresini içeren LE duyurusundan bulur ve LDAC ayarını GATT üzerinden açar |
| **Moondrop** | Profil LDAC istediğinde ve kulaklık LDAC'ı listelemediğinde. Bilinen kimlik yok: yalnızca **Her zaman** ile | LDAC'ı uygulamanın codec ayarıyla açar, ancak yalnızca kulaklığın özellik listesinde Moondrop'un codec özelliği varsa |

Geliştirici > Akış > Üreticiler bölümü, her modülün ne zaman çalışacağını (Otomatik, Her zaman, Hiçbir zaman) belirler ve üreticinin kendi seçeneklerini sunar.

Yeni modüller, akışta kendilerine ait kod yerine tek bir genel adımı kullanır: `CodecSwitch` içeren bir `Vendor` girdisi (ayarın getirdiği codec'ler, `ask`, `set_back`). Akış, profilde seçilen codec'i kapsayan ilk üreticinin modülünü kullanır. Ayar codec'i getirmediyse veya zaten açıksa akış bunu kaydeder (`device_codecs.json` içindeki `switch_asked`). Böylece kulaklığa her bağlantıda yeniden sorulmaz. `untested` olarak işaretlenen bir modül yalnızca geliştirici modunda çalışır.

#### Klasik cihazlar için LE Audio denetimi (`le_gatt_check`) {#le-audio-check}

Bazı kulak içi kulaklıklar LE Audio'yu destekler ama duyurmaz. Klasik bir cihazın eşleştirmesi BlueCaster'a LE anahtarları da verdiyse BlueCaster ilk akış başlamadan önce LE Audio'yu arar:

- BlueCaster, LE üzerinden bağlanır ve GATT hizmetlerini okur. PACS ve ASCS listeleyen bir cihaza LE Audio tarafı eklenir ve cihaz, klasik tarafıyla birlikte tek cihaz olarak kaydedilir.
- Sonuç `device_codecs.json` içine kaydedilir. Bu nedenle denetim, eşleştirme başına yalnızca bir kez yapılır. Başarısız olan denetim sonraki bağlantılarda, toplam en fazla 3 kez olmak üzere yinelenir.

Bazı üreticilerin uygulamaları bir codec'i gizleyebilir (`vendor::APP_HINTS`). Seçilen codec yerine başka bir codec kullanılırsa ve Device ID veya üreticinin kendi hizmeti böyle bir üreticiyi gösterirse Giriş sayfası, o akış çalarken hangi uygulamanın denetlenmesi gerektiğini belirtir. Diğer sayfalarda codec'in uyarı işareti uygulamanın adını gösterir. Bu ipucu üretici protokolü gerektirmez ve tüm kullanıcılar için çalışır.

### Eşleştirmeler (`link_keys`, `win-sys::bt_keys`) {#pairings-link_keys-win-sysbt_keys}

- **Bağlantı anahtarları** `link_keys.txt` dosyasında saklanır.
- **Windows'tan içe aktarma**: cihazlar eklenirken çekirdek, Windows Bluetooth yığınının BlueCaster'ın artık kullandığı bağdaştırıcı için sakladığı anahtarları içe aktarabilir.
  - Anahtarları `bluecaster-driver.exe windows-keys` okur (tek bir UAC istemi).
  - BlueCaster'da zaten bulunan anahtarlar korunur.
  - İçe aktarılan ses cihazları Windows'taki adlarıyla kaydedilir.
- **Geliştirici modu**, bir cihazın bağlantı anahtarını ve cihazın listelediği SDP hizmetlerini gösterir.

#### Anahtar dosyası şifrelemesi {#key-file-encryption}

- `pairing\` içindeki anahtar dosyaları (bağlantı anahtarları, LE bağları, koordineli kümeler, Windows'tan alınan LE anahtarları, Windows'un değiştirilen anahtarları) Windows kullanıcısı için DPAPI ile şifrelenir (`win-sys::dpapi`).
- Bu dosyaları diğer kullanıcılar okuyamaz; dosyalar başka bir bilgisayara kopyalanırsa o bilgisayar da okuyamaz.
- Önceki sürümlerin düz metin dosyaları okunur ve şifrelenmiş olarak yeniden yazılır.
- Linux ve macOS'ta BlueCaster bu dosyaları, masaüstünün anahtarlığında veya macOS anahtar zincirinde saklanan bir anahtarla şifreler (`os-host::secret_store`). Anahtarlığı olmayan bir Linux sisteminde dosyalar düz metin olarak kalır, ancak onları yalnızca kullanıcının kendisi okuyabilir.
- Şifresi çözülemeyen bir dosya `<name>.undecryptable` olarak saklanır ve dosyadaki cihazlar yeniden eşleştirilir.
- BlueCaster, BTstack'in LE TLV'sini kendisi saklar (`bt-store` içindeki `TlvFile`; içeriği `btstack_tlv_windows`'un yazdığıyla aynıdır).
- Yönetici haklarıyla çalışan yardımcı programın geri yükleme sırasında okuduğu `keys_for_windows.json` düz metin olarak kalır, çünkü yardımcı program başka bir yönetici hesabıyla çalışabilir. Dosya, yardımcı program çıktığında silinir.

### Ses kodlayıcıları {#audio-encoders}

| Kodlayıcı | Kitaplık | Bit hızı | Özellikler |
|---------|---------|---------|----------|
| LHDC V5 | lhdcv5-enc (AOSP kodlayıcısının C aktarımı) | 400/500/900/1000 kbps (Düşük/Orta/Orta-yüksek/Yüksek), en fazla alıcının listelediği üst sınır, ABR 160–400 kbps | 16/24 bit, 5 ms çerçeveler, 2 baytlık medya yükü üst bilgisi, RTP üst bilgisi; alıcı listeliyorsa düşük gecikme (20 yerine her 10 ms'de kodlar; ABR kapalıyken aşağıdaki kuyruk korumasını ekler) |
| LDAC | libldac (AOSP) | 330/660/990 kbps | Yüksek/Orta/Düşük (HQ/SQ/MQ) modları, ABR |
| aptX Adaptive | aptx-adaptive (AKS-Logic/aptx-adaptive-linux'un saf Rust kodlayıcısı, MIT) | Yüksek'te 427 kbps, Düşük gecikme'de 265 kbps (R2 alıcıları: 270); ABR 364/318'e iner (R2: 270/204) | 48 kHz stereo (seçildiğinde ve 96 kHz'i listeleyen bir R2 alıcısına Yüksek'te 96 kHz: 646/340/255 kbps), 24 bit; BlueCaster'ın kendi RTP üst bilgisinin arkasında medya paketi başına bir codec paketi; Yüksek'te ABR; Otomatik bu codec'i LHDC V5 ve LDAC'tan sonra seçer |
| Opus | libopus 1.6.1 | 256 kbps (stereo; mono yarısı) | Android'in A2DP Opus'u: 48 kHz, 20 ms çerçeveler (alıcıda yalnızca 10 ms varsa 10 ms), medya yüküyle sınırlanmış kısıtlı VBR, paket başına bir çerçeve, 1 baytlık medya yükü üst bilgisi, RTP üst bilgisi |
| SSC | ssc-enc (libopus 1.1'in CELT'i üzerine kurulu açık kaynak SSC kodlayıcısı) | 192 kbps (96 kHz: 584); ABR 128/88'e iner (96 kHz: 291/152); sınırsız bayrağı olmayan alıcıya en fazla 128 | Samsung Scalable / Seamless Codec: 44,1/48 kHz 16 bit, 48 kHz 24 bit, 96 kHz 24 bit, stereo; bit hızını belirten 4 baytlık üst bilgili 864 örneklik çerçeveler; paket başına bir çerçeve (291 ve 152 kbps'de iki), medya yükü üst bilgisi yok, zaman damgası paketleri sayan RTP üst bilgisi |
| aptX HD | libopenaptx | 529/576 kbps | 24 bit giriş, sabit hız, RTP üst bilgisi |
| aptX | libopenaptx | 352/384 kbps (44,1/48 kHz) | 16 bit stereo, RTP üst bilgisi yok |
| aptX LL | libopenaptx | 352/384 kbps | ~32 ms gecikme, RTP üst bilgisi yok, paketler ≤ ~7,5 ms |
| AAC | fdk-aac | 256 kbps'ye kadar (en fazla alıcının listelediği bit hızı) | AAC-LC, LATM aktarımı |
| SBC XQ | aynı SBC kodlayıcısı | ~385/505/552 kbps | Dual channel, 44,1 / 48 kHz'de bitpool 47 / 43 (Yüksek); yalnızca alıcının SBC'si dual channel'a ve en az 29 bitpool'a izin veriyorsa (bitpool bu durumda PipeWire'daki gibi alıcının üst sınırıyla sınırlanır); akış uç noktasını, medya yükü üst bilgisini ve RTP üst bilgisini SBC ile paylaşır |
| SBC | Bluedroid kodlayıcısının Rust aktarımı | ~345 kbps'ye kadar | Zorunlu A2DP temeli; C kodlayıcısıyla bit düzeyinde aynı (tüm yapılandırmalarda test edildi) |
| FastStream | aynı SBC kodlayıcısı | 198/216 kbps (44,1/48 kHz) | CSR üretici codec'i, yalnızca müzik yönü (ses geri kanalı yok): SBC joint stereo bitpool 29, 72 bayta doldurulmuş çerçeveler, paket başına 3, medya yükü üst bilgisi ve RTP üst bilgisi yok (PipeWire'daki gibi); Otomatik tarafından hiçbir zaman seçilmez |
| LC3 | liblc3 | Kanal başına 32–124 kbps | LE Audio: 16/24/32/48 kHz, 16 bit, 7,5 veya 10 ms çerçeveler, kanal başına bir çerçeve, RTP üst bilgisi olmadan eşzamanlı (isochronous) kanallardan gönderilir |
| LC3 LL | aynı LC3 kodlayıcısı | Kanal başına 64–124 kbps | 32/48 kHz düşük gecikme ön ayarları: kulaklık seti GMAP destekliyorsa GMAP'inkiler, aksi halde BAP'inkiler |
| Oyun modu | le-game-codec | Stereo 328 kbps veya kulaklık teki başına 138 kbps | LE Audio, 48 kHz: 5 ms stereo çerçeveler veya her kulaklık teki için 6,25 ms çerçeveler; yalnızca geliştirici modunda, Otomatik tarafından hiçbir zaman seçilmez |

#### LHDC V5 kuyruk koruması {#lhdc-v5-queue-guard}

Düşük gecikme açık ve ABR kapalıyken geçerlidir.

- **Başlangıç**: kodlayıcı 500 kbps ile başlar ve ilk düşüşe kadar, sakin geçen her 10 saniyenin ardından bir düzey yükselir.
- **Düşürme**: gönderim kuyruğu bir saniye boyunca ortalama 12 veya daha fazla paket içerdiği sürece kodlayıcı, aralarında en az 2 s olacak şekilde bir düzey düşer (1000, 900, ardından 500 kbps).
- **Yükseltme**: bir düşüşten sonra kodlayıcı 20 saniyenin sakin geçmesini bekler ve bir düzey geri yükselir.
- **Geri çekilme**: bir yükseltme 30 s dayanmazsa bekleme süresi iki katına çıkar (en fazla 10 dakika). Bir yükseltme dayandığında bekleme süresi yeniden 20 s olur.

#### LHDC V5 ABR {#lhdc-v5-abr}

- **Aşamalar**: Android'in aşamaları, 160 ile 400 kbps arası (96 ve 192 kHz'de 256 ile 400 arası).
- **Düşüş**: Android ile aynı. Gönderilen her 4 pakette bir, ortalama gönderim kuyruğu 0'ın üzerindeyse bit hızı en düşük aşamaya iner.
- **Akış başlangıcı**: bir akışın ilk 3 s'sinde bit hızı yalnızca kuyruk ortalaması 4 veya daha fazla paket olduğunda düşer.
- **Yükselme**: BlueCaster'ın kendi yöntemi. Android her aşamada 3000 paket (yaklaşık bir dakika) bekler. BlueCaster, kuyruğun boş kaldığı her 5 s için bir aşama yükselir.
- **Yeniden deneme**: kuyruğun dolduğu bir aşama, SBC ile aynı beklemeden sonra yeniden denenir: 10 s; o aşamadaki her yeni takılmada iki katına çıkar (en fazla 2 dakika).

#### Genişletilmiş ABR {#extended-abr}

Geliştirici modu, `abr_extended`.

- **LHDC V5**:
  - Kodlayıcının hızlarında 400 kbps'nin üzerinde ek aşamalar alır (480 / 500, 900, 1000 kbps); bu aşamalar alıcının üst sınırı ve MTU ile sınırlanır.
  - ABR yine 400 kbps'den başlar.
  - 400 kbps'nin üzerinde, bir saniye boyunca ortalama 12 veya daha fazla paket içeren kuyruk bir aşama düşüşe neden olur ve sonraki düşüş 1 s bekler.
  - 400 kbps'nin üzerinde yükselme, kuyrukta en fazla 3 pakete izin verir.
  - Daha kısa ani artışlar bu hızlarda normaldir ve takılma sayılmaz.
  - 400 kbps ve altında Android'in en düşük aşamaya düşüşü yine geçerlidir.
- **LDAC**: libldac'ın ABR'sini korur ve kendi yükselme yöntemini ekler.
  - Kuyruğun boş kaldığı her saniye için merdivende bir basamak yükselir (MQ, 396, 492 kbps, SQ, HQ).
  - Takılmaları SBC ile aynı şekilde hatırlar.

#### Kodlayıcı arabirimi {#encoder-interface}

- Tüm kodlayıcılar `codec::Encoder` trait'ini uygular. Kodlayıcı, PCM biçimini ve tek bir çağrının tükettiği çerçeve sayısını belirtir ve codec çerçeveleri döndürür. Codec eklemek için [geliştirici notuna](../codec-dev) bakın.
- libopenaptx, paketlenmiş 24 bit little-endian PCM olarak 4 stereo örneklik gruplar bekler.
  - aptX sarmalayıcıları 16 bit veya 32 bit örnekleri bu biçime dönüştürür.
  - Mono giriş her iki kanala kopyalanır.

## Üretici codec'lerinin Codec Information öğeleri {#vendor-codec-information-elements}

Standart dışı codec'ler AVDTP'de Vendor Specific olarak kaydedilir:

| Codec | Vendor ID | Codec ID |
|-------|-----------|----------|
| LHDC V5 | Savitech (0x0000053A) | 0x4C35 |
| LDAC | Sony (0x0000012D) | 0x00AA |
| aptX Adaptive | Qualcomm (0x000000D7) | 0x00AD |
| Opus | Google (0x000000E0) | 0x0001 |
| aptX HD | Qualcomm (0x000000D7) | 0x0024 |
| aptX | APT (0x0000004F) | 0x0001 |
| aptX Low Latency | CSR (0x0000000A) veya Qualcomm (0x000000D7) | 0x0002 |
| FastStream | CSR (0x0000000A) | 0x0001 |
| Opus 05 | The Linux Foundation (0x000005F1, PipeWire) | 0x1005 |
| SSC | Samsung (0x00000075) | 0x0103 |

AAC ve SBC, A2DP belirtiminde tanımlanan standart A2DP codec kimliklerini kullanır.

### Öğe boyutları ve düzeni {#element-sizes-and-layout}

Codec Information öğelerinin boyutları (6 baytlık üretici / codec kimliği dahil):

- **aptX**: 7 bayt (bayt 6 = örnekleme hızı / kanal modu)
- **aptX HD**: 11 bayt (bayt 6 aptX'teki gibi, artı 4 ayrılmış bayt); stereo zorunludur
- **aptX LL**: 8 bayt; alıcı genişletilmiş ("new caps") bayrağını ayarlarsa 17 bayt.
  - BlueCaster tek bir aptX LL uç noktası kaydeder ve akışı alıcının kullandığı üretici kimliğiyle yapılandırır.
- **LHDC V5**: 11 bayt (Android `a2dp_vendor_lhdcv5_constants.h`). Yalnızca stereo.
  - Bayt 6: örnekleme hızları (0x20 44,1k, 0x10 48k, 0x04 96k, 0x01 192k)
  - Bayt 7: bit derinliği (0x04 16 bit, 0x02 24 bit) ve alıcının en düşük/en yüksek bit hızı sınırları
  - Bayt 8: codec alt sürümü (0x01 = V5 ver.1) ve 0x10 = 5 ms çerçeveler
  - Bayt 9-10: isteğe bağlı özellikler (low latency, lossless, JAS, AR, META)
  - LHDC V5 ayarlarında düşük gecikme açıksa ve alıcı bu özelliği listeliyorsa BlueCaster low latency ister (bayt 9, 0x40). BlueCaster diğer özelliklerin hiçbirini sunmaz.
  - Alıcının bit hızı sınırları, Android'deki gibi yapılandırmada geri gönderilir ve kodlayıcıya uygulanır.
  - Medya paketleri 2 baytlık bir yük üst bilgisi taşır: çerçeve sayısı << 2 (gecikme bitleri 0) ve bir sıra numarası.
- **FastStream**: 8 bayt (PipeWire `a2dp_faststream_t`).
  - Bayt 6: yön (0x01 sink = müzik, 0x02 source = ses)
  - Bayt 7: alt dört bitte alıcı hızları (0x2 44,1k, 0x1 48k), üst dört bitte kaynak hızı (0x2 16k)
  - BlueCaster yalnızca müzik yönünü sunar ve yapılandırır.
- **Opus**: 7 bayt (Android `a2dp_vendor_opus_constants.h`).
  - Bayt 6: bit 2..0 kanal modu (0x01 mono, 0x02 stereo, 0x04 dual mono), bit 4..3 çerçeve süresi (0x08 10 ms, 0x10 20 ms), bit 7 48 kHz
  - BlueCaster mono ve stereoyu, 10 ve 20 ms'yi sunar ve 20 ms stereo yapılandırır (mono yalnızca mono girişte ve monoyu destekleyen bir alıcıda).
  - Medya paketleri, 1 baytlık bir yük üst bilgisinin arkasında bir Opus paketi taşır (alt 4 bitte çerçeve sayısı 1).
- **aptX Adaptive**: 40 bayt.
  - BTstack'in yetenek olayı, alıcının codec bilgisini 30 bayta keser; bu 30 bayt BlueCaster'ın kullandığı her şeyi yine de içerir.
  - SET_CONFIGURATION: kaynak türü 2 ile 48 kHz (ana bilgisayar kodlayıcısı: çalma zamanlamasını alıcı kendisi belirler), stereo.
  - Bir R1 alıcısı kendi hedef gecikme baytlarını geri alır; LL0 en az 80 ms'ye yükseltilir ve sıfır olan HQ gecikmesi 200 ms ile değiştirilir.
  - Bir R2 alıcısı, kaynağın kendi R2 bloğunu alır.

### RTP üst bilgisi {#rtp-header}

**RTP ile veya RTP olmadan**:

| RTP üst bilgisi | Codec'ler |
|:-----------|:-------|
| 12 baytlık RTP üst bilgisi | LDAC, aptX HD, AAC, SBC, SBC XQ, LHDC V5, Opus |
| RTP üst bilgisi **olmadan** (Android ve PipeWire'daki gibi), böylece L2CAP MTU'sunun tamamı aptX çerçevelerine kalır | aptX, aptX LL, FastStream |
| BlueCaster'ın kendi 12 baytlık RTP üst bilgisi (BTstack üst bilgi eklemez) | aptX Adaptive |

**aptX Adaptive**, BlueCaster'ın kendi RTP üst bilgisinin arkasında medya paketi başına bir codec paketi gönderir:

- Yük türü 96
- Sıra numarası her pakette +1
- Zaman damgası = paketteki kanal başına örnek sayısı (saat değil)
- SSRC = alıcının gecikme modu (0x000000A3 HQ, 0x000000A1 LL)
- Yükün bayt sırası 16 bitlik sözcükler içinde ters çevrilir.
- HQ paketleri 656 bayt (12 ms), LL paketleri 348 bayttır (10 ms).

## Ayarlar ve dosyalar {#settings-and-files}

Her şey ayarlar klasöründe saklanır: Windows'ta `%APPDATA%\BlueCaster`, Linux'ta `~/.config/bluecaster` (veya `$XDG_CONFIG_HOME/bluecaster`), macOS'ta `~/Library/Application Support/BlueCaster`. `BLUECASTER_CONFIG_DIR` ortam değişkeniyle başka bir klasör belirtilebilir.

| Yol | İçerik |
|:-----|:---------|
| `settings.json` | `schema_version` içeren uygulama ayarları; bilinmeyen anahtarlar korunur |
| `ui-state.json` | Başlatmalar arasında saklanan pencere durumu: **Daha sonra** ile ertelenen güncelleştirme, **Yalnızca desteklenen codec'leri göster** seçimi ve kapatılan bir bildirim |
| `profiles.json` | Profiller |
| `eq_presets.json` | Ekolayzerin kayıtlı ön ayarları, tüm cihazlar için ortak |
| `devices\devices.txt` | Bilinen cihazlar |
| `devices\le_audio_devices.txt` | LE Audio: cihaz listesindeki LE Audio girdileri |
| `devices\play_record.json` | Her cihazın hangi codec ve bağdaştırıcı modeliyle ne kadar süre sorunsuz çaldığı; cihaz raporu sorusu için kullanılır ve yalnızca bilgisayarda tutulur |
| `devices\le_audio_sets.txt` | LE Audio: kaydedilen cihazların koordineli kümeleri (yalnızca üye adresleri; bir çiftin iki kulaklığı tek bir cihazdır) |
| `devices\device_codecs.json` | Her klasik cihazın son bağlantısında sundukları (ayrıca OPPO kulaklıktan Hi-Res istenip istenmediği, cihazda LE Audio denetimi yapılıp yapılmadığı ve bir üretici ayarının hangi codec'leri getirmediği) |
| `pairing\link_keys.txt` | Bağlantı anahtarları: v1 veya 2.0.x ile eşleştirilmiş kulaklıklar yeniden eşleştirme olmadan bağlanır |
| `pairing\le_audio_bonds.tlv`, `pairing\le_audio_csip.txt` | LE Audio: LE bağları (GATT sunucusunun kalıcı CCC değerleriyle) ve koordineli kümeler |
| `pairing\windows_le_keys.txt`, `pairing\replaced_windows_keys.json` | Windows'tan alınan ve bir yığının eklemesini bekleyen LE anahtarları; **Orijinal sürücüyü geri yükle** işleminin değiştirdiği Windows anahtarları |
| `adapters\adapter_caps.json` | Yığının her bağdaştırıcı hakkında öğrendikleri (LE Audio desteği, adres, HCI sürümü, Windows'taki adı; Linux ve macOS'ta ayrıca USB seri numarası) |
| `adapters\driver\<instance id>.json` | BlueCaster'ın sürücüsünü değiştirdiği her bağdaştırıcının önceki sürücüsü |
| `firmware\` | Üretici yazılımı dosyaları (`*.bin`, `*.hcd`, `ibt-*`; Intel'in dosyaları linux-firmware düzeninde `firmware\intel\` içinde de bulunur); önceki sürümlerin doğrudan ayarlar klasöründe tuttuğu dosyalar buraya taşınır |
| `logs\<YYYY-MM-DD>\core.log`, `ui.log`, `driver.log` | Çekirdeğin, pencerenin ve sürücü yardımcı programının günlükleri, gün başına bir klasör (UTC); maskelenmez |
| `hci_<date>_<time>.pklg` | Kendiniz başlattığınız HCI yakalamaları (Tanılama). Tanılama paketlerine yalnızca maskelenmiş yakalamalar eklenir: ses, adres, ad, anahtar, klavye veya fare girişi içermezler |
| `logs\hci\*.pklg` | HCI yakalamaları: bir akış başarısız olduğunda veya bağlantı koptuğunda uçuş kaydedicisinin yazdıkları (en yeni 10 tanesi) |
| `logs\probe\` | Yonga yoklaması ve yonga betiği raporları (en yeni 10 tanesi) |
| `logs\crash\` | Kilitlenme raporları: her kilitlenme için bir metin dosyası, Windows'ta ayrıca bir minidump (`*.dmp`) (her program için en yeni 5 tanesi) |
| `logs\bundles\*.zip` | Tanılama paketleri (en yeni 3 tanesi) |
| `backup\v1\` | v2'nin ilk başlatılmasında bir kez alınan v1 ayarlarının kopyası |
| `backup\v2\` | 3.0.0'ın ilk başlatılmasında bir kez alınan 2.0.x ayarlarının ve eşleştirmelerinin kopyası |
| `backup\profiles-before-codecs.json` | Codec'ler ekranı bir cihazın birden çok profilini tek profilde birleştirmeden önceki `profiles.json` (bir kez yazılır) |

### Diğer klasörler {#other-folders}

- **Program klasörü**: `%LOCALAPPDATA%\BlueCaster\`. Üç programı, kaldırma programını ve `licenses\` klasörünü (`licenses\README.txt`, `licenses\bluecaster\LICENSE...`, `licenses\third-party\...`) içerir.
- **Üretici yazılımı indirme önbelleği**: `%TEMP%\bluecaster-cache`.

### Önceki sürümlerden yükseltme {#upgrading-from-earlier-versions}

- v1 ve 2.0.x dosyaları biçimlerini korur.
- 2.0.x, `%APPDATA%\A2DPWB` klasörünü kullanıyordu. 3.0.0 bu klasörü ilk başlatmada yeniden adlandırır ve dosyaları yukarıdaki klasörlere dağıtır.

## Derleme sistemi {#build-system}

- Programları **Cargo** derler; programlar için CMake gerekmez.
  - Her `-sys` crate'i, kendi C kitaplığını `extern/` içindeki git alt modülünden `build.rs` içinde MSVC ile derler.
  - CMake ile yalnızca geliştirici aracı `tools/a2dp_decode` derlenir.
- Üçüncü taraf araçlar için **TypeScript türleri**: `cargo test -p ipc export_bindings`, IPC protokolünün TypeScript türlerini Rust türlerinden `crates/platform/ipc/bindings` içine üretir.
- **Dil dosyalarını** (`app/lang/*.json`) hem pencere hem de çekirdeğin bildirim alanı menüsü kullanır.
- **Sürüm**: `installer/build-release.ps1`, kurulum programını (Inno Setup, `installer/BlueCaster.iss`), taşınabilir zip dosyasını, sembol zip dosyasını ve güncelleştirici bildirimini oluşturur. macOS'ta `packaging/macos/build-bundle.sh` uygulama paketini ve `.dmg` dosyasını oluşturur. Linux'ta `packaging/linux/build-deb.sh` iki Debian paketi oluşturur: çekirdeği ve yardımcı programını içeren `bluecaster-core` ile pencereyi içeren `bluecaster`. Masaüstü olmayan bir bilgisayarda yalnızca `bluecaster-core` gerekir. Bkz. [Derleme](building).

## Önemli noktalar {#important-considerations}

- **Bağdaştırıcı uyumluluğu**: Realtek (en iyi test edilen), CSR, Intel, Broadcom, MediaTek ve diğerleri ([Doğrulanmış donanım](hardware)).
  - Realtek bağdaştırıcıları ve önyükleyici modundaki Intel bağdaştırıcıları başlangıçta üretici yazılımı yüklemesi gerektirir.
  - Bazı bağdaştırıcıların üretici yazılımı ulaşılabilecek bit hızını sınırlar.
  - USB Bluetooth 5.0+ bağdaştırıcıları LDAC ile genellikle iyi çalışır.
- **İkinci bağdaştırıcı önerilir**: Yerleşik Bluetooth'u Windows için bırakın ve BlueCaster için ayrı bir USB bağdaştırıcısı kullanın.
- **Otomatik codec seçimi önceliği** (ses kalitesine göre, issue #86): LHDC V5 > LDAC > aptX Adaptive > Opus > aptX HD > aptX > aptX LL > AAC > SBC XQ > SBC.
  - FastStream, Opus 05 ve SSC yalnızca seçildiklerinde kullanılır.
