---
title: Kurulum
layout: default
parent: Ana sayfa
nav_order: 1
---

# Kurulum
{: .no_toc }

## İçindekiler
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Gereksinimler {#prerequisites}

- **Windows 10 / 11** (x64 veya ARM64)
- **BlueCaster için bir USB Bluetooth bağdaştırıcısı.** En iyisi ayrı bir USB bağdaştırıcıdır. Yerleşik bir USB bağdaştırıcısı da çalışır, ancak bu durumda Windows'un kendi Bluetooth'u kalmaz (bkz. [Adım 2](#winusb)).

BlueCaster, WinUSB sürücüsünü kendisi atadığı için [Zadig](#zadig) gerekmez.

Linux veya Mac mi kullanıyorsunuz? [Linux](#linux) veya [macOS](#macos) bölümüne bakın. İkisinin de desteği deneyseldir.

## BlueCaster'ı yükleme {#installing-bluecaster}

Her [sürüm](https://github.com/SeiyaFunaokaJP/BlueCaster/releases), aynı dosyaları içeren iki biçimde sunulur.

| | Kurulum programı | Taşınabilir sürüm |
|:--|:--|:--|
| Dosya (x64) | `BlueCaster-<version>-win64-setup.exe` | `BlueCaster-<version>-win64-portable.zip` |
| Dosya (ARM64) | `BlueCaster-<version>-arm64-setup.exe` | `BlueCaster-<version>-arm64-portable.zip` |
| Başlatma | Başlat menüsündeki **BlueCaster** girdisi | Arşivi istediğiniz yere ayıklayıp `bluecaster.exe` dosyasını çalıştırın |
| Güncelleştirmeler | **Ayarlar > Güncelleştirmeler > Şimdi güncelleştir** | Uygulama yalnızca bildirir |
| Program konumu | `%LOCALAPPDATA%\BlueCaster\` | Arşivi ayıkladığınız yer |

- Kurulum programı yönetici hakları gerektirmez ve bir kaldırma programı ekler.
- Taşınabilir sürümde `bluecaster.exe`, `bluecaster-core.exe` ve `bluecaster-driver.exe` aynı klasörde olmalıdır.
- İki biçim de ayarları, profilleri, bağlantı anahtarlarını ve üretici yazılımını `%APPDATA%\BlueCaster` içinde tutar. Bu sayede biçimler arasında geçiş yapabilirsiniz.

{: .warning }
**Kullanıcı verilerini sil** seçeneğinin işaretini kaldırmazsanız kaldırma işlemi `%APPDATA%\BlueCaster` klasörünü siler.

v1 veya 2.0.x (A2DP Windows Bridge) sürümünden mi yükseltiyorsunuz? Kurulum programını eski sürümün üzerine çalıştırın. Ayarlarınız ve eşleştirmeleriniz korunur ([ayrıntılar](upgrading#from-v1)).

## Adım 1: İlk çalıştırmada kurulum {#first-run}

USB Bluetooth bağdaştırıcısını takın ve BlueCaster'ı başlatın. **Kurulum sihirbazı**, dört adımda ilk bağlantınızı kurmanızı sağlar.

- Henüz ses cihazı yoksa veya WinUSB atanmış bir bağdaştırıcı yoksa sihirbaz açılır.
- **Daha sonra kur** kalan adımları atlar. Sihirbazı yeniden açmak için **Ayarlar > Gelişmiş > Kurulumu başlat** seçeneğini kullanın.

### 1. Bağdaştırıcıyı seçin {#1-choose-the-adapter}

- Bağdaştırıcınız listede yoksa bağdaştırıcıyı takın ve **Yenile** düğmesine basın.
- **Desteklenmiyor** olarak işaretlenen bağdaştırıcılar seçilemez.

### 2. Sürücü ve üretici yazılımı {#2-driver-and-firmware}

**Bu bağdaştırıcıyı kur**, bağdaştırıcının sürücüsünü WinUSB ile değiştirir ([Adım 2](#winusb)) ve gereken Realtek üretici yazılımını indirir ([Üretici yazılımı](#firmware)). Windows yönetici izni ister.

{: .warning }
Windows'un bu bağdaştırıcı üzerinden eşleştirdiği klavye veya fare gibi cihazlar, BlueCaster bağdaştırıcıyı kullandığı sürece Windows'ta çalışmaz. **Bu bağdaştırıcıyı kur** önce bu cihazları listeler. **İptal** düğmesine basarsanız cihazlar çalışmaya devam eder. Kendi USB alıcısı olan cihazlar bundan etkilenmez.

### 3. Ses cihazlarınızı bulun {#3-find-your-audio-devices}

1. Ses cihazını eşleştirme moduna alın. Tarama otomatik olarak başlar.
2. Cihazın yanındaki **Bağlan** düğmesine basın veya cihazın adresini yazıp **Kullan** düğmesine basın.
3. BlueCaster cihazı kaydeder ve bağlanır. Codec, Otomatik (cihazın desteklediği en iyi codec) olarak ayarlanır.

- **Cihaz ekle**, geçerli cihazın bağlantısını keser ve başka bir cihazı tarar.
- **Eşleştirmeleri Windows'tan içe aktar**, Windows'un bu bağdaştırıcı üzerinden eşleştirdiği cihazları aktarır ([Adım 3](#headphones)).
- **İleri** düğmesine cihaz eklemeden de basabilirsiniz. Cihazları daha sonra **Ses cihazları** ekranından ekleyebilirsiniz.

#### Sanal ses kabloları {#virtual-cables}

BlueCaster, yeni bir cihazın çıkış kaynağını ve mikrofon kablosunu yüklü kablolara göre seçer ([ayrıntılar](usage#microphone-cables)).

| Kablo | Önerilen kullanım | Sihirbazda |
|:--|:--|:--|
| Hi-Fi Cable | Ses (en az gecikmeyi ekler) | **İndir**, VB-Audio'nun sayfasını açar |
| VB-CABLE | Kulaklığın mikrofonu | **Yükle**, VB-Audio'nun paketini (1,3 MB) indirip yükler |

- VB-CABLE için yönetici izni istemi görünmezse Windows'u yeniden başlatın.
- Daha sonra bir kablo yüklediğinizde BlueCaster, otomatik olarak yapılandırdığı cihazları yeniden yapılandırır.

{: .note }
İki kablo da VB-Audio'nun bağış yazılımıdır ([vb-cable.com](https://vb-cable.com/)). BlueCaster, VB-CABLE'ı içermez ve bağışlar VB-Audio'ya gider. Şirketler ve diğer kuruluşlar her yükleme için lisans almalıdır ([lisanslama](https://vb-audio.com/Services/licensing.htm)).

### 4. Genel ayarlar {#4-general-settings}

Aynı seçenekler Ayarlar'da da bulunur. İlk kurulum **Windows ile başlat** ve **Bildirim alanında başlat** seçeneklerini açar.

## Adım 2: Bağdaştırıcıya WinUSB atama {#winusb}

BlueCaster, bağdaştırıcıyı Windows'la birlikte gelen genel USB sürücüsü WinUSB üzerinden doğrudan denetler.

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 60
---
flowchart LR
    win["Windows sürücüsü<br>Bağdaştırıcı Windows'ta çalışır"] -->|"Bu bağdaştırıcıyı kur"| usb["WinUSB<br>Bağdaştırıcı BlueCaster'da çalışır"]
    usb -->|"Orijinal sürücüyü geri yükle"| win
```

Sihirbazdaki **Bu bağdaştırıcıyı kur** düğmesi bu işlemi sizin için yapar. İşlemi el ile yapmak için **Bağdaştırıcılar** ekranında **WinUSB sürücüsüyle değiştir** düğmesine tıklayın.

Sürücü satırında **Yeniden takın veya Windows'u yeniden başlatın** yazıyorsa bağdaştırıcıyı çıkarıp yeniden takın (yerleşik bağdaştırıcıda Windows'u yeniden başlatın). Bu yapılana kadar bağlantı `failed to initialize WinUSB (error 50)` hatasıyla başarısız olur.

{: .warning }
Bağdaştırıcıya WinUSB atanmışken Windows'un kendi Bluetooth'u bu bağdaştırıcıyı kullanamaz. BlueCaster'a yerleşik bağdaştırıcıyı verirseniz, sürücüsünü geri yükleyene kadar **bilgisayarda hiç Windows Bluetooth'u olmaz** (fare, klavye veya başka ses cihazı kullanılamaz).

### Bağdaştırıcıyı Windows'a geri verme {#giving-the-adapter-back-to-windows}

**Bağdaştırıcılar** ekranındaki **Orijinal sürücüyü geri yükle** düğmesi, bağdaştırıcıyı Windows Bluetooth'una geri verir.

- Windows aynı anda yalnızca bir Bluetooth bağdaştırıcısı kullanır. Başka bir bağdaştırıcı etkinse o bağdaştırıcıyı Aygıt Yöneticisi'nde devre dışı bırakın ve bu bağdaştırıcıyı çıkarıp yeniden takın.
- Windows'un bu bağdaştırıcı üzerinden eşleştirdiği kulaklıklar, yeniden eşleştirme gerekmeden Windows'ta bağlanır. BlueCaster yeni anahtarı Windows'a aktarır.
- LE cihazlarını (LE Audio) Windows'ta yeniden eşleştirmeniz gerekir. Geliştirici modu LE anahtarlarını da aktarmayı deneyebilir ([Hata ayıklama](advanced#developer-debug)).

### Kaldırma sırasında {#when-you-uninstall}

| Seçenek | Ne yapar | Varsayılan |
|:--|:--|:--|
| **Orijinal Bluetooth sürücüsünü geri yükle** | BlueCaster'ın WinUSB'ye geçirdiği her bağdaştırıcının sürücüsünü geri yükler | Açık |
| **Kullanıcı verilerini sil** | `%APPDATA%\BlueCaster` içindeki ayarları, codec'leri, eşleştirmeleri ve üretici yazılımını siler | Açık |
| **Kaldır: VB-CABLE**, **Kaldır: Hi-Fi Cable** | Sanal kabloyu kaldırır | Kapalı, çünkü başka uygulamalar da kabloyu kullanıyor olabilir |

- Zadig ile kurulan bağdaştırıcılarda **Orijinal Bluetooth sürücüsünü geri yükle** varsayılan olarak kapalıdır. Bu seçeneği açarsanız bu bağdaştırıcıların sürücüsünü Windows seçer.
- Güncelleştirmeler ve sessiz kaldırma (`/S`), WinUSB'yi ve kullanıcı verilerinizi korur.

### Bunun yerine Zadig kullanma {#zadig}

[Zadig](https://zadig.akeo.ie/) ile kurulan bir WinUSB sürücüsü de aynı şekilde çalışır:

1. Zadig'de **Options > List All Devices** seçeneğini belirleyin.
2. USB Bluetooth bağdaştırıcınızı seçin.
3. **WinUSB** seçeneğini belirleyin ve **Replace Driver** düğmesine tıklayın.

### Aygıt Yöneticisi'nde el ile {#device-manager}

Bağdaştırıcı BlueCaster'ın listesinde yoksa veya **Bağdaştırıcılar** ekranındaki bir düğme başarısız olursa Aygıt Yöneticisi'ni kullanın (**Başlat**'a sağ tıklayın). İki işlem de yönetici hakları gerektirir.

**WinUSB sürücüsüyle değiştir**

1. Bağdaştırıcıyı **Bluetooth** altında bulun. **Görünüm > Bağlantıya göre cihazlar**, bağdaştırıcıyı yerleşik Bluetooth'tan ayırt etmenize yardımcı olur.
2. Bağdaştırıcıya sağ tıklayın > **Sürücüyü güncelleştir** > **Sürücüler için bilgisayarıma gözat** > **Bilgisayarımdaki kullanılabilir sürücüler listesinden seçmeme izin ver**.
3. Windows cihaz türünü sorarsa **Evrensel Seri Veri Yolu cihazları** seçeneğini belirleyin.
4. **Uyumlu donanımı göster** seçeneğinin işaretini kaldırın, hem üretici hem model olarak **WinUsb Device** seçeneğini belirleyin, **İleri** düğmesine tıklayın ve onaylayın.
5. BlueCaster'ı yeniden başlatın veya **Bağdaştırıcılar** ekranını yeniden açın.

**Orijinal sürücüyü geri yükleme**

1. **Evrensel Seri Veri Yolu cihazları** altında bağdaştırıcıya sağ tıklayın > **Cihazı kaldır**. Sürücü Zadig'den geldiyse **Bu cihazın sürücüsünü kaldırmayı dene** onay kutusunu da işaretleyin.
2. Bağdaştırıcıyı çıkarıp yeniden takın. Windows kendi sürücüsünü yükler.
3. Bağdaştırıcıda bundan sonra sarı bir işaret görünürse (örneğin Kod 31) **Sürücüyü güncelleştir** > **Sürücüler için bilgisayarıma gözat** > **Bilgisayarımdaki kullanılabilir sürücüler listesinden seçmeme izin ver** > **Generic Bluetooth Adapter** seçeneğini belirleyin.

## Adım 3: Kulaklığınızı bulun {#headphones}

Kulaklığı eşleştirme moduna alın, ardından **Ses cihazları** ekranında **Cihaz ekle > Cihazları tara** düğmesine basın. Tarama 30 saniye sürer. Sihirbazda tarama, bir cihaz bağlanana kadar devam eder.

### Adresi el ile girme {#entering-the-address-by-hand}

Tarama kulaklığı bulamazsa kulaklığın Bluetooth adresini **Elle:** alanına girip **Kullan** düğmesine tıklayın. `AA:BB:CC:DD:EE:FF` veya `AABBCCDDEEFF` gibi yaygın biçimlerin tümü kabul edilir.

Windows ile eşleştirilmiş bir kulaklığın adresini bulmak için **Ayarlar > Bluetooth ve cihazlar** sayfasını açın, cihaza ve ardından **Özellikler**'e tıklayın.

### Eşleştirmeleri Windows'tan içe aktarma {#importing-pairings-from-windows}

Windows'un bu bağdaştırıcı üzerinden eşleştirdiği kulaklıklar bu eşleştirmeyi koruyabilir.

- Sihirbazdaki **Eşleştirmeleri Windows'tan içe aktar** bu kulaklıkları listeler. İçe aktarılan cihazlar eşleştirme modu olmadan bağlanır.
- **Yine de ekle**, böyle bir cihazı yeni bir cihaz olarak yeniden eşleştirir.

Diğer her şey için [Kullanım](usage) sayfasına bakın.

---

## Üretici yazılımı (Realtek bağdaştırıcıları) {#firmware}

Realtek tabanlı bağdaştırıcılar (TP-Link UB500 gibi) Realtek'in üretici yazılımına ihtiyaç duyar. CSR bağdaştırıcıları üretici yazılımı gerektirmez. Diğer yongalar için [Önerilen bağdaştırıcılar](#adapters) bölümüne bakın.

{: .note }
Realtek bağdaştırıcısı üretici yazılımı olmadan da açılır ve sorunsuz görünür, ancak bağlantı veya akış başarısız olur. Bağdaştırıcı, yüklenen üretici yazılımını gücü kesilene kadar tutar. Bu nedenle dosyaları silmek ancak bilgisayarı yeniden başlattıktan veya bağdaştırıcıyı yeniden taktıktan sonra etkili olur.

### Uygulamada (adım adım indirme) {#in-the-app-guided-download}

**Bağdaştırıcılar** ekranı ve sihirbaz, üretici yazılımının durumunu gösterir. **Üretici yazılımı bulunamadı** durumunda eksik dosyaların adları da listelenir. **Realtek dosyası gerekmez**, yonganın **Realtek değil** olarak ayarlandığı anlamına gelir.

**Üretici yazılımını indir**, dosyaları linux-firmware'den (kernel.org) indirir, denetler ve üretici yazılımı klasörüne kaydeder. Bu dosyalar BlueCaster'ın parçası değildir ve yalnızca siz istediğinizde indirilir.

### El ile indirme {#manual-download}

1. **İndirme sayfasını aç**, [linux-firmware/rtl_bt](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/rtl_bt) sayfasını açar. Yonganız için üretici yazılımı ve yapılandırma `.bin` dosyalarını indirin (örneğin `rtl8761bu_fw.bin` ve `rtl8761bu_config.bin`).
2. **Üretici yazılımı klasörünü aç**, `%APPDATA%\BlueCaster\firmware` klasörünü açar. İki dosyayı da bu klasöre koyun.

{: .note }
Bu tescilli Realtek dosyaları linux-firmware projesinden gelir. Yeniden dağıtım koşulları için [WHENCE](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/WHENCE) dosyasına bakın.

### Realtek'in Windows sürücüsüyle RTL8761B {#rtl8761b-with-realteks-windows-driver}

Realtek'in Windows sürücüsü yüklüyse RTL8761B bağdaştırıcısı (TP-Link UB500 gibi) için indirme gerekmez. BlueCaster sürücünün üretici yazılımını kullanır.

Bunun yerine üretici yazılımı klasöründeki dosyaları yüklemek için bağdaştırıcının üretici yazılımı kutusunda **Özel üretici yazılımı kullan** seçeneğini belirleyin. **Sürücünün üretici yazılımını kullan** önceki duruma döndürür.

### Diğer üreticiler {#other-vendors}

Diğer üreticilerde bir etiket, üretici yazılımının nereden geldiğini gösterir:

| Etiket | Üretici | Notlar |
|:--|:--|:--|
| **MediaTek sürücüsünden** | MediaTek | Üreticinin Windows sürücüsünü kaldırmayın |
| **Qualcomm sürücüsünden** | Qualcomm | Üreticinin Windows sürücüsünü kaldırmayın |
| **Wi-Fi sürücüsünden** | Marvell | Wi-Fi'yi açık tutun |
| **Üretici yazılımı klasöründen** | Intel | Bkz. [Intel ayrıntıları](#intel-details) |
| **İsteğe bağlı** | Broadcom | Bkz. [Broadcom ayrıntıları](#broadcom-details) |
| **Gerekmiyor** | CSR, Barrot, Actions, Realtek RTL8761C | |

Yüklemeden sonra etikette **Yüklendi** veya **Yüklenmedi** yazar.

### Bluetooth yongası ayarı {#bluetooth-chip-setting}

**Bağdaştırıcılar** ekranındaki **Bluetooth yongası** listesi, BlueCaster'ın Realtek üretici yazılımı yükleyip yüklemeyeceğini belirler:

| Seçenek | Anlamı |
|:-------|:--------|
| **Otomatik** (varsayılan) | Bilinen Realtek bağdaştırıcıları için yongayı seçer. Diğer bağdaştırıcılara Realtek üretici yazılımı yüklenmez |
| **Realtek değil** | Realtek üretici yazılımı hiçbir zaman yüklenmez |
| **RTL8761BU**, **RTL8822CU**, ... | Otomatik'in tanımadığı bir Realtek bağdaştırıcısı için (örneğin bir OEM ürünü) |
| **Custom** | Yonganın dosyaları yerine üretici yazılımı klasöründeki `custom_fw.bin` ve `custom_config.bin` dosyalarını yükler. Yalnızca Otomatik'in tanıdığı Realtek bağdaştırıcılarında çalışır |

{: .warning }
Realtek olmayan bir bağdaştırıcı için Realtek yongası veya **Custom** seçmeyin. Bağdaştırıcı başlatılamayabilir.

---

## Önerilen bağdaştırıcılar {#adapters}

LDAC gibi yüksek bit hızları için en iyi sonucu USB Bluetooth 5.0 ve üzeri bağdaştırıcılar verir. Kullanıcıların denediği bağdaştırıcılar ve kulaklıklar [Doğrulanmış donanım](hardware) sayfasında listelenir.

| Yonga seti | Örnek ürünler | Üretici yazılımı | Notlar |
|:--------|:-----------------|:---------|:------|
| Realtek | TP-Link UB500, RTL8761BU | Realtek'in sürücüsünden veya [indirin](#firmware) | En çok test edilen |
| Realtek | RTL8852BD (`0BDA:B853`), RTL8852BT | Realtek'in Windows sürücüsünden veya günlükte adı geçen dosya | Henüz gerçek donanımda test edilmedi |
| Realtek | RTL8922A (`0BDA:D922`) | Realtek'in Windows sürücüsünden veya günlükte adı geçen dosya | LE Audio dahil çalışır |
| Realtek | RTL8761C USB bağdaştırıcıları (ASUS USB-BT540, USB-BT600, Edimax `7392:F611`) | Gerekmez | Kutudan çıktığı gibi çalışır |
| Realtek | RTL8922D | – | Desteklenmiyor ([eklenmesine yardım edin](chip-support)) |
| CSR | CSR8510 USB bağdaştırıcıları | Gerekmez | Kutudan çıktığı gibi çalışır |
| Barrot | Bluetooth 5.3 / 5.4 / 6.0 USB bağdaştırıcıları (`33FA:0001`, `33FA:0010`, `33FA:0012`) | Gerekmez | Şimdiye kadar iki kullanıcı bildirimi |
| Barrot | Bluetooth 6.0 USB bağdaştırıcıları (`33FA:0013`, `33FA:0014`) | Gerekmez | Henüz gerçek donanımda test edilmedi |
| Marvell | Microsoft Surface Pro / Surface Book (88W8897) | Wi-Fi sürücüsünden: Wi-Fi'yi açık tutun | Henüz gerçek donanımda test edilmedi |
| Actions | ATS2851 USB bağdaştırıcıları (`10D7:B012`) | Gerekmez | Henüz gerçek donanımda test edilmedi |
| Broadcom | ASUS BT400 (BCM20702), diğer BCM20702 / BCM20703 / BCM43142 | İsteğe bağlı yama ([ayrıntılar](#broadcom-details)) | Yama olmadan da çalışır |
| Intel | 7260 / 3160 / 7265 / 3165 / 3168 / 8260 / 8265 / 9260 / 9560 / AX200 / AX201 / AX210 / AX211 | `ibt-*.sfi` + `ibt-*.ddc` ([ayrıntılar](#intel-details)) | Dosyaların Intel'in sürücüsünden okunması henüz gerçek donanımda test edilmedi |
| MediaTek | MT7925, MT7927, MT7922, MT7921, MT7920, MT7902 (AMD RZ717, RZ738, RZ616, RZ608) | MediaTek'in sürücüsünden `BT_RAM_CODE_MT*_hdr.bin` veya linux-firmware `mediatek/` | MT7927, MT7920 ve MT7902 henüz gerçek donanımda test edilmedi |
| MediaTek | MT7663 | MediaTek'in sürücüsündeki yama dosyası veya günlükte adı geçen dosya | Henüz gerçek donanımda test edilmedi |
| Qualcomm | WCN785x (FastConnect 7800) | Qualcomm'un sürücüsünden veya linux-firmware `qca/` | Mikrofon dahil çalışır. Şimdilik bir kullanıcı bildirimi var |
| Qualcomm | QCA61x4, QCA9377, WCN6855 (FastConnect 6900) | Qualcomm'un sürücüsünden veya linux-firmware `qca/` | Henüz gerçek donanımda test edilmedi |
| Qualcomm Atheros | AR3012 ve diğer AR30xx (eski dizüstü bilgisayarlar) | Qualcomm Atheros'un sürücüsünden veya günlükte adı geçen dosyalar | Henüz gerçek donanımda test edilmedi |
| MediaTek, Qualcomm | MT7935, MT7630, MT7650, QCA6290 | – | Desteklenmiyor ([eklenmesine yardım edin](chip-support)) |

linux-firmware'den alınan dosyaları veya günlükte adı geçen dosyaları üretici yazılımı klasörüne koyun.

### Birden çok bağdaştırıcı arasında seçim yapma {#choosing-between-several-adapters}

BlueCaster, bulduğu ilk WinUSB bağdaştırıcısını kullanır. Başka bir bağdaştırıcıyı kullanmak için **Bağdaştırıcılar** ekranında o bağdaştırıcının kartındaki **Bu bağdaştırıcıyı kullan** düğmesine basın.

### Broadcom ayrıntıları {#broadcom-details}

- Broadcom'un Windows sürücüsü yüklüyse BlueCaster yamayı bu sürücüden yükler. Üretici yazılımı klasöründeki bir PatchRAM `.hcd` dosyası önceliklidir.
- Yama başarısız olursa BlueCaster bağdaştırıcıyı çıkarıp yeniden takmanızı ister ve ardından yamayı atlar.
- Sürücünün yaması henüz gerçek donanımda test edilmedi.

### Intel ayrıntıları {#intel-details}

- Soğuk başlatmadan sonra bağdaştırıcı, günlükte adı geçen `ibt-*.sfi` ve `ibt-*.ddc` dosyalarına ihtiyaç duyar.
- Intel'in Windows sürücüsü yüklüyse BlueCaster bu dosyaları sürücüden okur. Yüklü değilse linux-firmware `intel/` klasöründeki dosyaları üretici yazılımı klasörüne koyun.
- 7260 / 3160 / 7265 / 3165 / 3168 için dosya gerekmez.

---

## Linux (Deneysel) {#linux}

Henüz bir Linux sürümü yok. BlueCaster'ın komut satırı programı `bluecaster-core`'u [kaynak koddan](building#linux) derleyebilirsiniz. BlueCaster, Linux'ta henüz gerçek USB bağdaştırıcılarıyla test edilmedi.

Linux'ta sürücü yüklemeniz gerekmez. BlueCaster bir bağdaştırıcıyı iki yolla kullanabilir ve birini otomatik olarak seçer:

| | Sistemin sürücüsü üzerinden | Doğrudan |
|:--|:--|:--|
| Bağdaştırıcılar | Yerleşik olanlar dahil, Linux'un desteklediği tüm Bluetooth bağdaştırıcıları | Yalnızca bazı USB bağdaştırıcıları |
| Kulaklık seti mikrofonu | Desteklenmez | Destekleniyor, henüz donanımda test edilmedi |
| Kurulum | Küçük bir yardımcı program yükleyin | Bir udev kuralı yükleyin |
| Her zaman bu yolu kullanma seçeneği | `--adapter-way system` | `--adapter-way direct` |

En çok bağdaştırıcıyla çalışan sistem sürücüsüyle başlayın. İki yolu da kurarsanız BlueCaster, bağdaştırıcının yongasına göre seçim yapar:

- **Yonga üretici yazılımı gerektirmiyorsa:** BlueCaster bağdaştırıcıyı doğrudan kullanır.
- **Yonga üretici yazılımı gerektiriyorsa:** BlueCaster, üretici yazılımını zaten yüklemiş olan sistem sürücüsünü kullanır. Böyle bir bağdaştırıcıyla kulaklık seti mikrofonunu kullanmak için `--adapter-way direct` seçeneğini ekleyin.

İki yol da henüz gerçek bağdaştırıcılarda LE Audio ile test edilmedi.

{: .warning }
BlueCaster bir bağdaştırıcıyı kullanırken sistemin kendi Bluetooth'u o bağdaştırıcıyı kullanamaz. O bağdaştırıcı üzerinden bağlı klavyelerin, farelerin ve diğer cihazların bağlantısı kesilir.

### Sistemin sürücüsünü kullanma {#linux-system-driver}

1. BlueCaster'ı ve yardımcı programını derleyin:

   ```bash
   cargo build --release -p bluecaster-core-exe -p bluecaster-hci-open
   ```

2. Yardımcı programı yükleyin. Betik `setcap` komutuna ihtiyaç duyar (Debian ve Ubuntu'da `libcap2-bin`, Fedora'da `libcap` paketi).

   ```bash
   sudo sh packaging/linux/install-helper.sh
   ```

3. BlueCaster'ı kulaklığınızın Bluetooth adresiyle başlatın:

   ```bash
   target/release/bluecaster-core --cli -d XX:XX:XX:XX:XX:XX
   ```

   udev kuralını da yüklediyseniz ve bağdaştırıcınızın yongası üretici yazılımı gerektirmiyorsa `--adapter-way system` seçeneğini ekleyin.

- **İzin:** Yardımcı program bağdaştırıcıyı BlueCaster için açar. Bu nedenle BlueCaster'ı `sudo` olmadan çalıştırabilirsiniz. Bu bilgisayarın tüm kullanıcıları yardımcı programı kullanabilir.
- **Güncelleştirmeler:** BlueCaster'ı güncelleştirdikten sonra yükleme betiğini yeniden çalıştırın.
- **Bağdaştırıcı kullanımda:** BlueCaster bağdaştırıcının kullanımda olduğunu bildirirse sistem ayarlarından Bluetooth'u kapatın ve yeniden deneyin.
- **Bağdaştırıcıyı sisteme geri verme:** BlueCaster'dan çıkın. Bluetooth kapalı kalırsa sistem ayarlarından Bluetooth'u açın.

### Bağdaştırıcıyı doğrudan kullanma {#linux-direct}

1. Kaynak kod klasöründeki udev kuralını yükleyin:

   ```bash
   sudo cp packaging/linux/60-bluecaster.rules /etc/udev/rules.d/
   sudo udevadm control --reload
   ```

2. Bağdaştırıcıyı çıkarıp yeniden takın.

- **Bağdaştırıcıyı sisteme geri verme:** BlueCaster'dan çıkın. Sistemin Bluetooth'u bağdaştırıcıyı hâlâ kullanamıyorsa bağdaştırıcıyı çıkarıp yeniden takın.
- **Üretici yazılımı:** BlueCaster önce kendi üretici yazılımı klasörüne, sonra `/lib/firmware` klasörüne bakar. BlueCaster sıkıştırılmış dosyaları (`.zst`, `.xz`) okuyamaz. Bu dosyaların sıkıştırmasını BlueCaster'ın üretici yazılımı klasörüne açın.
- **Realtek bağdaştırıcıları:** TP-Link UB500 gibi bağdaştırıcıların üretici yazılımı yükleyicisi yenidir ve henüz gerçek donanımda test edilmedi. Bkz. [Linux'ta Realtek yongaları](chip-support#realtek-chips-on-linux).

### Bağdaştırıcıyı seçme {#linux-choose-adapter}

Bilgisayarınızda birden fazla bağdaştırıcı varsa `-u` ile birini seçin. BlueCaster'ın bağdaştırıcıyı nasıl kullanacağını seçmek için `--adapter-way` ekleyin. Her iki seçenek de `--cli` ile ve BlueCaster [arka planda çalışırken](integration#socket) kullanılabilir.

| Seçenek | Etkisi |
|:--|:--|
| `-u 0bda:8771` | Bu satıcı ve ürün kimliğine sahip USB bağdaştırıcısını kullanır |
| `-u hci0` | Sistemin `hci0` olarak adlandırdığı bağdaştırıcıyı kullanır. Adları `ls /sys/class/bluetooth` listeler |
| `--adapter-way auto` | Bağdaştırıcının nasıl kullanılacağını otomatik olarak seçer (varsayılan) |
| `--adapter-way direct` | Bağdaştırıcıyı her zaman doğrudan kullanır |
| `--adapter-way system` | Her zaman sistemin sürücüsünü kullanır |

Bağdaştırıcıyı çıkarırsanız yeniden aynı USB bağlantı noktasına takın. Böylece BlueCaster, `hci` adı değişmiş olsa bile bağdaştırıcıyı yeniden bulur.

### Gönderilecek sesi seçme {#linux-sound}

BlueCaster'ın ses yakalaması için WirePlumber oturum yöneticisiyle birlikte [PipeWire](https://pipewire.org) gerekir. Ubuntu, Fedora ve Debian'ın (GNOME ile) güncel masaüstü sürümleri varsayılan olarak PipeWire kullanır. PulseAudio kullanan bir sistemde önce PipeWire'a geçin.

| Seçenek | Gönderilen | Hoparlörleriniz |
|:--------|:-----------|:----------------|
| Yok | Varsayılan çıkış cihazının sesi | Çalmaya devam eder |
| `-m virtual` | Uygulamaların **BlueCaster** çıkış cihazında çaldığı her şey | Sessiz |
| `-m virtual --audio-device <name>` | PipeWire düğüm adı bu olan çıkış cihazının sesi | Sessiz (hoparlörlerin kendi cihazını seçmediyseniz) |

- **Sesi yalnızca kulaklıkta duymak için** `-m virtual` kullanın. BlueCaster, **BlueCaster** adlı bir çıkış cihazı ekler ve akış sırasında bu cihazı varsayılan yapar. Akış bitince BlueCaster önceki varsayılan çıkış cihazınızı geri yükler.
- **Seçenek vermezseniz** hoparlörleriniz de çalmaya devam eder. Hoparlörlerin sesini kapatırsanız kulaklık çalmaya devam eder.
- Akış sırasında varsayılan çıkış cihazını değiştirirseniz BlueCaster yeni cihaza geçer.
- BlueCaster, Linux'ta henüz tek bir uygulamanın sesini yakalayamaz.
- **Bilgisayarınız yoğunken ses kesiliyorsa** BlueCaster günlüğünde `normal priority` metnini arayın. Bu metni bulursanız `rtkit` paketini yükleyin ve BlueCaster'ı yeniden başlatın.

## macOS (Deneysel) {#macos}

macOS için BlueCaster yenidir ve henüz gerçek Bluetooth bağdaştırıcıları veya kulaklıklarla test edilmedi. Henüz bir macOS sürümü yok, ancak uygulamayı [kaynak koddan](building#macos) derleyebilirsiniz.

Gerekenler:

- **macOS 14.6 veya sonrası**
- **BlueCaster için bir USB Bluetooth bağdaştırıcısı**

macOS'ta sürücü yüklemeniz gerekmez.

### BlueCaster'ı ilk kez açma {#macos-first-start}

Uygulama bir Apple sertifikasıyla imzalanmadığı için macOS, test sürümleri gibi indirilen BlueCaster kopyalarını engeller. Uygulamaya izin vermek için:

1. `.dmg` dosyasını açın ve BlueCaster'ı **Uygulamalar** klasörüne sürükleyin.
2. BlueCaster'ı açın ve macOS'un gösterdiği iletiyi kapatın.
3. **Sistem Ayarları > Gizlilik ve Güvenlik** bölümüne gidin ve **Yine de Aç**'ı tıklayın.

macOS 14'te Control tuşunu basılı tutarak uygulamayı tıklayıp **Aç**'ı da seçebilirsiniz.

### İzinler {#macos-permissions}

macOS sizden şu izinleri isteyebilir:

| İzin | BlueCaster bu izni ne için kullanır |
|:--|:--|
| Sistem sesi kaydı | Mac'inizin sesini kulaklığınıza göndermek |
| Mikrofon | Bir mikrofonun veya başka bir ses girişinin sesini göndermek |
| Yerel ağ | Sesi ağınızdaki diğer bilgisayarlarla paylaşmak |
| Anahtar zinciri | Kayıtlı eşleştirmelerinizi korumak |

- **Kulaklıktan ses gelmiyorsa** **Sistem Ayarları > Gizlilik ve Güvenlik** bölümünde BlueCaster'ın sistem sesini kaydetmesine izin verilip verilmediğini denetleyin.
- **Güncelleştirmeden sonra** macOS, anahtar zincirine erişim için yeniden izin ister. **Her Zaman İzin Ver**'i tıklayın. macOS, sistem sesi ve mikrofon için de yeniden izin isteyebilir.

### Bağdaştırıcı kullanımdaysa {#macos-adapter}

Bir USB Bluetooth bağdaştırıcısı taktığınızda macOS bu bağdaştırıcıyı kendi Bluetooth'u için kullanmaya başlayabilir. Bu durumda BlueCaster, bağdaştırıcının kullanımda olduğunu bildirir. **Sistem Ayarları > Bluetooth** bölümünden Bluetooth'u kapatıp yeniden deneyin.

{: .warning }
Bluetooth'u kapattığınızda klavyeler ve fareler dahil tüm Bluetooth cihazlarının Mac'inizle bağlantısı kesilir.

### Windows'tan farkları {#macos-differences}

- **Menü çubuğu:** BlueCaster'ın bildirim alanı simgesi yerine menü çubuğunda bir simgesi vardır. Menüde bağlantı durumu, **BlueCaster'ı aç** ve **BlueCaster'dan çık** bulunur.
- **Pencereyi kapatma:** Ses çalmaya devam eder ve BlueCaster Dock'ta kalır. BlueCaster'ı durdurmak için **BlueCaster'dan çık**'ı seçin veya Cmd+Q tuşlarına basın.
- **Güncelleştirmeler:** BlueCaster, macOS'ta kendini güncelleştiremez. Uygulamayı yeni sürümle değiştirin.
- **Henüz kullanılamayanlar:** Tek bir uygulamanın sesini gönderme, oturum açıldığında otomatik başlatma, kısayol tuşları ve kulaklığın oynat/duraklat ve parça düğmeleri.
