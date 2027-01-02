---
title: Kullanım
layout: default
parent: Ana sayfa
nav_order: 2
---

# Kullanım
{: .no_toc }

## İçindekiler
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Pencere

**BlueCaster**'ı Başlat menüsünden başlatın veya `bluecaster.exe` dosyasını çalıştırın.

Bu sayfa Windows'taki BlueCaster'ı anlatır. [Linux](#linux) ve [macOS](#macos) sistemlerinde bazı şeyler farklı çalışır.

Geliştirici modu başka ekranlar da ekler (bkz. [Gelişmiş özellikler ve geliştirici modu](advanced)).

{: .note }
Varsayılan olarak pencereyi kapattığınızda BlueCaster bildirim alanında kalır ve akış devam eder (bkz. [Küçültme ve kapatma](#tray-minimize)). Pencere yalnızca `bluecaster-core.exe` uygulamasının durumunu gösterir.

### Giriş {#home}

Giriş ekranında kayıtlı her ses cihazı için durumunu ve pil düzeyini gösteren bir kart bulunur.

- **Bağlan** / **Bağlantıyı kes**: Aynı anda yalnızca bir cihaz bağlanabilir. Başka bir cihazda **Bağlan**'a tıklarsanız BlueCaster o cihaza geçer.
- **Ses düzeyi**: Kulaklığın ses düzeyi (bkz. [Ses düzeyi](#volume)). Sesi kapatmak veya açmak için hoparlör simgesine tıklayın.
- **Codec**: Örneğin oyun ve müzik için kullandığınız codec'ler arasında hızlıca geçiş yapın. Cihaz yeni codec ile yeniden bağlanır.
  - Bir codec seçmek otomatik seçimi kapatır. Otomatik seçimi Codec'ler ekranından yeniden açabilirsiniz.
  - Seçtiğinizden farklı bir codec kullanılıyorsa codec satırı kısa bir süre nedenini gösterir, örneğin **aptX Adaptive (Opus desteklenmiyor)**. Ardından bir uyarı işareti kalır. Nedeni görmek için işaretin üzerine gelin.
- **Kulaklık ayarları** (deneysel; gerçek kulak içi kulaklıklarla test edilene kadar yalnızca geliştirici modunda): Modelinizin ayarları akış başladıktan birkaç saniye sonra görünür.
  - Her kulaklığın ve kutunun pil düzeyi.
  - Kulaklık simgesinin altındaki düğmeler (kenar çubuğunda ve bildirim alanı penceresinde de bulunur):
    - **Gürültü denetimi**: Her tıklamada, modelinizin desteklediği bir sonraki moda geçilir (**Kapalı**, **Gürültü engelleme**, **Şeffaflık**, **Uyarlamalı**). Bu düğme, kulaklığın üzerindeki düğme gibi çalışır.
    - **Çoklu bağlantı** (aynı anda iki cihaza bağlanma): Tıklamak ayarı açar veya kapatır. Bazı kulaklıklar bu ayar değiştiğinde yeniden başlar. Ardından akış otomatik olarak yeniden bağlanır. Aynı anahtar, Ses cihazları ekranındaki **Diğer ayarlar** bölümünde de bulunur.
  - Kulaklığın kendi ekolayzeri [Ekolayzer](#equalizer) iletişim kutusundadır.
  - Desteklenen üreticiler: Apple (AirPods, Beats), Sony, Samsung, Google (Pixel Buds), Bose, Sennheiser, Nothing, Soundcore, Jabra, 1MORE, Edifier, Audio-Technica, UGREEN, EarFun, SoundPEATS, Moondrop, realme, TOZO, JBL, Bowers & Wilkins, Huawei, Technics, Baseus, Haylou, QCY, Shokz, vivo, Xiaomi (Redmi, POCO) ve OnePlus ile OPPO'nun yeni modelleri. Gösterilen bilgiler, her modelin bildirdiklerine bağlıdır.
  - BlueCaster; SoundPEATS, EarFun, UGREEN, 1MORE, Moondrop, Technics, Shokz, Baseus ve Haylou kulaklıklarını verdikleri yanıttan tanıyabilir. Gürültü denetimi görünmezse [Üreticiler](advanced#developer-vendors) altında üretici için **Her zaman**'ı seçin, ardından kulaklığı yeniden bağlayın.
  - BlueCaster QCY kulak içi kulaklıklarını Bluetooth LE üzerinden bulur, bu yüzden LE Audio veya işitme cihazları açık olmalıdır.
  - Bu bilgisayardaki başka bir uygulama kulaklıkları BlueCaster üzerinden denetlerken bu ayarlar, o uygulamada ayarlanan değerleri gösterir. Değiştirmek için o uygulamayı kullanın. O uygulama kapandığında denetim yeniden BlueCaster'a geçer.

### Codec'ler {#codecs}

Varsayılan ayarlar en iyi sesi verir: Çoğu cihaz için **Otomatik** yeterlidir.

#### Codec kartları {#codec-cards}

- Kayıtlı her ses cihazının kendi codec kartları bölümü vardır. Sırayı değiştirmediyseniz en yüksek ses kalitesine sahip codec en baştadır.
- **Yalnızca desteklenen codec'leri göster** (varsayılan olarak açık), cihazın son bağlantısında sunmadığı codec'leri gizler. **Desteklenmiyor** olarak işaretlenen kartları da görmek için anahtarı kapatın.
- Hiç bağlanmamış bir cihaz (örneğin Windows'tan içe aktarılan bir cihaz) yalnızca her Bluetooth ses cihazında bulunan **SBC**'yi ve cihaz için seçilen codec'i gösterir.
- Huawei ve Honor kulak içi kulaklıklar, LDAC'ı listeleyene kadar **Doğrulanmadı** olarak işaretlenen **LDAC** kartını korur. Bu kulaklıklar LDAC'ı ancak siz seçtikten sonra listeleyebilir.
- aptX Adaptive'in düşük gecikme modunun kendi kartı vardır: **aptX Adaptive LL**. Otomatik seçim bu kartı hiçbir zaman seçmez.
- LE Audio cihazlarında iki kart bulunur: **LC3** ve **LC3 LL** (bkz. [LE Audio](#le-audio)).

#### Otomatik seçim {#auto-select}

Sayfanın üstündeki **En yüksek kaliteli codec'i otomatik seç** varsayılan olarak açıktır ve tüm cihazlar için geçerlidir.

- Her cihaz, desteklediği en yüksek kaliteli codec'i şu sırayla kullanır: LHDC V5 > LDAC > aptX Adaptive > Opus > aptX HD > aptX > aptX LL > AAC > SBC XQ > SBC.
- Otomatik seçim varsayılan ayarları kullanır: yüksek kalite, codec destekliyorsa 24 bit ve 48 kHz (veya cihazın listelediği başka bir hız, öncelikle 44,1 kHz).
- Otomatik seçim açıkken BlueCaster her cihaz için seçilen codec'i daha sonrası için saklar.

#### Codec seçme {#choosing-a-codec}

Otomatik seçim kapalıyken o cihazın codec'ini seçmek için bir karta tıklayın.

- Akış yapan cihaz yeni codec ile yeniden bağlanır. Bir sonraki seçim, cihaz yeniden bağlanana kadar bekler.
- Cihazın desteklemediği bir kartı da seçebilirsiniz. Cihaz codec'i reddederse bağlantı bir hatayla durur. Başka bir kart seçin veya otomatik seçimi açın.
- Cihaz daha sonra seçtiğiniz codec'i sunmayı bırakırsa (örneğin kulak içi kulaklık başka bir codec'e geçtiyse) BlueCaster, cihazın sıralamasında cihazın desteklediği ilk kartı kullanır (bkz. [Açıkça seçilen codec sunulmuyor](#codec-fallback)).

#### Codec sırası {#codec-order}

- Codec'leri kendi sıranıza koymak için cihazın kartlarını sürükleyin. Otomatik seçim kapalıyken bir kartta Alt tuşuyla birlikte bir ok tuşuna da basabilirsiniz.
- BlueCaster desteklenen ilk kartı otomatik seçim için, henüz codec seçilmemiş bir cihaz için ve cihazın desteklemediği seçili bir codec'in yerine kullanır.
- BlueCaster FastStream ve SSC'yi, kartları nerede olursa olsun yalnızca siz seçtiğinizde kullanır.

#### Codec ayarları {#codec-settings}

Karttaki **...** o codec'in ayarlarını açar. Otomatik seçim bu ayarları hiçbir zaman kullanmaz.

- Kullanılan codec'in bir ayarını değiştirdiğinizde cihaz yeniden bağlanır. Yalnızca **Bitpool** yeniden bağlanmadan değişir.
- Her codec kendi ayarlarını saklar. aptX Adaptive ve aptX Adaptive LL de ayarlarını ayrı saklar.
- Ayarlar yalnızca codec'in desteklediği ve cihazın listelediği seçenekleri sunar. Tüm seçenekleri *(desteklenmiyor)* işaretiyle görmek için **Yalnızca desteklenen seçenekleri göster** anahtarını kapatın. Cihaz bu ek seçenekleri reddedebilir. Anahtarı yeniden açtığınızda cihazın listelemediği her şey Otomatik'e döner.
  - Anahtar kapalıyken SBC ve SBC XQ için bitpool 53 yerine 250'ye kadar çıkar. Böylece cihazın yüksek bit hızlarıyla nasıl başa çıktığını test edebilirsiniz. Bir SBC çerçevesi medya paketine sığmazsa BlueCaster, çerçeve sığana kadar bitpool'u düşürür. Bitpool'u 53'ün üzerine çıkarmak cihazın yeniden bağlanmasına neden olabilir.

| Ayar | Codec'ler | Seçenekler |
|:-----|:----------|:-----------|
| **Kalite** | LDAC | **Yüksek** / **Orta** / **Düşük** (990 / 660 / 330 kbps) |
| | LHDC V5 | **Yüksek** / **Orta-yüksek** / **Orta** / **Düşük** (1000 / 900 / 500 / 400 kbps). ABR açıkken devre dışıdır: ABR 400 kbps veya altında kalır |
| | aptX Adaptive | **Yüksek**. **aptX Adaptive LL** 265 kbps, 48 kHz'dir ve ABR içermez (bkz. [aptX Adaptive](#aptx-adaptive)) |
| | AAC, Opus, SBC, SBC XQ | Yalnızca **Yüksek**: Cihazın kabul ettiği en yüksek bit hızı. ABR veya VBR bu hızı yine de değiştirir |
| | SSC | Yalnızca **Yüksek**: 192 kbps, 96 kHz'te 584 kbps (bkz. [SSC](advanced#ssc)) |
| | aptX, aptX HD, aptX LL, FastStream | Codec tarafından sabitlenir |
| **ABR** | LDAC, LHDC V5, aptX Adaptive, SBC, SBC XQ, SSC | Bağlantı zayıfken bit hızını düşürür (bkz. [ABR](#abr)). AAC'de bunun yerine **VBR** vardır |
| **Düşük gecikme** | LHDC V5, listeleyen cihazlarda | Aşağıya bakın |
| **Örnekleme hızı** | Tümü | Yalnızca cihazın listelediği hızlar. Otomatik: 48 kHz, yoksa listelenen başka bir hız (öncelikle 44,1 kHz). Otomatik hiçbir zaman 96 kHz seçmez: 96 kHz duyulabilir bir kazanç sağlamadan gecikme ekler (Windows sesi 48 kHz'de karıştırır) |
| **Bit derinliği** | LDAC, LHDC V5, SSC | Cihazın listelediğine göre 16 veya 24 bit. Otomatik: 24 bit |
| | aptX HD, aptX Adaptive | 24 bit |
| | Diğerleri | 16 bit |
| **Bitpool** | SBC, SBC XQ | İki tutamaçlı bir kaydırıcı: En yüksek değer kullanılan bitpool'dur, en düşük değer ABR'nin inebileceği sınırdır. **Otomatik** ikisini de sıfırlar. SBC XQ, 44,1 kHz'de 47'ye, 48 kHz'de 43'e kadar çıkar |

AAC ve LHDC V5'in bit hızları, cihazın listelediği en yüksek değeri aşmaz.

LHDC V5'in **Düşük gecikme** ayarı: ABR kapalıyken bit hızı 500 kbps ile başlar ve bağlantı yetişebildiği sürece önce 900, ardından 1000 kbps'ye yükselir. Bağlantı yetişemezse bit hızı kademeli olarak düşer ve bir süre sorunsuz geçtikten sonra yeniden yükselir.

Geliştirici modu, SBC çerçeve yapılandırması gibi başka codec seçenekleri de ekler (bkz. [Codec seçenekleri](advanced#developer-codec-options)).

#### OPPO Hi-Res {#oppo-hi-res}

OPPO kulak içi kulaklıklar, Hi-Res açıldığında LHDC V5'i daha yüksek bit hızıyla alabilir.

- LHDC V5, en yüksek bit hızını listeleyen OPPO kulak içi kulaklıklara akış yaptığında BlueCaster kulaklıktan bir kez Hi-Res'i açmasını ister. **Düşük** kalitede veya ABR ile bu istek gönderilmez.
- Kulaklık bir kez yeniden bağlanır ve Hi-Res bit hızını yükselttiğinde Giriş ekranı bunu bildirir.
- Hi-Res bit hızını yükseltmediyse BlueCaster Hi-Res'i yeniden kapatır.

#### Arama codec'leri {#call-codecs}

Klasik bir cihazın mikrofonu açıkken kartlar, müzik codec'leri yerine arama codec'lerini gösterir: LC3 (32 kHz), mSBC (16 kHz) ve CVSD (8 kHz).

- **Otomatik seçim** açıkken arama bağlantısı, iki tarafın da desteklediği en iyi codec'i seçer.
- Otomatik seçim kapalıyken arama codec'ini seçmek için bir karta tıklayın. Kulaklık bu codec'i desteklemiyorsa BlueCaster bir alttaki codec'i kullanır.

Bir LE Audio cihazının mikrofonu açıkken **Mikrofon** kartı (LC3, mono) görünür. Otomatik seçim kapalıyken bu kartın **...** düğmesi mikrofonun örnekleme hızını ayarlar. Hızı değiştirmek cihazı yeniden bağlar.

### Ses cihazları {#audio-devices}

#### Cihaz ekleme {#adding-a-device}

1. Kulaklığı eşleştirme moduna alın.
2. **Ses cihazları** ekranında **Cihaz ekle**'ye, ardından **Cihazları tara**'ya tıklayın. BlueCaster 30 saniye boyunca yakındaki cihazları arar.
3. Cihazın yanındaki **Ekle**'ye tıklayın. BlueCaster cihazı kaydeder ve bağlar.

- Tarama cihazı bulamazsa cihazın adresini **Elle:** alanına girip **Ekle**'ye tıklayın.
- Kulaklık, bağdaştırıcıyı bilgisayarınızın adı ve ardından BlueCaster olarak görür, örneğin *Taro-PC (BlueCaster)*.
- Cihaz Windows'ta zaten eşleştirilmişse BlueCaster önce sorar. Bu bağdaştırıcı üzerinden yapılan bir eşleştirme içe aktarılabilir (bkz. [Windows'tan eşleştirmeleri içe aktarma](#import-pairings)).

{: .warning }
Bir cihazı kaldırmak cihazın ayarlarını ve eşleştirmesini de siler. Cihazın yeniden bağlanabilmesi için yeniden eşleştirilmesi gerekir.

#### Çıkış kaynağı {#output-source}

- **Windows varsayılanı**'nı, **Ses cihazları** altındaki bir çıkış cihazını, bir sanal cihazı veya bir uygulamayı seçin (bkz. [Yakalama modları](#capture-modes)).
- Yeni bir cihazın başlangıç kaynağı, yüklü kablolara bağlıdır (bkz. [Mikrofon için kablolar](#microphone-cables)).
- Listenin yanında, Windows'un yakalanan cihazı karıştırdığı biçim gösterilir. Kulaklık farklı bir biçimde akış yaptığında biçim kehribar rengine döner. Akış dönüştürmeyle yine de çalışır.

#### Giriş kaynağı {#input-source}

**Giriş kaynağı**, kulaklığın mikrofonunu aramalar ve sesli sohbet için Windows'a gönderir.

- BlueCaster mikrofonun sesini VB-CABLE gibi bir sanal ses kablosuna verir.
- Liste her kabloyu, uygulamaların kayıt yaptığı tarafın adıyla gösterir (VB-CABLE için *CABLE Output*). Uygulamalarınızda mikrofon olarak bu tarafı seçin.
- Cihaz bağlıyken bu kablo Windows'un varsayılan mikrofonudur. Cihazın bağlantısı kesildiğinde önceki varsayılan mikrofon geri gelir.
- **Otomatik**: Mikrofonu yalnızca bir uygulama mikrofondan kayıt yaparken açar. Böylece geri kalan zamanda kayıttan yürütme tam kalitesini korur.

**Kapalı** ile Giriş ekranındaki ve bildirim alanı penceresindeki mikrofon düğmesi aynı ayardır. Düğme önceki modu geri yükler.

#### Mikrofon açıkken {#microphone-open}

- Klasik bir cihaz sesi arama bağlantısı üzerinden çalar: arama kalitesinde mono (CVSD, mSBC veya LC3). Mikrofon kapandığında cihaz yeniden bağlanmadan kendi codec'ine döner.
- Bir LE Audio cihazı LC3 çalmaya devam eder. Bu durumda kayıttan yürütme mikrofonun örnekleme hızında, genellikle 32 kHz'de çalışır. Mikrofon açılırken veya kapanırken ses kısa bir süre kesilir.
- Bazı kulaklıklar mikrofonu reddedebilir veya arama olmadığı hâlde devam eden bir arama gösterebilir.

Kenar çubuğunda, Giriş ekranında ve bildirim alanı penceresinde codec'in altındaki **Mikrofon:** satırı mikrofonun codec'ini ve hızını gösterir (*Mikrofon: mSBC 16 kHz*). Kırmızı nokta, mikrofonun açık olduğunu gösterir.

Satırın yanındaki mikrofon düğmesi:

| Düğme | Anlamı |
|:------|:-------|
| Kesikli | Otomatik mod bir uygulamayı bekliyor |
| Uyarı işareti | Mikrofon açılamadı. Nedeni görmek için düğmenin üzerine gelin |

#### Mikrofon ayarlamaları {#microphone-adjustments}

Alttaki **Mikrofon ayarlamaları**, mikrofon sesini uygulamalara ulaşmadan önce işler.

| Denetim | İşlevi |
|:--------|:-------|
| **Kazanç** | -12 ile +24 dB arası. Bir sınırlayıcı, yükseltilmiş mikrofon sesinin bozulmasını önler |
| **Gürültü bastırma** | Fan veya uğultu gibi sürekli arka plan gürültüsünü giderir. Yaklaşık 20 ms gecikme ekler |
| **Gürültü kapısı** | Mikrofon sesi seçilen düzeyin altında kaldığı sürece mikrofonu susturur |
| **Kompresör** | Sesinizin düzeyini dengeler: alçak sesler yükselir, yüksek sesler alçalır |

**Tanılama** ekranındaki **Mikrofon** testi, mikrofonu uygulamaların duyduğu şekilde kaydeder.

#### Mikrofon için kablolar {#microphone-cables}

Bir kablo yüklüyse yeni bir cihazın mikrofonu bu kabloya verilir: öncelikle VB-CABLE'a, yoksa Hi-Fi Cable'a. Hi-Fi Cable cihazın **Çıkış kaynağı** ise mikrofon bu kabloya verilmez. Mikrofon **Otomatik** modda başlar.

| Yüklü kablolar | Sesin kaynağı | Mikrofonun verildiği yer |
|:---------------|:--------------|:-------------------------|
| İkisi de | Hi-Fi Cable | VB-CABLE |
| Biri | Varsa bir monitörün veya televizyonun sesi, yoksa Windows'un varsayılan çıkışı | O kablo |
| Hiçbiri; monitör veya televizyon sesi ve bir ses kartı var | Monitör veya televizyon | Ses kartı, **Kapalı** olarak ayarlı |
| Hiçbiri; diğer durumlar | Windows'un varsayılan çıkışı | – |

Yalnızca LE Audio destekleyen bir cihaz her zaman **Windows varsayılanı** ile başlar.

*CABLE Input* ve *CABLE Output* aynı kablonun iki ucudur. Bu nedenle sanal bir çıkış kaynağı ile mikrofon için iki kablo gerekir (bkz. [Sanal kablolar](#virtual-cables)):

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart LR
    apps["Uygulamalar"] --> hifi["Hi-Fi Cable"] --> bc1["BlueCaster"] --> hp["Kulaklık"]
    mic["Kulaklığın<br>mikrofonu"] --> bc2["BlueCaster"] --> vb["VB-CABLE"] --> rec["Mikrofonu kullanan<br>uygulamalar"]
```

- Daha sonra bir kablo yüklediğinizde BlueCaster, otomatik olarak yapılandırdığı cihazları yeniden yapılandırır. Kendi seçtiğiniz çıkış kaynağı veya mikrofon olduğu gibi kalır.
- **Giriş kaynağı** listesinde BlueCaster'ın yakaladığı kablo, **Çıkış kaynağı** listesinde ise mikrofonun verildiği kablo yer almaz.

**Giriş kaynağı** altındaki uyarılar:

- Hi-Fi Cable'ın kayıttan yürütme ve kayıt tarafları, Windows ses ayarlarında farklı örnekleme hızlarında çalışıyor. Uygulamalar hiçbir şey duymuyorsa iki tarafı da aynı hıza ayarlayın.
- Mikrofonun kablosu Windows'un varsayılan çıkışıdır. Bu durumda uygulamalar kayıttan yürütülen sesi mikrofonla karışık duyar.

#### Ekolayzer {#equalizer}

**Ekolayzer**, bir cihaza gönderilen sesi en fazla 16 noktayla şekillendirir. Ekolayzer varsayılan olarak kapalıdır. Yeni bir ekolayzer, standart 10 bantlı frekanslarda düz on noktayla başlar.

| İşlem | Nasıl yapılır |
|:------|:--------------|
| Nokta ekleme | Grafiğe çift tıklayın veya **Nokta ekle**'ye tıklayın |
| Noktayı taşıma | Noktayı sürükleyin: Sola/sağa frekansı, yukarı/aşağı kazancı (±12 dB) değiştirir |
| Genişliği (Q) değiştirme | Noktanın üzerinde fare tekerleğini kaydırın |
| Türü değiştirme veya silme | Noktaya sağ tıklayın: **Tepe**, **Alçak raf**, **Yüksek raf**, **Bas kesme**, **Tiz kesme** |
| Tam değerleri ayarlama | Bir noktaya tıklayın ve grafiğin altındaki alanları kullanın |
| Klavyeyle kullanma | Tab tuşuyla bir noktaya gidin. Ok tuşları noktayı taşır (Shift ile daha büyük adımlar), Page Up / Page Down Q'yu değiştirir, Delete noktayı siler |
| Noktaları dosyaya kaydetme | **Dışarı aktar**: AutoEq'in ve diğer birçok ekolayzer uygulamasının da kullandığı Equalizer APO biçimi |
| Noktaları dosyadan yükleme | **İçeri aktar**: noktaları bir Equalizer APO veya AutoEq parametrik EQ dosyasındaki (.txt) en fazla 16 filtreyle değiştirir. Ön kazancı BlueCaster kendisi ayarlar |
| Noktaları ön ayar olarak kaydetme | **Ön ayar adı** alanına bir ad yazıp **Ön ayarı kaydet** düğmesine tıklayın. Aynı adlı ön ayar varsa değiştirilir |
| Başka bir ön ayara geçme | **Ön ayar** listesinden seçin. Ön ayarlar tüm cihazlarda ortaktır |

- Değişiklikler, cihaz akış yaparken yeniden bağlanmadan uygulanır.
- BlueCaster, yükseltmelerin sesi bozmasını önlemek için düzeyi eğrinin en yüksek yükseltmesi kadar düşürür. Bu nedenle bir bandı yükseltmek, o bandı daha yüksek yapmak yerine geri kalan sesi kısar.

İletişim kutusunun altındaki **Kulaklık ekolayzeri**, kulaklığın kendi ekolayzerini denetler. Hazır ayarlar ve bantlar, üreticinin uygulamasındakilerle aynıdır. Bu bölüm, desteklenen bir kulaklığa akış yapılırken görünür (üreticiler için bkz. [Giriş](#home)).

- Ayar kulaklıkta kaydedilir. Bu nedenle telefonunuzda dinlerken de geçerlidir.
- Her bant için bir kaydırıcı göstermek üzere **Özel**'i seçin.
- BlueCaster'ın ekolayzeri ile kulaklık ekolayzerinin etkileri toplanır. PC'de ince ayar yapmak için kulaklık ekolayzerini düz bir hazır ayara getirin.

#### Tüm ses cihazları {#all-audio-devices}

Listenin üstündeki **Tüm ses cihazları**, tüm cihazlar için geçerli olan anahtarları içerir:

- **Windows ses düzeyi eşitleme** (bkz. [Ses düzeyi](#volume))
- **Ses düzeyi sınırı** (bkz. [Ses düzeyi](#volume))
- **Çalmayı ses cihazının düğmeleriyle denetle** (bkz. [Kulaklık düğmeleri](#headphone-buttons))
- **Otomatik olarak yeniden bağlan** (bkz. [Bağlantı zaman aşımları](#connection-timeouts))
- **Başlangıçta son kullanılan cihaza bağlan** (bkz. [Yeniden bağlanma](#reconnecting))

Geliştirici modunda **Tüm ses cihazları** bölümünde bir de **Geliştirici** sekmesi bulunur. Burada BlueCaster'ın menzil dışına çıkan kulaklığa nasıl yeniden bağlanacağını belirleyebilirsiniz (bkz. [Menzil dışındayken yeniden bağlan](advanced#away-reconnect)).

### Tanılama

#### Sekmeler ve araçlar {#diagnostics-tabs}

| Sekme veya araç | Gösterdiği bilgiler |
|:----------------|:--------------------|
| **Akış** | Akış sırasında: bit hızı, kayıplar, gönderim kuyruğu ve bildirilen gecikme (bkz. [Bağlantı kalitesi ve AFH](#link-quality)). Kulaklık setinin mikrofonu açıkken arama bağlantısı ve bir **Mikrofon** kartı da gösterilir |
| **Radyo** | Akış sırasında sinyal, radyo süresi ve AFH kanalları. Ayrıca bağlantının 79 Bluetooth kanalından hangilerini kullandığı, Wi-Fi kanalları ve daha temiz bir bağlantı için ipuçları (bkz. [Radyo sekmesi](advanced#radio-tab)) |
| **Ses yakalama** | Akış sırasında: **Çıkış kaynağı**, biçimi ve bilgisayar yetişemediği için atılan ses |
| **Codec ayrıntıları** | Geliştirici modunda, akış sırasında: medya yükü ve codec çerçeveleri, ayrıca cihazın listeledikleri ile kullanılanlar yan yana |
| **Mikrofon** | Klasik bir cihazın kulaklık seti mikrofonunu test eder: **Kayıt yap** en fazla 10 saniye kaydeder, **Çal** kaydı kulaklıkta çalar. Henüz LE Audio için kullanılamaz |
| **Bağlantı akışı** | Son bağlantı denemesinin on bir aşaması; her aşama Tamam, Uyarı veya Başarısız olarak işaretlenir |
| **Günlük** | Düzeye, metne veya geçerli denemeye göre filtrelenen canlı günlük. **Günlük klasörünü aç**, maskelenmemiş günlük dosyalarını açar |
| **HCI yakalamayı başlat** | Bluetooth trafiğini kaydeder (bkz. [Medya akışını doğrulama](advanced#verify-stream)) |
| **Tanılamayı kopyala** | Hata raporu için bir özet: sürüm, işletim sistemi, bağdaştırıcı, ses cihazı, akış, uyarılar ve son günlük |

**Bluetooth adreslerini gizle** (varsayılan olarak açık), adresleri ve cihaz adlarını `<addr-1>`, `<device-1>` gibi değerlerle değiştirir. Maskeleme USB seri numaralarını, dosya yollarını ve kullanıcı adınızı da gizler. Kilitlenme raporları ve kopyalanan hata metinleri de aynı şekilde maskelenir.

#### Sorun bildirme {#report-a-problem}

1. **Ayrıntılı günlük kaydı** altında **Ayrıntılı (debug)** veya **Her şey (trace, 1 saat)** seçeneğini belirleyin.
2. Sorunu yeniden oluşturun.
3. **Tanılama paketi** altında **Kaydet…**'e tıklayın ve HCI yakalamalarının eklenip eklenmeyeceğini seçin. BlueCaster günlükleri, kilitlenme raporlarını, sistem bilgilerini, ayarları (bağlantı anahtarları hiçbir zaman dahil edilmez) ve HCI uçuş kaydedicisini tek bir `.zip` dosyasına kaydeder.
4. Tanılama bilgileriyle doldurulmuş yeni bir hata raporu açmak için **GitHub'da bildir**'e tıklayın. Paketi rapora sürükleyin.

- Debug günlük kaydı, yeniden başlatmalar dahil 24 saat açık kalır ve ardından otomatik olarak kapanır.
- Paketler ayarlar klasöründeki `logs\bundles\` klasörüne kaydedilir. En yeni 3 paket saklanır.

{: .note }
Sizden istenmedikçe HCI yakalamalarını kapalı bırakın. Paketteki HCI yakalamaları ses, Bluetooth adresi, cihaz adı veya eşleştirme anahtarı içermez. HCI yakalamalarını eklerseniz ve geliştirici modunda **Yonga bilgilerini oku** seçeneğini kullandıysanız pakette bağdaştırıcının adresini içeren bu rapor da bulunur.

#### Her zaman kaydedilenler {#always-recorded}

BlueCaster, yalnızca bir kez yaşanan bir sorunun da incelenebilmesi için bazı verileri sürekli kaydeder:

- **HCI uçuş kaydedicisi**: Bluetooth trafiğinin son birkaç dakikası, eşleştirme anahtarları olmadan. Bir akış başarısız olduğunda veya bir bağlantı koptuğunda `logs\hci\` klasörüne kaydedilir. En yeni 10 dosya saklanır.
- **Kilitlenme raporları**: `logs\crash\` klasöründe bir metin dosyası, Windows'ta ayrıca bir mini döküm. Her program için en yeni 5 rapor saklanır.
- **Günlükler**: Normal bir günün günlüğü 1 MB'ın oldukça altındadır ve son 7 günün günlükleri saklanır. Ayrıntılı günlük kaydında bir günün dosyası en fazla 100 MB debug satırı içerir.

### Bağdaştırıcılar

#### Bağdaştırıcı listesi {#adapter-list}

- **Sürücü**, **Orijinal sürücü** (Windows'un veya üreticinin yüklediği sürücü) ya da **WinUSB** (BlueCaster'ın kullandığı sürücü) olur.
- Çoğu bağdaştırıcı, Windows Bluetooth'u veya BlueCaster bağdaştırıcıyı kullandıktan sonra adresini ve Bluetooth sürümünü gösterir. Realtek bağdaştırıcılar adreslerini baştan gösterir.

#### Sürücü ve üretici yazılımı {#adapter-driver-firmware}

- **WinUSB sürücüsüyle değiştir** / **Orijinal sürücüyü geri yükle** (bkz. [Kurulum](setup#winusb)). Windows her seferinde yönetici izni ister.
- Geri yükleme, Windows'un bu bağdaştırıcı üzerinden eşleştirdiği cihazlar için BlueCaster'daki daha yeni eşleştirmeleri de Windows'a kopyalar. Bu cihazlar daha sonra Windows'ta yeniden eşleştirme gerekmeden bağlanır.
- **Bluetooth yongası** bölümünde **Üretici yazılımını indir**, **İndirme sayfasını aç** ve **Üretici yazılımı klasörünü aç** düğmeleri bulunur (bkz. [Üretici yazılımı](setup#firmware)). Diğer üreticilerin bağdaştırıcıları, üretici yazılımlarının nereden geldiğini gösterir, örneğin **MediaTek sürücüsünden** veya **Gerekmiyor**.
- Üretici yazılımı Realtek'in Windows sürücüsünden gelen bir Realtek bağdaştırıcıda **Özel üretici yazılımı kullan** düğmesi bulunur. **Sürücünün üretici yazılımını kullan** sürücünün üretici yazılımına geri döner.

{: .note }
**Sınırlama:** Geri yükleme, LE anahtarlarını Windows'a kopyalamaz. Windows'un LE üzerinden kullandığı bir cihazın (LE Audio) Windows'ta yeniden eşleştirilmesi gerekir. Geliştirici modu LE anahtarlarını kopyalamayı deneyebilir (bkz. [Hata ayıklama](advanced#developer-debug)).

#### BlueCaster'ın kullanamadığı bağdaştırıcılar {#unsupported-adapters}

BlueCaster'ın kullanamadığı bir bağdaştırıcı (bazı MediaTek, Qualcomm ve Realtek modelleri) kendi sürücüsünü korur. Bu bağdaştırıcının WinUSB ve üretici yazılımı düğmeleri devre dışıdır. **Araçlar > Araçları seçin** altında **Yonga araçları ve desteklenmeyen bağdaştırıcılar** açıkken yine de WinUSB atayabilir ve rapor için yonganın ayrıntılarını okuyabilirsiniz (bkz. [Yonga](advanced#developer-chip)).

#### Bluetooth ve Wi-Fi {#adapter-bluetooth-wifi}

- **Radyo** sekmesindeki **Wi-Fi kanallarından kaçın**: Otomatik, Kapalı veya El ile (bkz. [Wi-Fi kanallarından kaçınma](#avoid-wifi)).
- **Bluetooth yığını**: Bluetooth'un durumu ve **Bluetooth'u yeniden başlat**.

#### İki bağdaştırıcı {#two-adapters}

- İki bağdaştırıcıya WinUSB atandığında her kartta **Bu bağdaştırıcıyı kullan** görünür. Düğmeye tıkladığınızda Bluetooth o bağdaştırıcıda yeniden başlar ve etkin bir akış yeniden bağlanır.
- **Otomatik seç**, bulunan ilk bağdaştırıcıya geri döner.
- Seçilmiş ancak henüz kullanılmayan bir bağdaştırıcı (örneğin başka bir program kullandığı için) **Seçildi** olarak işaretlenir.

### Ayarlar

| Sekme | Ayarlar |
|:------|:--------|
| Genel | Görünüm: Dil, tema (Sistem / Açık / Koyu), cihaz sırası (Ada göre / Eklenme tarihine göre)<br>Başlangıç: **Windows ile başlat** ve **Bildirim alanında başlat** (bkz. [Windows ile başlatma](#autostart)), **Bildirim alanına küçült** ve **Bildirim alanı penceresini açan yer** (bkz. [Bildirim alanı ve pencere](#tray))<br>Bildirimler: **Bir cihaz bağlandığında bildir** (varsayılan olarak açık); **Pil azaldığında bildir**: **%20 altında** (varsayılan), **%10 altında**, **%5 altında** veya **Hiçbir zaman**, her bağlantıda bir kez<br>**Bir cihaz iyi çalıştığında rapor iste** (varsayılan olarak açık): En az iki güne yayılan 30 dakikalık sorunsuz oynatmadan sonra **Giriş** sayfasında sorulur. Rapor tarayıcınızda açılır ve siz göndermeden hiçbir şey gönderilmez |
| Kısayollar | **Bağlan veya bağlantıyı kes**, **Bağlantıyı kes**, **Sonraki cihaza geç**, **Ses düzeyini artır**, **Ses düzeyini azalt**, **Mikrofonu sessize al veya sesini aç**, **Kulaklık seti mikrofonunun modunu değiştir**, **Ekolayzeri aç veya kapat**, **BlueCaster'ı aç**, **Bildirim alanı penceresini aç veya kapat** ve **Ses gecikmesini sıfırla** (bkz. [Artan gecikme](#growing-delay)) için kısayollar. |
| Güncelleştirmeler | **Güncelleştirmeleri denetle**, **Başlangıçta güncelleştirmeleri denetle**, **Güncelleştirme denetimine ön sürümleri dahil et**, **Şimdi güncelleştir** (bkz. [Güncelleştirmeler](#updates)) |
| Gelişmiş | **Artırılmış ses önceliği** (Windows, varsayılan olarak kapalı): bilgisayar yoğun yük altındayken ses kesintilerini azaltabilir<br>**Geliştirici modu** (bkz. [Gelişmiş özellikler ve geliştirici modu](advanced#developer-mode)), **Ayarlar klasörünü aç**, **Kurulumu başlat**, **Yedekle**, **Geri yükle**, **Tüm ayarları sıfırla** |

- Kısayollar oyunlar dahil her uygulamada çalışır.
- Kısayol atamak için kısayolun düğmesini seçip tuşlara basın: Ctrl, Alt, Shift veya Win ile birlikte bir harf, rakam, F1–F24, Boşluk, ok tuşu, Insert, Delete, Home, End, Page Up, Page Down veya sayısal tuş takımında Enter dışındaki bir tuş. Sayısal tuş takımındaki rakamlar ve ondalık tuşu yalnızca Num Lock açıkken çalışır.
- **Bluetooth bağdaştırıcısı** altında, [bildirim alanı menüsündeki iki bağdaştırıcı seçeneğinin](#tray-adapter) her biri için bir kısayol bulunur.
- **Gürültü denetimi** altında gürültü denetimi olan kulaklıklarda her mod için bir kısayol, ayrıca **Sonraki mod** ve **Kapalı** bulunur. Bir modun kısayoluna bir kez basınca o mod açılır, yeniden basınca gürültü denetimi kapanır. **Sonraki mod**, kulaklığın desteklediği bir sonraki moda geçer. Bu kısayollar geliştirici modunda veya bağlı kulaklık gürültü denetimi sunduğunda görünür.

**Hakkında** ekranı sürümü, lisansları ve sanal ses kabloları iletişim kutusunu gösterir.

### İlk çalıştırma kurulumu

**Kurulum sihirbazı**, siz bir kez tamamlayana veya atlayana kadar ilk başlatmada açılır. **Ayarlar > Gelişmiş > Kurulumu başlat** sihirbazı yeniden açar. Bkz. [Kurulum](setup#first-run).

## Bildirim alanı ve pencere {#tray}

- Bildirim alanı penceresini açmak için bildirim alanı simgesine **sol tıklayın**.
- Menü için **sağ tıklayın**: **BlueCaster'ı aç**, cihazlarınız (bağlamak için bir cihaza tıklayın; 10'dan fazlaysa kalanlar **Diğer cihazlar** altındadır), gürültü denetimi olan kulaklıklara akış yapılırken **Gürültü denetimi** modları, **Bağlantıyı kes** ve **Çıkış**.
- Akış sırasında menüde **Ses düzeyi** (kulaklık kendi ses düzeyini bildiriyorsa), modlarıyla birlikte **Kulaklık seti mikrofonu** (**Uygulamalar için mikrofon** ayarlandıysa), **Ekolayzer** (cihaz için bir [ekolayzer](#equalizer) ayarlandıysa) ve **Ses gecikmesini sıfırla** (bkz. [Artan gecikme](#growing-delay)) seçenekleri de görünebilir.
- Geliştirici modunda **Geliştirici > Özellikler > Bildirim alanı simgesinde pil düzeyini göster** ayarını açarsanız, bildirim alanı simgesi akış yapılan cihazın pil düzeyini sayı olarak gösterir. Pil düzeyini bildirmeyen cihazlarda BlueCaster simgesi değişmez.

### Bağdaştırıcıyı bildirim alanından değiştirme {#tray-adapter}

Bildirim alanı menüsünden Bluetooth bağdaştırıcısını BlueCaster ile Windows arasında değiştirebilirsiniz:

- **Bağdaştırıcıyı Windows'a geri ver** akışı durdurur ve Windows'un bağdaştırıcıyı yeniden kullanmasını sağlar.
- **Bağdaştırıcıyı BlueCaster'a geçir ve bağlan** bağdaştırıcıyı geri alır ve son kullandığınız cihazı bağlar. Bu seçenek, BlueCaster bağdaştırıcıyı daha önce kullandıysa görünür. Bu bağdaştırıcı üzerinden Windows ile eşleştirilen cihazlar, bağdaştırıcıyı geri verene kadar çalışmaz.

Windows her seferinde yönetici izni ister. Önce karar vermeniz gereken bir şey varsa bunun yerine **Bağdaştırıcılar** ekranı açılır. Örneğin bir sürücü paketinin kaldırılması gerekiyorsa veya Windows'ta bir fare çalışmaz hale gelecekse bu ekran açılır.

### Pencerenin açıldığı yer {#flyout-position}

**Ayarlar > Genel > Bildirim alanı penceresini açan yer**:

| Seçenek | Bildirim alanı simgesinin açtığı | Bildirim alanı penceresi |
|:--------|:---------------------------------|:-------------------------|
| **Bildirim alanı simgesi** (varsayılan) | Bildirim alanı penceresi | Bildirim alanı simgesinden açılır |
| **Hızlı Ayarlar (ses düzeyi düğmesi)** (Windows 11) | Ana pencere | Hızlı Ayarlar ile birlikte, panellerinin üstünde açılır ve Hızlı Ayarlar ile birlikte kapanır |
| **Hiçbiri** | Ana pencere | Açılmaz |

### Küçültme ve kapatma {#tray-minimize}

- **Ayarlar > Genel > Bildirim alanına küçült** açıkken (varsayılan) pencereyi küçültmek veya kapatmak pencereyi yalnızca bildirim alanına gizler. Akış devam eder.
- Ayar kapalıyken pencere görev çubuğuna küçülür ve pencereyi kapatmak BlueCaster'dan çıkar.
- Bildirim alanı menüsündeki **Çıkış** veya **Ayarlar > BlueCaster'dan çık**, akışı durdurur, bağdaştırıcıyı serbest bırakır ve BlueCaster'ı tamamen kapatır.

## Windows ile başlatma {#autostart}

**Ayarlar > Genel > Windows ile başlat** açıkken oturum açtığınızda BlueCaster başlar ve ana pencere açılır. **Bildirim alanında başlat** da açıksa yalnızca bildirim alanı simgesi görünür. Her iki seçenek de [ilk kurulum](setup#first-run) onları açana kadar kapalıdır.

## Linux (Deneysel) {#linux}

BlueCaster penceresi henüz gerçek bir Linux masaüstünde veya gerçek kulaklıklarla test edilmedi. BlueCaster'ı yüklemek ve bağdaştırıcınızı hazırlamak için [Kurulum](setup#linux) sayfasına bakın.

Linux'ta Windows'a göre şunlar farklıdır:

- **Pencereyi açma:** BlueCaster'ı uygulama menüsünden açın. [Debian paketlerini](setup#linux-package) yüklemediyseniz kaynak kod klasöründe `target/release/bluecaster` komutunu çalıştırın. Pencere, Wayland ve X11'i destekler.
- **Bildirim alanı:** Masaüstünüzde bildirim alanı varsa BlueCaster orada bir simge gösterir. GNOME'da bu simgeler için bir uzantı gerekir. Pencereyi açmak için simgeye tıklayın. Linux'ta bildirim alanı penceresi yoktur.
- **Pencereyi kapatma:** Ses çalmaya devam eder. BlueCaster'ı durdurmak için **Ayarlar > BlueCaster'dan çık**'ı seçin veya `bluecaster-core --quit` komutunu çalıştırın. Masaüstünüzde bildirim alanı varsa **Ayarlar > Genel > Kapatıldığında bildirim alanına küçült** seçeneğini de kapatabilirsiniz. Bu durumda pencereyi kapattığınızda BlueCaster'dan da çıkılır.
- **Otomatik başlatma:** **Ayarlar > Genel > Oturum açıldığında başlat** seçeneğini açın. Her oturum açtığınızda BlueCaster penceresi açılır. Masaüstünüzde bildirim alanı varsa yalnızca simgenin görünmesi için **Bildirim alanında başlat** seçeneğini de açabilirsiniz.
- **Çıkış kaynağı:** **Sistem varsayılanı**'nı, bir ses cihazını, bir uygulamayı veya **BlueCaster** sanal cihazını seçin. Sanal cihazı seçerseniz sesi yalnızca kulaklığınızdan duyarsınız. Sanal kablo gerekmez. Ses yakalamak için [PipeWire](setup#linux-sound) gerekir.
- **Ses düzeyi:** **Windows ses düzeyi eşitleme** seçeneğinin adı **Sistem ses düzeyi eşitleme** olarak görünür.
- **Kulaklık düğmeleri:** Düğmeler, o anda çalan medya oynatıcıyı veya en son kullandığınız oynatıcıyı denetler. Oynatıcının, masaüstünüzün medya denetimlerini desteklemesi gerekir.
- **Güncelleştirmeler:** BlueCaster yeni sürümleri bildirir ancak yükleyemez. Yeni paketleri sürüm sayfasından indirin. Sisteminiz için paket yoksa paketleri kendiniz derleyin. Ardından [paketleri yükleyin](setup#linux-package).
- **Ayarlar klasörü:** BlueCaster ayarlarını `~/.config/bluecaster` klasöründe saklar.
- **Sürücüler:** Linux'ta sürücü gerekmez. Bu nedenle BlueCaster'da sürücü düğmeleri bulunmaz ve Windows'taki eşleştirmeler içe aktarılamaz.
- **Bağdaştırıcı erişimi:** **Bağdaştırıcılar** bölümünde, BlueCaster'ın bağdaştırıcıyı doğrudan mı yoksa sistem sürücüsüyle mi kullanacağını seçin. **Otomatik**, seçtiği yolu parantez içinde gösterir. İki yolun karşılaştırması için [Kurulum](setup#linux) sayfasına bakın.
- **Mikrofon:** Uygulamanızda mikrofon olarak **BlueCaster Microphone** cihazını seçin. Kulaklığın mikrofonu yalnızca bir uygulama kayıt yaparken açılır. BlueCaster'ın [bağdaştırıcıya doğrudan erişmesi](setup#linux-microphone) gerekir.
- **Kısayol tuşları:** Masaüstünüzün, uygulamaların kısayol kaydetmesine izin vermesi gerekir. GNOME ve KDE Plasma'nın güncel sürümleri buna izin verir. Diğer masaüstlerinde **Ayarlar** bölümünde **Kısayollar** sekmesi bulunmaz. Win yerine Super kullanılır. Masaüstünüz kısayolları onaylamanızı isteyebilir. Kısayolları masaüstünüzün ayarlarından da değiştirebilirsiniz.

## macOS (Deneysel) {#macos}

macOS için BlueCaster henüz gerçek Bluetooth bağdaştırıcıları veya kulaklıklarla test edilmedi. Başlamak için [Kurulum](setup#macos) sayfasına bakın.

Mac'te Windows'a göre şunlar farklıdır:

- **Menü çubuğu:** BlueCaster'ın bildirim alanı simgesi ve penceresi yerine menü çubuğunda bir simgesi vardır. Menüde bağlantı durumu ve pil düzeyi gösterilir. Menüden bir cihazı bağlayabilir veya bağlantısını kesebilir, ses düzeyini değiştirebilir, kulaklık seti mikrofonunun modunu değiştirebilir, ses gecikmesini sıfırlayabilir, ekolayzeri açıp kapatabilir, gürültü denetimini değiştirebilir, BlueCaster'ı açabilir ve uygulamadan çıkabilirsiniz.
- **Pencereyi kapatma:** Ses çalmaya devam eder ve BlueCaster Dock'ta kalır. Pencereyi yeniden açmak için Dock'taki simgeye tıklayın. BlueCaster'ı durdurmak için **BlueCaster'dan çık**'ı seçin veya Cmd+Q tuşlarına basın.
- **Otomatik başlatma:** **Ayarlar > Genel > Oturum açıldığında başlat** seçeneğini açın. Mac'inizde her oturum açtığınızda BlueCaster penceresi açılır.
- **Ayarlar:** Ayarları, menü çubuğundaki **BlueCaster > Ayarlar…** seçeneğiyle veya Cmd+, (virgül) tuşlarına basarak da açabilirsiniz.
- **Kısayol tuşları:** Ctrl, Alt ve Win yerine Control, Option ve Command kullanılır.
- **Bildirimler:** BlueCaster ilk kez bildirim göstereceğinde macOS izninizi ister. Bildirimlere izin vermezseniz **Ayarlar** bölümünde bildirim seçenekleri görünmez. Seçiminizi **Sistem Ayarları > Bildirimler** bölümünde değiştirebilirsiniz.
- **Çıkış kaynağı:** **Sistem varsayılanı**'nı, bir ses cihazını, bir sanal cihazı veya bir uygulamayı seçin. Bir uygulama, ses çaldıktan sonra listede görünür. Safari için, bir web sayfası ses çalarken **com.apple.WebKit.GPU** öğesini seçin. Bir uygulamanın veya mikrofonu da olan bir çıkış cihazının (ör. USB kulaklık seti) sesini gönderme henüz bir Mac'te test edilmedi.
- **Mikrofon:** Kulaklığın mikrofonunu uygulamalarınızda kullanmak için bir sanal ses cihazı gerekir. Bkz. [Kulaklığın mikrofonunu kullanma](setup#macos-microphone).
- **Ses düzeyi:** **Windows ses düzeyi eşitleme** seçeneğinin adı **Sistem ses düzeyi eşitleme** olarak görünür.
- **Güncelleştirmeler:** BlueCaster yeni sürümleri bildirir ancak yükleyemez. Yeni sürümü sürüm sayfasından indirin. macOS için bir sürüm yoksa [uygulamayı kendiniz derleyin](building#macos). Ardından eski uygulamayı yenisiyle değiştirin.
- **Ayarlar klasörü:** BlueCaster ayarlarını `~/Library/Application Support/BlueCaster` klasöründe saklar.
- **Sürücüler:** macOS'ta sürücü gerekmez. Bu nedenle BlueCaster'da sürücü düğmeleri bulunmaz ve Windows'taki eşleştirmeler içe aktarılamaz.
- **Kulaklık düğmeleri:** Çalmayı kulaklığın oynat/duraklat ve parça düğmeleriyle denetlemek için geliştirici modunda **Geliştirici > Özellikler > Çalmayı ses cihazının düğmeleriyle denetle** seçeneğini açın. Bu özellik henüz bir Mac'te test edilmedi.

## Ayarlar klasörü {#settings-folder}

BlueCaster ayarlarını, kayıtlı cihazlarını, eşleştirmelerini ve günlüklerini `%AppData%\BlueCaster` klasöründe saklar (**Ayarlar > Gelişmiş > Ayarlar klasörünü aç**). Aynı bilgisayardaki birkaç Windows kurulumunun paylaştığı bir klasör gibi farklı bir klasör kullanmak için:

1. BlueCaster'dan çıkın (**Ayarlar > BlueCaster'dan çık**).
2. Geçerli ayarlarınızı korumak için `%AppData%\BlueCaster` içindeki her şeyi yeni klasöre kopyalayın.
3. Başlat menüsünden **Hesabınız için ortam değişkenlerini düzenleyin**'i açın. `BLUECASTER_CONFIG_DIR` adlı bir değişken ekleyin ve değerini klasöre ayarlayın, örneğin `D:\BlueCaster`.
4. Oturumu kapatın, yeniden oturum açın ve BlueCaster'ı başlatın.

- Her kurulumda yolu, o kurulumun gördüğü şekilde girin: Sürücü harfleri farklı olabilir.
- Aynı Bluetooth bağdaştırıcısını kullanan kurulumlar eşleştirmeleri de paylaşır.

{: .warning }
BlueCaster'ı aynı klasörü kullanan iki kurulumda aynı anda çalıştırmayın.

## Yedekleme, geri yükleme ve sıfırlama {#backup}

**Ayarlar > Gelişmiş > Yedekleme**, ayarlarınızı, profillerinizi, kayıtlı cihazlarınızı ve üretici yazılımı dosyalarını tek bir .zip dosyasına kaydeder.

- **Yedekle**: Kulaklığınızın eşleştirmelerini de saklamak için **Eşleştirmeleri dahil et** seçeneğini açın. Eşleştirme anahtarları şifreli kalır, bu yüzden bunları yalnızca aynı kullanıcı hesabı geri yükleyebilir.
- **Geri yükle**, mevcut ayarlarınızı ve kayıtlı cihazlarınızı, yedekte varsa eşleştirmeleri de bu yedekle değiştirir. Yedekte olmayan eşleştirmeler korunur. BlueCaster'ın daha yeni bir sürümüyle oluşturulan yedek geri yüklenemez.
- **Tüm ayarları sıfırla**, ayarlarınızı, profillerinizi, kayıtlı cihazlarınızı ve eşleştirmelerinizi kaldırır. Kulaklığınızı yeniden eşleştirmeniz gerekir. Üretici yazılımı dosyaları, günlükler ve bağdaştırıcının sürücüsü korunur.

Geri yükleme veya sıfırlama sırasında akış durur ve BlueCaster otomatik olarak yeniden başlar. Günlükler yedeğe dahil değildir.

## CLI modu {#cli-mode}

`bluecaster-core.exe --cli`, pencereyle aynı çekirdeği kullanarak konsoldan akış yapar.

- Önce BlueCaster'dan çıkın (bildirim alanı > **Çıkış**), çünkü bağdaştırıcıyı aynı anda yalnızca bir program kullanabilir.
- CLI, kayıtlı cihazların ayarlarını okumaz. Her şeyi seçenek olarak siz verirsiniz.
- Test seçenekleri dahil tüm seçenekler için bkz. [Tüm seçenekler](advanced#all-options).

### Temel kullanım

```bash
# En iyi codec'i otomatik seç
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF
```

Ctrl+C akışı durdurur.

### Codec seçimi

```bash
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c ldac      # LDAC
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aptxhd    # aptX HD
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aptxll    # aptX Low Latency
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aptx      # aptX
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aac       # AAC
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c sbc       # SBC
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c lhdcv5    # LHDC V5
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c opus      # Opus (48 kHz, 256 kbps)
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c opus05    # PipeWire'ın Opus 05'i (PipeWire alıcılarına)
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c ssc       # SSC, Galaxy Buds için Samsung codec'i
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aptxad    # aptX Adaptive (48 kHz; 96 kHz için --rate 96000)
```

`-c auto` (varsayılan) otomatik seçim sırasını kullanır. Kulaklık istenen codec'i sunmuyorsa CLI bir hatayla durur. Uygulamada olduğu gibi kulaklığın sunduğu en iyi codec'i kullanmak için `--fallback` ekleyin.

### Kalite

```bash
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c ldac -q hq   # Yüksek, 990 kbps (varsayılan)
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c ldac -q sq   # Orta, 660 kbps
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c ldac -q mq   # Düşük, 330 kbps

# LHDC V5: hq 1000 / mhq 900 / sq 500 / mq 400 kbps
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c lhdcv5 -q sq   # Orta, 500 kbps

# aptX Adaptive: hq 427 / ll 265 kbps
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aptxad -q ll   # Düşük gecikme
```

Diğer codec'lerin kalite ayarı yoktur. Seçilen düzeye sahip olmayan bir codec `hq` ile çalışır.

### ABR (Uyarlamalı Bit Hızı) {#abr}

ABR, Bluetooth bağlantısı kararsız olduğunda bit hızını düşürür ve koşullar iyileştiğinde yeniden yükseltir. Pencerede ABR, codec'in ayarlarındadır. CLI modunda `-a` ekleyin.

| Codec | ABR'nin yaptığı |
|:------|:----------------|
| LDAC | Kalite modları arasında geçiş yapar |
| LHDC V5 | 160 ile 400 kbps arasında kalır. Bağlantı zorlanır zorlanmaz en alt kademeye iner, ardından her 5 s'de bir kademe yükselir |
| aptX Adaptive | Yüksek modu içindeki düzeyleri arasında kademeli geçiş yapar (bkz. [aptX Adaptive](#aptx-adaptive)) |
| SSC | Bit hızını 192'den 128'e, ardından 88 kbps'ye düşürür (96 kHz'te 584'ten 291'e, ardından 152 kbps'ye) |
| SBC, SBC XQ | Bitpool'u 2 düşürür ve her saniye 1 yükseltir |

SBC, SBC XQ, LHDC V5, aptX Adaptive ve SSC ile bir kademe aşağıda sorunsuz çalışan bir cihaz o kademede kalır. ABR, geri çekilmek zorunda kaldığı kademeyi 10 s sonra, ardından her seferinde iki kat daha uzun aralıklarla, en fazla 2 dakikaya kadar yeniden dener.

### Cihaz bulma

Önce kulaklığı eşleştirme moduna alın.

```bash
# USB bağdaştırıcısıyla bulunan yakındaki cihazlar (10 saniye; daha uzun süre için --scan 20)
bluecaster-core.exe --cli --scan
```

## Yakalama modları {#capture-modes}

Yakalama modu, kulaklığa hangi sesin ulaşacağını belirler. Yakalama modunu **Ses cihazları** ekranında **Çıkış kaynağı** olarak seçin:

| Mod | Kaydettiği ses |
|:----|:---------------|
| Windows varsayılanı | Windows'un varsayılan çıkış cihazının çaldığı ses: tüm uygulamalar karışık |
| Sanal cihaz | Uygulamaların seçilen cihaza (örneğin VB-CABLE) çaldığı ses |
| Bir ses cihazı | Tek bir çıkış cihazının çaldığı ses (hoparlörler, USB kulaklık seti, televizyon, ...) |
| Uygulama | Yalnızca tek bir uygulamanın çaldığı ses. Windows 11 veya Windows 10 sürüm 2004 (derleme 19041) ya da üstü gerekir |

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    apps["Uygulamalar"] --> out["Çıkış cihazı<br>(hoparlörler, HDMI televizyon, ...)"]
    apps --> virt["Sanal cihaz<br>(VB-CABLE, ...)"]
    out --> there["Orada da çalar"]
    out -.->|"Windows varsayılanı /<br>bir ses cihazı"| bc["BlueCaster"]
    virt -.->|"Sanal cihaz"| bc
    apps -.->|"Uygulama:<br>tek uygulama"| bc
    bc --> hp["Bluetooth kulaklık"]
```

{: .note }
**Windows varsayılanı**'nı yakalamak sesi kopyalar, bu nedenle ses varsayılan çıkış cihazında da çalar. Sesi yalnızca Bluetooth kulaklıkta duymak için VB-CABLE gibi bir sanal cihaz kullanın.

### Bağlıyken Windows varsayılan çıkışı {#default-output-while-connected}

Sanal cihaz veya ses cihazı seçildiğinde BlueCaster, akış süresince seçilen cihazı Windows'un varsayılan çıkışı yapar. Böylece uygulamalar, Windows ayarlarını değiştirmeden bu cihaza çalar.

- Akış durduğunda BlueCaster önceki varsayılan cihaza geri döner.
- Kendi varsayılan çıkışınızı korumak için (örneğin Voicemeeter ile), **Çıkış kaynağı** listesinin yanındaki **Varsayılan** kutusunun işaretini kaldırın.
- Varsayılan iletişim cihazı (arama uygulamalarının kullandığı cihaz) değişmez. Bu cihazın varsayılan çıkışla birlikte değişmesi için **Ses cihazları > Varsayılan iletişim cihazını varsayılan çıkışla birlikte değiştir** ayarını açın. Akış durduğunda önceki iletişim cihazı da geri gelir. Varsayılan mikrofon değişmez.
- Bazı uygulamalar yeniden başlatılana kadar önceki cihazda çalmaya devam eder.
- BlueCaster beklenmedik şekilde kapanırsa varsayılan cihazı Windows ses ayarlarından geri değiştirin.

### Sanal kablolar {#virtual-cables}

Ses için VB-Audio'nun **Hi-Fi Cable**'ı önerilir, çünkü en az gecikmeyi ekler. Hi-Fi Cable, [VB-Audio'nun sayfasında](https://vb-audio.com/Cable/) *HiFi-Cable & ASIO-Bridge* adıyla listelenir. Kulaklığın mikrofonu için **VB-CABLE** önerilir.

- Kablolardan biri eksikken **Ses cihazları** ekranı ve kurulum bir uyarı gösterir. Uyarıdaki **Daha fazla bilgi** iki kabloyu da listeler.
- VB-CABLE'ın **Yükle** düğmesi VB-Audio'nun VB-CABLE paketini (1,3 MB) indirir ve değiştirmeden yükler. Kablo görünmezse Windows'u yeniden başlatın.
- Hi-Fi Cable'ın **İndir** düğmesi VB-Audio'nun sayfasını açar. Hi-Fi Cable, ASIO Bridge ile birlikte gelir.
- Kaldırdığınız bir kablo hâlâ listeleniyorsa Windows'u yeniden başlatın.

{: .note }
İki kablo da VB-Audio'nun bağış usulü yazılımıdır ([vb-cable.com](https://vb-cable.com/)) ve bağışlar VB-Audio'ya gider. Bir şirkette veya başka bir kuruluşta VB-Audio, her kurulum için bir lisans ister ([lisanslama](https://vb-audio.com/Services/licensing.htm)).

### Ses cihazları {#sound-devices}

Monitörün HDMI sesi gibi boşta bir çıkış, sanal kablonun yerini tutabilir.

BlueCaster bağlandığında cihaz yoksa (çıkarılmış veya devre dışı bırakılmışsa) BlueCaster bunun yerine **Windows varsayılanı**'nı gönderir ve bağlantı durumu bunu belirtir.

{: .note }
Örnekleme hızı Otomatik olduğunda BlueCaster Windows'tan 48 kHz (veya kulaklığın listelediği başka bir hız) ister ve Windows sesi yeniden örnekler. Windows ses ayarlarındaki **Varsayılan Biçim**'i değiştirmeniz gerekmez. 96 kHz'de LDAC için codec'in ayarlarında 96 kHz'i seçin.

### Özel mod {#exclusive-mode}

Özel modda ("WASAPI Exclusive") çalan bir uygulama Windows karıştırıcısını atlar. Bu nedenle BlueCaster bu sesi cihazdan kaydedemez.

- Sanal kabloda BlueCaster bunun yerine kablonun kayıt tarafını (*CABLE Output*) kaydeder ve uygulama kabloyu serbest bıraktığında normal kayda geri döner.
- Çoğu ses cihazının kayıt tarafı yoktur. Uygulama cihazı tuttuğu sürece kulaklığa ses gitmez ve Giriş ekranı bunu bildirir.

Bunu önlemek için uygulamayı paylaşılan moda geçirin veya:

1. **Denetim Masası > Ses**'i açın.
2. **Kayıttan yürütme** sekmesinde cihazı seçin ve **Özellikler**'e tıklayın.
3. **Gelişmiş** sekmesinde **Uygulamaların bu aygıtın özel denetimini almasına izin ver** onay kutusunu temizleyin.

### Uygulama modu {#application-mode}

Uygulama modu, tek bir uygulamanın sesini gönderir; örneğin bir müzik çaları, bir tarayıcıyı veya bir efekt uygulamasını.

1. **Ses cihazları** ekranında **Çıkış kaynağı** listesini açın. Uygulama altında, liste o anda ses çalan uygulamaları gösterir.
2. Uygulamanız listede yoksa uygulamada çalmayı başlatın ve **Yenile**'ye tıklayın.
3. Uygulamayı seçin.

- Uygulamanın alt işlemleri de dahil edilir, bu nedenle tarayıcılar da çalışır.
- Uygulamanın çalışıyor olması gerekmez. BlueCaster uygulama başlar başlamaz göndermeye başlar ve uygulama yeniden başladıktan sonra uygulamayı yeniden yakalar.
- Uygulama kendi çıkış cihazında da çalmaya devam eder. Sesi yalnızca kulaklıkta duymak için o çıkış cihazının sesini kapatın. Sesi kapatmak BlueCaster'ın yakaladığı sesi etkilemez.
- Uygulamanın Windows Ses karıştırıcısındaki kaydırıcısı, kulaklığa gönderilen düzeyi değiştirir. Ana ses düzeyi ve ses düzeyi tuşları bu düzeyi değiştirmez (**Windows ses düzeyi eşitleme** açıkken bunun yerine kulaklığın ses düzeyini değiştirir).

{: .warning }
Uygulamanın sesini Windows Ses karıştırıcısında kapatmayın, aksi takdirde kulaklıkta da sessizlik olur.

### Ses düzeyi {#volume}

Akış sırasında Giriş ekranındaki ve bildirim alanı penceresindeki **Ses düzeyi** kaydırıcısı ses düzeyini doğrudan kulaklıkta ayarlar. Böylece ses tam çözünürlüğünü korur.

- Kaydırıcı, kulaklıkta AVRCP mutlak ses düzeyi desteği gerektirir. Bu destek yoksa kaydırıcı devre dışıdır.
- Ses düzeyi 0'dayken BlueCaster sessizlik gönderir, çünkü birçok kulaklık en düşük ses düzeyinde bile hafifçe ses çıkarır.
- Kaydırıcının üzerinde fare tekerleğini çevirerek ses düzeyini %2'lik adımlarla değiştirebilirsiniz.
- Her cihazın ses düzeyi kaydedilir ve cihaz bağlandığında geri yüklenir.
- **Ses düzeyi sınırı** (**Ses cihazları** ekranında), kulaklık ve hoparlörlerin çıkabileceği en yüksek ses düzeyini belirler. Varsayılan değer olan %100'de sınır yoktur. Ses düzeyi sınırı aşarsa BlueCaster sesi kısar. Sınırı yükseltmek ses düzeyini değiştirmez.

#### Windows ses düzeyi eşitleme {#windows-volume-sync}

**Windows ses düzeyi eşitleme** (**Ses cihazları** ekranında; varsayılan olarak açık), akış süresince bir Windows ses düzeyini kulaklığın ses düzeyine bağlar:

| Çıkış kaynağı | Eşitlenen ses düzeyi |
|:--------------|:---------------------|
| **Windows varsayılanı**, bir uygulama | Varsayılan çıkış cihazı |
| Sanal cihaz, bir ses cihazı | Seçilen cihaz |

- Kulaklığın düğmeleri, **Ses düzeyi** kaydırıcısı ve eşitlenen Windows ses düzeyi birlikte hareket eder.
- Ses yalnızca bir kez, kulaklıkta kısılır.
- Eşitlenen ses düzeyi yakalanan sesi de değiştiriyorsa ses düzeyi iki kez uygulanır. Bu durumda eşitlemeyi kapatın (bkz. [Sistem genelinde efekt uygulamaları](#effects-apps)).
- Sessize alma eşitlenmez: Çıkış cihazını sessize almak bilgisayarı sessiz tutar ve kulaklığı sessize almaz.
- Kulaklıkta ses düzeyini değiştirdiğinizde yeni düzeyi ekranda görmek için **Ses cihazında ses düzeyi değiştirildiğinde Windows ses düzeyi göstergesini göster** seçeneğini açın. BlueCaster, Windows'a ilgili ses tuşunu (sesi açma veya kısma) gönderir. Gösterge yalnızca eşitlenen cihaz Windows'un varsayılan çıkış cihazıysa görünür. Ses tuşlarına tepki veren diğer programlar da bu tuşları alır.

### Kulaklık düğmeleri {#headphone-buttons}

Akış sırasında kulaklığın çal/duraklat, sonraki, önceki ve durdur düğmeleri bilgisayardaki çalmayı denetler. BlueCaster bu düğmeleri Windows'a medya tuşları olarak iletir. Medya tuşları, Windows medya denetimlerinde gösterilen uygulamaya gider.

- Çal ve duraklat düğmelerinin ikisi de Windows Çal/Duraklat tuşu gibi çalışır.
- İleri ve geri sarma için Windows'ta medya tuşu yoktur. Sarma düğmeleri yalnızca LE Audio kulaklıklarla ve sarmayı destekleyen uygulamalarda çalışır.
- Düğmeleri kapatmak için, örneğin başka bir program da medya tuşlarına tepki veriyorsa, **Ses cihazları > Çalmayı ses cihazının düğmeleriyle denetle** ayarını kullanın.
- Düğmeler, neredeyse tüm kulaklıklarda bulunan AVRCP'yi gerektirir.

### Sistem genelinde efekt uygulamaları {#effects-apps}

Sistem genelinde çalışan bir efekt uygulaması (ekolayzer, ses iyileştirici, sanal surround uygulaması, ...) genellikle kendi sanal çıkış cihazını yükler. Kulaklığın efektleri alıp almayacağını çıkış kaynağı belirler:

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    apps["Uygulamalar"] --> own["Efekt uygulamasının<br>kendi sanal cihazı"]
    own --> fx["Efekt uygulaması"]
    fx --> out["Efekt uygulamasının<br>çıkış cihazı"]
    own -.->|"Sanal cihaz:<br>efektlerden önce"| bc["BlueCaster"]
    fx -.->|"Uygulama:<br>efektlerden sonra<br>(önerilir)"| bc
    out -.->|"Sanal cihaz:<br>efektlerden sonra"| bc
    bc --> hp["Bluetooth kulaklık"]
```

Uygulama modu olmayan Windows sürümlerinde efekt uygulamasının çıkış cihazını seçin, örneğin çıkışı olarak ayarlanan VB-CABLE.

- Uygulama modunda efekt uygulamasının çıkış cihazı yalnızca bir hedef işlevi görür. Bilgisayarı sessiz tutmak için kimsenin dinlemediği bir çıkış seçin (örneğin monitörün HDMI sesi) veya o cihazın sesini kapatın. Cihaz etkin ve bağlı olmalıdır.
- Efekt uygulamasının sanal cihazı Windows'un varsayılan çıkışıysa bu cihazın ses düzeyi efekt uygulamasının aldığı sesi de kısar. **Windows ses düzeyi eşitleme**'yi kapatın ve bunun yerine kulaklığın ses düzeyini kullanın.

#### BlueCaster'ın neden kendi sanal çıkış cihazı yok {#no-virtual-device}

Bluetooth kulaklığı Windows'ta bir çıkış cihazı olarak listelemek için çekirdek modunda çalışan bir ses sürücüsü gerekir. Böyle bir sürücüdeki bir hata Windows'un çökmesine yol açabilir. Ayrıca Windows yalnızca Microsoft'un imzaladığı sürücüleri yükler ve imzalama için bir şirket hesabı ile pahalı bir sertifika gerekir. Uygulama modu veya VB-CABLE gibi ücretsiz bir sanal cihaz aynı ihtiyacı karşılar.

## Codec karşılaştırması

| Codec | En uygun kullanım | Ödünleşim |
|:------|:------------------|:----------|
| LHDC V5 | En yüksek bit hızı ve örnekleme hızı (1000 kbps'ye, 192 kHz'e kadar) | Az sayıda cihaz; kararlı bağlantı gerekir |
| LDAC (HQ) | Birçok Sony ve Android odaklı cihazda en yüksek ses kalitesi | Daha yüksek gecikme, kararlı bağlantı gerekir |
| LDAC (ABR) | Kalite + kararlılık | Bit hızı bağlantıya göre değişir |
| aptX Adaptive | Qualcomm tabanlı cihazlarda düşük gecikme moduyla yüksek kalite | Bit hızı bağlantıya göre değişir |
| Opus | Verimli, 256 kbps'de iyi kalite | Az sayıda alıcı (Android'in A2DP Opus'u, PipeWire) |
| aptX HD | Yüksek kalite, daha geniş cihaz desteği | Sabit 529/576 kbps |
| aptX | En geniş aptX cihaz desteği | 16 bit, 352/384 kbps |
| aptX LL | Oyun, video (düşük gecikme) | Daha düşük ses kalitesi (16 bit) |
| AAC | Apple cihazları, iyi verimlilik | Orta düzey kalite |
| SSC | Samsung Galaxy Buds | Otomatik seçim bu codec'i hiçbir zaman seçmez |
| LC3 | LE Audio kulaklıklar | LE Audio destekleyen bir bağdaştırıcı gerekir |
| LC3 LL | LE Audio kulaklık setleriyle oyun (düşük gecikme) | Zayıf bağlantıda ses kesintisi olasılığı daha yüksek |
| SBC XQ | SBC'si izin veren her cihazda SBC'den çok daha iyi | Dual channel ve bitpool ≥ 29 gerekir; ~385-552 kbps |
| SBC | En yüksek uyumluluk | En düşük ses kalitesi |

## aptX ailesi ve aptX Adaptive {#aptx-compatibility}

BlueCaster üç aptX codec'ini [libopenaptx](https://github.com/pali/libopenaptx) ile kodlar. aptX Adaptive için BlueCaster, [AKS-Logic/aptx-adaptive-linux](https://github.com/AKS-Logic/aptx-adaptive-linux) kodlayıcısını kullanır (bkz. [aptX Adaptive kodlayıcısı](advanced#aptx-adaptive-encoder)).

{: .note }
**Yalnızca klasik aptX mi gerekiyor?** Windows 10, yerleşik Bluetooth yığınında klasik aptX'i zaten destekler. Bu nedenle klasik aptX için BlueCaster gerekmez.

| Codec | Vendor ID / Codec ID | RTP üst bilgisi | Durum |
|:------|:---------------------|:----------------|:------|
| aptX Adaptive | 0x000000D7 / 0x00AD | Evet | Destekleniyor (265-646 kbps, 48 / 96 kHz, 24 bit) |
| aptX HD | 0x000000D7 / 0x0024 | Evet | Destekleniyor (529/576 kbps, 24 bit giriş) |
| aptX | 0x0000004F / 0x0001 | Hayır | Destekleniyor (44,1/48 kHz'de 352/384 kbps) |
| aptX Low Latency | 0x0000000A veya 0x000000D7 / 0x0002 | Hayır | Destekleniyor (352/384 kbps) |

### aptX Adaptive {#aptx-adaptive}

{: .note }
aptX Adaptive, gerçek kulaklıklarla 48 kHz ve 96 kHz'de doğrulanmıştır ([#86](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/86)). [Raporlarınızı bekliyoruz](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/11).

- **Biçim**: 48 kHz stereo, 24 bit. Otomatik mod 48 kHz akış yapar.
- **96 kHz**: Yalnızca Yüksek kalitede ve codec'in ayarlarında seçtiğinizde (CLI'da `--rate 96000`). Ayarlar 96 kHz'i yalnızca bu hızı listeleyen kulaklıklar (aptX Adaptive R2) için sunar.
- **Kulaklıklar**: R1 alıcıları (örneğin B&W Px7 S2e) ve R2 alıcıları.
- **Ses yoksa**: Kulaklık bağlanıyor ama ses vermiyorsa codec'in ayarlarında **Kaynak zamanlamalı** seçeneğini açın (bkz. [Kaynak zamanlamalı](advanced#aptx-adaptive-source-timed)).

| Kalite (**...** / `-q`) | R1 alıcıları | R2 alıcıları | Paketler |
|:------------------------|:-------------|:-------------|:---------|
| Yüksek (`hq`) | 427 kbps | 427 kbps (96 kHz: 646 kbps) | 12 ms (96 kHz: 8 ms), 656 bayt |
| Düşük gecikme (`ll`) | 265 kbps | 270 kbps | 10 ms, 348 bayt |

**ABR**, gönderilmeyi bekleyen 3 veya daha fazla paket olduğu sürece bir düzey aşağı iner (Standard, ardından Mobile: R1 364 / 318 kbps, R2 270 / 204 kbps) ve birikme olmadan ~3 s geçtikten sonra yeniden yükselir. Düşük gecikme modunda ABR yoktur.

### aptX Adaptive'den aptX'e "geri dönüş" yoktur

Kulaklıklar her codec'i ayrı ayrı listeler. Bu nedenle aptX Adaptive, codec'in içinde klasik aptX'e geri dönemez.

- **Kulaklık klasik aptX'i de listeliyorsa**: Otomatik mod, sıralamada daha üstte olan aptX Adaptive'i seçer. Klasik aptX, siz seçtiğinizde kullanılır.
- **Kulaklık yalnızca aptX Adaptive'i listeliyorsa**: aptX seçildiğinde kulaklığın sunduğu en iyi codec'e, genellikle aptX Adaptive'in kendisine geri dönülür.

### Açıkça seçilen codec sunulmuyor {#codec-fallback}

| Yer | Davranış |
|:----|:---------|
| Uygulama (**Codec'ler**, Otomatik kapalı) | Cihazın sıralamasında kulaklığın sunduğu ilk codec ile bağlanır. Codec rozeti, bunun yerine hangi codec'in neden kullanıldığını kısa bir süre gösterir |
| CLI (`-c <codec>`) | Bir hatayla durur ("Device does not support ..."). Uygulamadaki gibi geri dönmek için `--fallback` ekleyin veya `-c auto` kullanın |

Örneğin Opus seçiliyken kulaklık aptX Adaptive, aptX, AAC ve SBC sunuyorsa BlueCaster aptX'i değil aptX Adaptive'i kullanır.

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    q{"Kulaklık seçilen codec'i<br>sunuyor mu?"}
    q -->|"Evet"| use["Bu codec ile bağlanır"]
    q -->|"Hayır"| how{"Codec nasıl seçildi?"}
    how -->|"Uygulama: kart, kulaklık<br>sunarken seçildi"| fb["Cihazın sıralamasında kulaklığın<br>sunduğu ilk codec, Otomatik gibi;<br>codec rozeti nedenini gösterir"]
    how -->|"Uygulama: kart, kulaklık<br>sunmazken seçildi"| force["Yine de istenir:<br>reddedilirse hata"]
    how -->|"CLI: -c"| cli["Hata<br>(--fallback: uygulamadaki gibi)"]
```

### Kulaklık başka bir cihaza bağlıyken codec eksik {#sep-in-use}

Kulaklık bir telefona veya başka bir bilgisayara da bağlı olduğu için bir codec eksik olabilir. Diğer cihaza akış yapan bir codec, o akış durana kadar kullanılamaz. Bazı kulaklıklar yüksek çözünürlüklü codec'leri yalnızca tek bir cihaz bağlıyken sunar. Bu durumda hata, uç noktaların başka bir cihaz tarafından kullanıldığını belirtir.

1. Kulaklığın telefon / bilgisayar ile bağlantısını kesin veya kulaklığın uygulamasında çift bağlantıyı kapatın.
2. Yeniden bağlanın.

- Yerleşik Bluetooth'u hâlâ kulaklıkla eşleştirilmiş olan bir bilgisayar da başka bir cihaz sayılır.
- WH-1000XM4 gibi Sony kulaklıklar, **Aynı anda 2 cihaza bağlan** açıkken LDAC sunmaz. Bu ayarı Sony Sound Connect uygulamasında kapatın. WH-1000XM6 gibi bazı modeller LDAC'ı çoklu bağlantıyla birlikte destekler.
- Bazı üreticilerin kulaklıkları bir codec'i ancak üreticinin uygulamasında açıldıktan sonra ya da yalnızca tek bir cihaza bağlıyken sunar. Sony, Soundcore, Nothing, EarFun, Xiaomi, Technics, Audio-Technica, Edifier, Cambridge Audio, UGREEN, Baseus, realme ve FiiO kulaklıklarda **Giriş** sayfası, cihaz kartlarının üstünde kontrol etmeniz gereken uygulamayı gösterir.
- Kulaklığın kendi uygulaması, telefondan veya bu bilgisayarın yerleşik Bluetooth'undan ayrı bir bağlantıya ihtiyaç duyar. Bu bağlantı açıkken codec değişiklikleri daha uzun sürebilir veya başarısız olabilir. [EncoDeck](works-with) bunun yerine BlueCaster'ın kendi bağlantısını kullanır.

### Örnekleme hızı

aptX, aptX HD ve aptX LL yalnızca 44,1 kHz ve 48 kHz'i destekler.

### Kulaklığınızın sunduklarını denetleme

Kulaklığa bağlanın, **Tanılama** ekranını açın ve günlük filtresine `remote` yazın:

```
capability discovery complete (LDAC=false aptX HD=false aptX LL=false aptX=true aptX Adaptive=true SBC=true SBC XQ=true AAC=true LHDC V5=false Opus=false Opus 05=false SSC=false FastStream=false)
```

- `aptX=true`: `aptX Adaptive=true` olsa bile klasik aptX kullanılabilir.
- `aptX Adaptive=true [not usable]`: Kulaklık aptX Adaptive'i, BlueCaster'ın ihtiyaç duyduğu 48 kHz stereo olmadan sunuyor.
- `remote vendor codec ... - unsupported`: BlueCaster'ın uygulamadığı bir üretici codec'i.

{: .note }
Ayarlar klasöründeki günlük dosyaları maskelenmez. Bir günlük dosyasını rapora eklemeden önce dosyayı gözden geçirin.

## Bağlantı kalitesi ve AFH {#link-quality}

**Tanılama > Akış**, BlueCaster'ın akış sırasında gönderdiklerini gösterir. Sinyal ve AFH **Radyo** sekmesinde, bilgisayarın attığı ses ise **Ses yakalama** sekmesindedir. Giriş ekranı ve bildirim alanı penceresi bu bilgileri İyi, Orta veya Zayıf olarak ya da bağlantı iyi olduğu hâlde bilgisayar sesi düşürdüyse Bilgisayar meşgul olarak özetler.

| Değer | Anlamı |
|:------|:-------|
| Gönderilmeden önce atılan paketler | Radyo bağlantısı yetişemedi |
| Yakalamada atılan ses | Bilgisayar geride kaldı |
| **Sinyal (ideale göre)** | Denetleyicinin ideal aralığına göre RSSI: 0 = iyi, negatif = çok zayıf |
| AFH | Bağlantının 79 Bluetooth kanalından kaçında frekans atlaması yaptığı |

**Tanılamayı kopyala**, Windows'un sesi BlueCaster'a ulaşmadan önce atladığı boşlukları da sayar. Orada sayılan bir ses kesintisi bağlantıdan kaynaklanmaz.

### Wi-Fi kanallarından kaçınma {#avoid-wifi}

Bluetooth yoğun kanallardan otomatik olarak kaçınır (AFH), ancak Wi-Fi'yi yalnızca hatalardan öğrenir. BlueCaster ayrıca bağdaştırıcıya hangi kanallardan kaçınacağını bildirir. Kaçınılacak kanalları **Bağdaştırıcılar > Radyo** altındaki **Wi-Fi kanallarından kaçın** ayarıyla veya CLI modunda `--afh` ile ayarlayın:

| Ayar | Kaçınılan kanallar |
|:-----|:-------------------|
| Otomatik (varsayılan) | Yalnızca bu bilgisayarın bağlı olduğu 2,4 GHz Wi-Fi kanalı; her 30 saniyede bir yeniden denetlenir. 5 GHz'de veya kablolu bağlantıda hiçbiri |
| Kapalı | Hiçbiri: Bağdaştırıcının kendi AFH'si karar verir |
| El ile, örneğin `6,11` | Bu Wi-Fi kanalları (1-14) |

- Bilgisayarın yalnızca duyduğu ağlar için Otomatik mod bağdaştırıcının kendi AFH'sine güvenir. Bir komşunun kanalından kaçınmak atlamalardan 22 MHz çıkarır ve bağlantıyı kötüleştirebilir. Böyle bir kanaldan yine de kaçınmak için El ile modunu kullanın.
- Linux'ta Otomatik seçeneği için NetworkManager gerekir. Çoğu masaüstü ortamı NetworkManager kullanır.
- En az 20 Bluetooth kanalı her zaman kullanımda kalır.
- Kanallardan kaçınmanın yardımcı olup olmayacağı ortamınıza bağlıdır. Etkisini ölçmek için [eş alıcı testini](advanced#receiver) kullanın.

## Gecikme {#latency}

Duyduğunuz ses, birkaç gecikmenin toplamı kadar bilgisayarın gerisinde kalır. En büyük pay ses cihazındadır.

| Yer | Gecikme |
|:----|:--------|
| Bilgisayar: ses altyapısı | 10 ms'lik dönem |
| Bilgisayar: kodlayıcı | 10 ms'lik turlar |
| Bilgisayar: codec çerçeveleri | AAC çerçeveleri 21 ms, LDAC paketleri yaklaşık 5 ms |
| Bilgisayar: gönderim kuyruğu | İyi bir bağlantıda neredeyse boş kalır |
| Ses cihazı | Radyo boşluklarını atlatmak için akışı arabelleğe alır; LDAC ve LHDC V5'in bit hızlarında daha fazla. Telefonla da aynıdır |

### Bildirilen gecikme ve dudak senkronizasyonu {#lip-sync}

- **Tanılama > Akış**, cihazın bildirdiği gecikmeyi **Cihaz gecikmesi (bildirilen)** olarak gösterir. Delay Reporting desteği olmayan bir cihazda kısa çizgi gösterilir.
- Android ve Windows'un kendi Bluetooth'u videoyu bu süre kadar geciktirir. BlueCaster ile uygulamalar, kulaklığın gecikmesini bilmeyen bir kabloya veya başka bir çıkış cihazına çalar. Bu nedenle video oynatıcı görüntüyü sesten önce gösterir.
- Video oynatıcıda ses gecikmesini veya ses kaydırmasını bildirilen gecikmeye ayarlayın ya da dudak senkronizasyonu doğru olana kadar farklı değerler deneyin.
- Oyunlarda bu yöntem işe yaramaz. Daha düşük bir bit hızı, bazı cihazların daha az arabelleğe almasını sağlar: LDAC Orta veya Düşük, aptX Adaptive LL, aptX LL.

### Artan gecikme {#growing-delay}

Bazı kulaklıklar zayıf bir bağlantıdan sonra yeniden bağlanana kadar fazladan gecikmeyi korur.

- BlueCaster, 100 ms içinde kulaklığa ulaşamayan sesi atar. Böylece geç kalan ses kalıcı bir gecikme yerine kısa bir ses kesintisine yol açar.
- Zayıf bir bağlantı sesin büyük bölümünü kaybederse BlueCaster, bağlantı düzelir düzelmez akışı otomatik olarak yeniden başlatır. Ses bir anlığına durur, ardından kulaklık normal gecikmesiyle çalmaya devam eder.
- Gecikme, bilgisayarla bağlantı iyiyken de artabilir; örneğin bir kulaklık diğerinden uzaktaysa. Bu gecikmeyi gidermek için **Ayarlar > Kısayollar > Ses gecikmesini sıfırla** ile ayarlanan kısayola basın.

### Gönderim kuyruğu sınırı {#send-queue-limit}

Geliştirici modu, bir paketin atılmadan önce ne kadar bekleyebileceğini değiştirebilir (bkz. [Gönderim kuyruğu sınırı](advanced#send-queue-limit)).

## Windows'tan eşleştirmeleri içe aktarma {#import-pairings}

Kurulumun cihaz adımındaki **Eşleştirmeleri Windows'tan içe aktar**, Windows'un bir bağdaştırıcı için WinUSB'ye geçirilmeden önce sakladığı eşleştirmeleri devralır. Böylece Windows ile bu bağdaştırıcı üzerinden eşleştirilmiş kulaklıklar, BlueCaster'a yeniden eşleştirme gerekmeden bağlanır.

- Düğme, Windows bağdaştırıcı üzerinden bir cihaz eşleştirdiğinde ve BlueCaster bu cihazı kaydetmediğinde görünür.
- Bu anahtarları yalnızca sistem okuyabildiği için Windows yönetici izni ister.
- İçe aktarılan kulaklıklar, Windows'un bildiği adlarla bağlanmaya hazır olarak kaydedilir. LE Audio için LE anahtarları da içe aktarılır.
- BlueCaster'ın zaten anahtarına sahip olduğu bir cihaz kendi anahtarını korur.
- Windows'un eşleştirdiği cihazlar genellikle eşleştirme modunda olmadığından tarama bu cihazları göstermez. İçe aktarma, eşleştirme modu olmadan çalışır.
- Windows'un başka bir bağdaştırıcıyla (örneğin bilgisayarın yerleşik Bluetooth'uyla) yaptığı eşleştirmeler çalışmaz, çünkü eşleştirme bağdaştırıcıya aittir.

Eşleştirme anahtarları ve cihazın sunduğu hizmetler, cihazın **Hizmetler** etiketinde bulunur (bkz. [Hizmetler ve eşleştirme anahtarları](advanced#shared-pairing)).

## LE Audio {#le-audio}

BlueCaster, LE Audio kulaklıklara ve kulak içi kulaklıklara da (LC3) akış yapabilir: kulaklık seti ses düzeyi, medya düğmeleri, bir çiftin iki kulaklığı ve oyun kulaklık setleri için düşük gecikme modu desteklenir.

{: .warning }
LE Audio, Realtek RTL8761C, Realtek RTL8922A veya MediaTek MT7922 yongalı olanlar gibi bazı bağdaştırıcılarda çalışır, ancak MediaTek MT7925'te henüz güvenilir değildir (bkz. [Doğrulanmış donanım](hardware#bluetooth-adapters)). Günlük dinleme için klasik Bluetooth sesini kullanın.

Gerekenler:

- WinUSB atanmış, **eşzamanlı kanalları (ISO) destekleyen Bluetooth 5.2 veya üstü** bir USB Bluetooth bağdaştırıcısı. ISO desteği olmayan bir bağdaştırıcı "adapter does not support LE Audio (no ISO buffers)" iletisini gösterir.
- LE Audio'yu destekleyen kulaklık veya kulak içi kulaklık. Bazılarında önce kendi uygulamalarında LE Audio'nun açılması gerekir.
- vivo kulaklıklar: BlueCaster, LE Audio'yu aramak için oyun modunu bir kez açar. LE Audio görünmezse BlueCaster oyun modunun önceki ayarını geri yükler.

Kullanımı:

1. **Ses cihazları** ekranında cihazları tarayın. LE Audio cihazlarında **LE Audio** etiketi bulunur ve bir çift kulak içi kulaklık **LE Audio seti** olarak gösterilir: Kulaklıklardan birini seçin. Klasik sesi de destekleyen kulaklıklar bir kez listelenir.
2. **Codec'ler** ekranında **LC3** (varsayılan) veya oyun kulaklık setleri için daha kısa çerçeveler kullanan **LC3 LL** seçeneğini belirleyin. Yalnızca ses cihazları ve sanal cihazlar yakalanabilir.
3. **Giriş kaynağı**, kulaklıkların mikrofonunu da bilgisayara gönderir.
4. **Ses cihazları** ekranında **Sol/sağ değiştir** kanalların yerini değiştirir. Kulak içi kulaklıklarda **Tek kulaklık**, diğer kulaklık kutusundayken tek kulaklığın ne çalacağını belirler: iki kanalın karışımı (varsayılan), sol veya sağ kanal ya da kendi tarafının kanalı.

**Codec'ler** ekranındaki cihaz başlığı, klasik sesi de destekleyen kulaklıkların nasıl bağlanacağını belirler:

- **İkisi de** (varsayılan): İlk kart, cihazın önce klasik Bluetooth ile mi yoksa LE Audio ile mi bağlanacağını belirler. Bağlantı kurulamazsa BlueCaster diğerini dener.
- **Klasik** veya **LE Audio**: Cihaz yalnızca bu yolla bağlanır. Codec'ler ekranı yalnızca bu bağlantının kartlarını gösterir.

LE Audio desteklemeyen bir bağdaştırıcıda tüm cihazlar klasik Bluetooth ile bağlanır. BlueCaster bağdaştırıcının LE Audio desteklemediğini zaten biliyorsa, cihazlar önce LE Audio'yu denemeden hemen klasik Bluetooth ile bağlanır.

Komut satırı için bkz. [LE Audio seçenekleri](advanced#le-audio-cli).

## Güncelleştirmeler {#updates}

BlueCaster, yeni sürümleri en fazla günde bir kez GitHub Releases'ta denetler (**Ayarlar > Güncelleştirmeler > Başlangıçta güncelleştirmeleri denetle**). **Güncelleştirme denetimine ön sürümleri dahil et** beta sürümlerini de sunar.

- **Daha sonra**, güncelleştirmeyi bir sonraki sürüm çıkana kadar Ayarlar'da tutar.
- **Şimdi güncelleştir** imzalı güncelleştirmeyi indirir. Bir ses cihazı bağlıysa BlueCaster cihazın bağlantısı kesilene kadar bekler. BlueCaster ardından yeni sürümü yükler ve otomatik olarak yeniden başlar.
- Taşınabilir kopyada bunun yerine **İndirme sayfasını aç** bulunur.
- Linux ve macOS'ta BlueCaster yeni sürümleri bildirir ancak yükleyemez.

## Sorun giderme

Kesilen veya takılan ses, başarısız olan bağlantı ya da beklenenden düşük bit hızı için bkz. **[Ses kesintileri ve bağlantı sorunları](wireless)**.

### Pencere çekirdeğin çalışmadığını bildiriyor

| İleti | Çözüm |
|:--|:--|
| "BlueCaster başlatılamadı" | Çekirdek eksik veya başlatılamadı. BlueCaster'ı yeniden yükleyin veya taşınabilir zip dosyasını yeniden ayıklayın |
| "Sürüm uyuşmazlığı" | Pencere ve çekirdek farklı sürümlerden. En son sürümü yükleyin |

### Sürücü atanamıyor veya geri yüklenemiyor

- "Yönetici istemi reddedildi": Düğmeye yeniden tıklayın ve isteme izin verin.
- "Sürücü değiştirilemedi": Ayrıntılar için **Tanılama > Günlük**'e bakın.
- "Bu bağdaştırıcıyı Windows'a geri vermek için diğer programın sürücü paketini kaldırın": Bağdaştırıcı Zadig ile kurulmuştur ve Windows yeniden Zadig'in sürücüsünü seçmiştir. **Bağdaştırıcılar** ekranında, bağdaştırıcının kartındaki **Sürücü paketini kaldır**'a tıklayın.
- "Sürücü geri yüklendi, ancak Windows aynı anda yalnızca bir Bluetooth bağdaştırıcısı kullanabilir": Windows'ta başka bir Bluetooth bağdaştırıcısı kullanımda. Bunun yerine bu bağdaştırıcıyı kullanmak için:
  1. Diğer bağdaştırıcıyı Aygıt Yöneticisi'nde devre dışı bırakın.
  2. Bu bağdaştırıcıyı çıkarıp yeniden takın.
- Bağdaştırıcı kendi sürücüsüne döndükten sonra bir cihaz Windows'ta bağlanmıyor: Cihazı Windows ayarlarından kaldırın ve yeniden eşleştirin.

### Bluetooth bağdaştırıcısı yanıt vermiyor {#adapter-no-answer}

Bağdaştırıcı ikinci denemeden sonra da yanıt vermezse BlueCaster "Bluetooth bağdaştırıcısı yanıt vermiyor" iletisini gösterir.

1. Bağdaştırıcıyı çıkarıp yeniden takın.
2. Yeniden deneyin veya **Bluetooth'u yeniden başlat**'a tıklayın. BlueCaster'ı yeniden başlatmanız gerekmez.

### Windows Bluetooth bağdaştırıcısını okuyamıyor {#adapter-hung}

BlueCaster, bağdaştırıcı meşgulken beklenmedik şekilde durursa bağdaştırıcının yongası yanıt vermez hâle gelebilir. Bu durumda Aygıt Yöneticisi'nde "Bilinmeyen USB Aygıtı (Aygıt Tanımlayıcısı İsteği Başarısız Oldu)" listelenir ve BlueCaster "Windows Bluetooth bağdaştırıcısını okuyamıyor" iletisini gösterir. Yonga yalnızca gücü kesildiğinde düzelir:

- USB bağdaştırıcı: Bağdaştırıcıyı çıkarıp yeniden takın.
- Yerleşik bağdaştırıcı: **Shift** tuşunu basılı tutarak **Kapat**'ı seçin, ardından bilgisayarı yeniden açın. Yeniden başlatma yongaya giden gücü kesmez.

### Güncelleştirmeden sonra eşleştirme sorunları

Kulaklığı eski bir BlueCaster derlemesiyle eşleştirdiyseniz ve kulaklık artık bağlanmıyorsa:

1. Kulaklıktaki BlueCaster eşleştirmesini kaldırın (kulaklığın kılavuzuna bakın).
2. Yeniden eşleştirin.

### Bağlantı zaman aşımları {#connection-timeouts}

- Bir bağlantı denemesi zaman aşımına uğrarsa BlueCaster'ı yeniden başlatmadan yeniden deneyebilirsiniz.
- Kulaklığın açık, kapsama alanında ve başka bir cihaza bağlı olmadığından emin olun.

#### Otomatik yeniden denemeler {#connection-retries}

BlueCaster başarısız bir bağlantıyı en fazla 3 kez yeniden dener. Kulaklık eşleştirmeyi artık tanımıyorsa BlueCaster yeniden eşleştirir. Bu durumda hata ne olduğunu belirtir:

| İleti | Anlamı |
|:--|:--|
| Cihaz yanıt vermedi | Kapalı, kapsama alanı dışında veya bağlanılamaz durumda (yeni bir cihaz: eşleştirme modu) |
| Bağlantı hemen koptu | Radyo koşulları: Yeniden deneyin veya bağdaştırıcının / cihazın yerini değiştirin |
| Cihaz bağlantıyı sonlandırdı | Cihaz şu anda bağlantı kabul etmiyor: kapanıyor, şarj oluyor veya başka bir cihaza bağlı |
| Kimlik doğrulama başarısız oldu, yeniden eşleştirmeden sonra da | Cihazı eşleştirme moduna alın veya cihazın eşleştirme listesi kaydını kaldırın ve yeniden deneyin |

#### İlk bağlantı {#first-connection}

İlk bağlantı için eşleştirme modu gerekir. Bağlantı yine de başarısız olursa kulaklık hâlâ bir telefona veya başka bir bilgisayara, belki LE Audio üzerinden bağlı olabilir:

1. Kulaklığın o cihazla bağlantısını kesin.
2. Kulaklığın uygulamasında böyle bir seçenek varsa LE Audio'yu kapatın.
3. Kulaklığı eşleştirme moduna alın ve yeniden bağlanın.

Günlükte `signaling connection failed (0x66)`, kulaklığın önceki bir eşleştirmenin (örneğin Windows Bluetooth'u ile yapılan) anahtarını sakladığı anlamına gelir. `(0x67)`, kulaklığın başka bir cihazla meşgul olduğu anlamına gelir.

#### Yeniden bağlanma {#reconnecting}

- BlueCaster kopan bir bağlantıyı ve bilgisayar uykudan uyandıktan sonra bağlantıyı otomatik olarak yeniden kurar.
- Kulaklık menzil dışına çıkarsa BlueCaster yaklaşık 9 dakika boyunca denemeye devam eder. Bundan sonra kulaklık, bilgisayara kendisi bağlandığında yeniden bağlanır.
- Windows'ta oturum açtığınızda BlueCaster, bilgisayar kapatılırken veya yeniden başlatılırken bağlı olan kulaklığa yeniden bağlanır. **Bağlantıyı kes** veya **Çıkış** seçtiyseniz yeniden bağlanmaz.
- BlueCaster'ın her açılışta son kullanılan kulaklığa bağlanmasını istiyorsanız **Ses cihazları > Başlangıçta son kullanılan cihaza bağlan** ayarını açın. Bu ayar **Bağlantıyı kes** veya **Çıkış** sonrasında da geçerlidir.
- Hiçbir şey çalmıyorken açtığınız kayıtlı kulaklıklar otomatik olarak bağlanır. LE Audio kulaklıklar da bilgisayara bağlanmak istedikleri anda bağlanır. Telefonla kullanılmakta olan kulaklıklar telefonda kalır.
- Kulaklığı kapatıp açarak bilgisayar ile telefon arasında geçiş yapıyorsanız **Ses cihazları > Otomatik olarak yeniden bağlan** ayarını kapatın. BlueCaster bu durumda kopan bir bağlantıdan sonra bağdaştırıcıyı serbest bırakır. Giriş ekranındaki **Bağlan** ile yeniden bağlanın.
- BlueCaster'ın belirli bir cihaza otomatik olarak bağlanmasını istemiyorsanız **Ses cihazları** ekranında o cihazın **Otomatik olarak bağlan** ayarını kapatın. BlueCaster bu cihaza başlangıçta, uykudan sonra, bağlantı koptuğunda veya cihazı açtığınızda bağlanmaz; yalnızca **Bağlan** düğmesine tıkladığınızda bağlanır. Diğer cihazlarınız otomatik olarak bağlanmaya devam eder.
