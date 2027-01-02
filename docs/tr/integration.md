---
title: Entegrasyon (IPC)
layout: default
parent: Ana sayfa
nav_order: 2.7
---

# Entegrasyon (IPC)
{: .no_toc }

Üçüncü taraf bir araç, BlueCaster çekirdeğiyle iletişim kurarak şunları yapabilir:

- akış durumunu göstermek
- profilleri başlatmak ve durdurmak
- ses düzeyini ayarlamak
- BlueCaster'ın Bluetooth bağlantısı üzerinden kulaklığın kendi hizmetlerine erişmek

Bunu yapan araçlar [Uyumlu araçlar](works-with) sayfasında listelenir.

{: .warning }
> Protokol sürümler arasında hâlâ değişebilir. Protokolün esas kaynağı [`crates/platform/ipc/src/protocol.rs`](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/crates/platform/ipc/src/protocol.rs) dosyası ve bu dosyadan oluşturulan, [`crates/platform/ipc/bindings`](https://github.com/SeiyaFunaokaJP/BlueCaster/tree/main/crates/platform/ipc/bindings) içindeki TypeScript türleridir.

## İçindekiler
{: .no_toc .text-delta }

1. TOC
{:toc}

## Bağlanma {#connecting}

Çekirdek (`bluecaster-core.exe`), BlueCaster çalıştığı sürece pencere açık olsun ya da olmasın çalışır. Windows'ta çekirdek, hangi kullanıcı adına çalışıyorsa o kullanıcıya ait bir adlandırılmış kanalı dinler. Linux ve macOS'ta ise bir [Unix etki alanı yuvasını](#socket) dinler.

Kanalın adı şöyledir:

```
\\.\pipe\bluecaster-<user SID>
```

- `<user SID>`, oturum açmış kullanıcının SID dizesidir (`S-1-5-21-...`). Bu dizeyi örneğin `whoami /user` komutuyla alabilirsiniz.
- Her kullanıcının kendi çekirdeği ve kanalı vardır. Kanalın DACL'si yalnızca o kullanıcıya izin verir ve uzak istemcileri reddeder.
- Kanal bayt modunda çalışır.
- Aynı anda birden çok istemci bağlanabilir (BlueCaster penceresi de bu istemcilerden biridir).
- Çekirdeğin çalışıp çalışmadığını anlamak için çekirdeğin mutex'ine değil, kanala bakın. Kanal yoksa çekirdek çalışmıyordur.
- `BLUECASTER_INSTANCE=<name>` ile başlatılan geliştirme derlemeleri bunun yerine `\\.\pipe\bluecaster-<SID>-<name>` kanalını dinler. Böylece yüklü sürümle aynı anda çalışabilirler.

{: .note }
2.0.x sürümleri dahil olmak üzere önceki sürümlerde kanalın adı `\\.\pipe\a2dpwb-<user SID>` idi. BlueCaster 3.0.0 **her iki** adla da bağlantı kabul eder ve eski adı 3.0.0'dan sonra en az 6 ay daha korur. İstemciler önce `bluecaster-<user SID>` adını denemeli, başarısız olursa eski ada geçmelidir. Protokol sürümü 1 olarak kalır.

### Linux ve macOS'taki yuva {#socket}

Linux ve macOS desteği deneyseldir. Çekirdeği `bluecaster-core` ile başlatın ve `bluecaster-core --quit` ile durdurun. Çekirdek, akış türünde bir Unix etki alanı yuvasını dinler:

| Sistem | Yol |
|:-------|:-----|
| Linux | `$XDG_RUNTIME_DIR/bluecaster/core.sock` |
| `XDG_RUNTIME_DIR` ayarlanmamış Linux | `<settings folder>/run/core.sock` |
| macOS | `<settings folder>/run/core.sock` |

- `<settings folder>` ayarlar klasörüdür: Linux'ta `~/.config/bluecaster` (veya `$XDG_CONFIG_HOME/bluecaster`), macOS'ta `~/Library/Application Support/BlueCaster`. `BLUECASTER_CONFIG_DIR` ikisini de geçersiz kılar.
- Çerçeveler, el sıkışma ve istekler Windows'takiyle aynıdır. Yalnızca Windows'ta bulunan özelliklere yönelik istekler hata döndürür.
- Yalnızca aynı kullanıcı olarak çalışan programlar bağlanabilir. Klasörün izin modu `0700`, yuvanınki `0600`'dır. Çekirdek ayrıca her istemcinin kullanıcı kimliğini denetler.
- Çekirdeğin çalışıp çalışmadığını anlamak için yuvaya bağlanın. Çöken bir çekirdek yuva dosyasını geride bırakabilir. Bu nedenle dosyanın var olması tek başına çekirdeğin çalıştığı anlamına gelmez.
- `BLUECASTER_INSTANCE=<name>` ile başlatılan bir çekirdek, aynı klasördeki `core-<name>.sock` yuvasını dinler.

### Hizmet kanalı {#the-service-pipe}

BlueCaster hizmeti, Bluetooth klavye ve farelerin oturum açma ekranında çalışmasını sağlayan bir geliştirici modu prototipidir. Hizmetin yüklü olduğu bir bilgisayarda çekirdek, Windows hizmeti olarak çalışır. Bu durumda kullanıcıya özel kanal oluşturulmaz. Çekirdek bunun yerine tüm kullanıcılar için tek bir kanal sunar:

```
\\.\pipe\bluecaster-service
```

#### Kanalı bulma ve açma {#finding-and-opening-the-pipe}

- Önce `bluecaster-<user SID>` kanalını, ardından `bluecaster-service` kanalını deneyin.
- Hizmet, eski adla bir kanal sunmaz.
- Çerçeveler, el sıkışma ve istekler iki kanalda da aynıdır.
- Kanalı yalnızca `GENERIC_READ | FILE_WRITE_DATA` ile açın. Kanalın modunu değiştirmek için `FILE_WRITE_ATTRIBUTES` ekleyin.

{: .warning }
Hizmet kanalı, `GENERIC_WRITE` isteyen istemcileri reddeder. Bu erişim hakkı, kanalın başka bir örneğini oluşturmayı (`FILE_CREATE_PIPE_INSTANCE`) da kapsar. Python'daki `open(..., "r+b")` çağrısı `GENERIC_WRITE` istediğinden bunun yerine `CreateFileW` kullanın (örneğin `ctypes` aracılığıyla).

#### Sunucuyu doğrulama {#checking-the-server}

Sunucunun gerçekten BlueCaster olduğunu doğrulamak için kanalın sunucu işlem kimliğini (`GetNamedPipeServerProcessId`), `BlueCaster` hizmetinin işlem kimliğiyle (`QueryServiceStatusEx`) karşılaştırın. Hizmet durdurulmuşken başka bir program aynı adla kanal oluşturabilir.

#### Farklı davranan istekler {#requests-that-behave-differently}

| Hata | Ne zaman | Ne yapmalı |
|:--|:--|:--|
| `ipc.needs_admin` | Geliştirici modu, bağdaştırıcı sürücüleri veya klavye ve fare ekleme gibi bilgisayarın tamamını etkileyen istekler. Araçlar yönetici onayı veremez | Kullanıcıdan değişikliği BlueCaster penceresinde yapmasını isteyin. Pencere, onayı Windows'tan ister |
| `ipc.not_in_service` | Çekirdek hizmet olarak çalışırken bazı istekler. `app.quit` bunlardan biridir, çünkü hizmetin klavye ve fareler için çalışmaya devam etmesi gerekir | Bunun yerine `app.close` kullanın. `app.close` akışı durdurur, BlueCaster penceresini ve bildirim alanı simgesini kapatır |

### Çerçeveler {#frames}

Her iki yöndeki her ileti tek bir çerçevedir:

1. JSON'un uzunluğu, **u32 little-endian** olarak
2. JSON'un kendisi (UTF-8)

4 MiB'tan büyük çerçeveler reddedilir.

### El sıkışma {#handshake}

1. İstemci, bağlandıktan sonraki 5 saniye içinde `hello` gönderir:
   ```json
   {"type": "hello", "protocol": 1, "client": "mytool/1.2.0"}
   ```
   `client`, seçtiğiniz herhangi bir ad ve sürümdür. Bu ad çekirdeğin günlüğünde görünür.
2. Çekirdek `welcome` ile yanıt verir ya da `reject` ile yanıt verip kanalı kapatır (protokol sürümü yanlışsa veya hello gelmediyse):
   ```json
   {"type": "welcome", "protocol": 1, "server": "bluecaster-core/3.1.9", "features": ["rfcomm", "media_button", "tool_controls", ...]}
   {"type": "reject", "reason": "protocol 2 not supported (core speaks 1)"}
   ```
3. Çekirdek hazır olduğunda, durumunun tamamını içeren bir `snapshot` ve ardından `event` iletileri gönderir. Çekirdek yeni başlatıldıysa bu birkaç saniye sürebilir. İstek göndermeden önce `snapshot` iletisini bekleyin.

Protokol sürümü tam olarak eşleşmelidir. Geriye dönük uyumlu eklemeler ise `features` içinde duyurulur (bkz. [Uyumluluk](#compatibility)).

```mermaid
sequenceDiagram
    participant C as İstemci
    participant B as bluecaster-core
    C->>B: hello (protocol 1)
    alt protokol eşleşiyor
        B-->>C: welcome (features)
        B-->>C: snapshot (tüm durum, rev)
        loop Bağlı kaldıkça, herhangi bir sırada
            B-->>C: event (rev + 1)
            C->>B: request (id)
            B-->>C: response (aynı id)
        end
        B-->>C: bye (çekirdek kapanıyor)
    else yanlış protokol veya 5 sn içinde hello yok
        B-->>C: reject, kanal kapatıldı
    end
```

## Durum ve olaylar {#state-and-events}

```json
{"type": "snapshot", "rev": 41, "state": {"adapter": {...}, "devices": [...], "stream": {...}, "profiles": [...], "active_profile": "WH-1000XM5", "settings": {...}, ...}}
{"type": "event", "rev": 42, "event": {"kind": "stream", "value": {"state": "streaming", "profile": "WH-1000XM5", "info": {"codec": "ldac", "bitrate_kbps": 990, ...}, "volume": 80, ...}}}
```

İstemcinin kendine ait bir durum tutması gerekmez. İstemci son anlık görüntüyü saklar ve her olayı bu görüntüye uygular. Her durum olayı, anlık görüntünün **bir bölümünü tamamen değiştirir**:

| Olay `kind` | Değiştirdiği |
|:--|:--|
| `adapter` | `adapter` |
| `devices` | `devices` |
| `scanning`, `le_scanning` | `scanning`, `le_scanning` |
| `stream` | `stream` (durum, ileti, profil, codec bilgisi, ses düzeyi, pil) |
| `profiles` | `profiles` ve `active_profile` |
| `settings` | `settings` |
| `update` | `update` |
| `capture` | `capture` |
| `hid_check` | `hid_checks` ve `hid_rolled_back` |
| `v1_running`, `verbose`, `crashes`, `works_report`, `hotkeys_failed`, `tray`, `tray_menu`, `audio_endpoints`, `outputs`, `outputs_channel`, `sink`, `le_sink`, `pc_link`, `gaia`, `rate_test`, `hid_devices`, `hid_candidates`, `hid_passkey`, `hid_health` | aynı adlı alan |

- `stream.state`, şu değerlerden biridir: `idle`, `connecting`, `streaming`, `reconnecting`, `error`.
- `stream.message`, nedeni bir [ileti anahtarı](#errors-and-messages) olarak bildirir.
- Her istemci, durum olaylarını abone olmadan alır.
- Olay yalnızca bir şey değiştiğinde gönderilir. Bu nedenle bağlantı uzun süre sessiz kalabilir.

### Etkin bağdaştırıcı {#the-active-adapter}

`adapter.active`, BlueCaster'ın kullandığı USB bağdaştırıcısıdır. Hiçbir bağdaştırıcı açık değilken bu alan `null` olur: ilk taramadan veya bağlantıdan önce ve Bluetooth yeniden başlatılırken.

```json
"active": {"display_name": "RTL8761BU (0x2357:0x0604)", "windows_name": "TP-Link UB500 Adapter", "vid": 9047, "pid": 1540, "vendor": "Realtek", "chip": "RTL8761BU", "bt_version": "5.1"}
```

- `vid` ve `pid` sayıdır.
- `windows_name`, `chip` ve `bt_version` alanları `null` olabilir.
- `chip` yalnızca Realtek bağdaştırıcıları için bilinir.

### Codec kataloğu {#codec-catalogue}

`codec_catalogue`, çekirdeğin codec'lerini listeler. BlueCaster'daki her codec kartı için bir girdi vardır. Çekirdek çalışırken liste değişmez, bu yüzden bunun için bir olay yoktur. Eski çekirdekler bu alanı göndermez.

```json
{"id": "lhdcv5", "codec": "lhdcv5", "name": "LHDC V5", "built_in": true, "developer": false, "auto": true, "qualities": [{"id": "hq", "kbps": "1000", ...}, ...], "abr": true, "rates": [0, 44100, 48000, 96000, 192000], "depths": [0, 16, 24], "options": [{"key": "lhdcv5_low_latency", "kind": "bool"}], ...}
```

- `id`, kartın bir profildeki `codec_settings` ve `codec_order` alanlarında kullanılan anahtarıdır.
- `codec`, bir profilin `codec` alanında kullanılacak değerdir. Yalnızca aptX Adaptive'in düşük gecikme modu olan `aptxadll` için `id` değerinden farklıdır (`codec` değeri `aptxad`, profildeki `quality` değeri `ll` olur).
- Bu derlemenin aktaramadığı codec'lerde `built_in` değeri `false` olur. `developer`, geliştirici modu gerektiren codec'leri belirtir.
- `rates` ve `depths` içinde `0`, Otomatik anlamına gelir.
- `options`, codec'in kendi ayarlarını listeler. Bu anahtarlar profilde ve `codec_settings` girdilerinde kullanılır.

### Revizyonlar {#revisions}

- Her durum olayı bir sonraki revizyon numarasını (`rev` + 1) taşır.
- Numaralarda boşluk varsa bir olay kaybolmuştur: yeni bir anlık görüntü almak için `state.snapshot` gönderin.
- İstemci çok yavaş okursa çekirdek, istenmeden de istemciye yeni bir `snapshot` gönderir.
- Durumla ilgili olmayan olaylar (`link`, `log`, `receiver`, `rfcomm_data`, `rfcomm_closed`, `gatt_notification`, `gatt_closed`, `media_button`, `notification`, `ui_close`) geçerli revizyonu taşır ve revizyonu artırmaz.

Çekirdek kapanırken `bye` olayını gönderir ve kanalı kapatır.

`ui_close`, çekirdek hizmet olarak çalışmaya devam ederken BlueCaster penceresinin kapanmasını ister. Araçlar bu olayı yok sayabilir.

`notification`, BlueCaster penceresinin macOS bildirimi olarak gösterdiği bir ileti taşır. Araçlar bu olayı yok sayabilir.

## İstekler {#requests}

```json
{"type": "request", "id": 7, "method": "stream.start", "params": {"profile": "WH-1000XM5"}}
{"type": "response", "id": 7, "result": null, "error": null}
```

- `id`, istemcinin seçtiği herhangi bir sayıdır. Yanıt aynı `id` değerini geri döndürür.
- İstekler eş zamanlı yürütülür. Bu nedenle yanıtlar farklı sırada gelebilir.
- Parametresiz yöntemlerde `params` gönderilmez.
- Durumu değiştiren bir isteğe, değişiklik tamamlandığında yanıt verilir. Değişiklik ayrıca olay olarak da gelir.
- İstemciler durumu yanıta göre değil, olaylara göre göstermelidir.

### Hatalar ve iletiler {#errors-and-messages}

```json
{"type": "response", "id": 8, "result": null, "error": {"code": "rfcomm.not_connected", "message": {"key": "ipc.error.rfcomm_not_connected", "args": []}}}
```

- `code` programlar içindir (`adapter.driver_missing`, `app.streaming`, ...).
- `message`, BlueCaster'ın dil dosyalarındaki ([`app/lang`](https://github.com/SeiyaFunaokaJP/BlueCaster/tree/main/app/lang)) bir çeviri anahtarıdır ve anlık görüntüdeki durum metinleri gibi printf tarzı bağımsız değişkenler içerir.
- Araç, anahtarı bu dosyalarda arayabilir veya kod için kendi metnini gösterebilir.

### Yöntemler {#methods}

Araçlar için yöntemler:

| Yöntem | Parametreler | Sonuç |
|:--|:--|:--|
| `state.snapshot` | -- | `Snapshot` |
| `stream.start` | `profile` | `null`; önce çalışan akışı durdurur |
| `stream.stop` | -- | `null` |
| `stream.set_volume` | `volume` (AVRCP mutlak ses düzeyi 0-127) | `null` |
| `stream.volume_step` | `delta` (-127 ile 127 arası) | yeni ses düzeyi; bkz. [Hızlı denetimler](#quick-controls) |
| `profile.set_active` | `name` | `null` |
| `profile.set_headset_mic` | `name` (isteğe bağlı), `mode` (`off`, `auto`, `on`) | `null`; bkz. [Hızlı denetimler](#quick-controls) |
| `profile.set_mic_muted` | `name` (isteğe bağlı), `muted` (bool) | `null`; bkz. [Hızlı denetimler](#quick-controls) |
| `profile.set_media_eq` | `name` (isteğe bağlı), `enabled` (bool) | `null`; bkz. [Hızlı denetimler](#quick-controls) |
| `device.scan` | `seconds` (3-600) | `Device[]`, ayrıca `devices` olayı olarak |
| `device.scan_stop` | -- | `null`; çalışan `device.scan` ardından sonuç döndürür |
| `audio.devices` | -- | `AudioDevice[]` (yakalama kaynakları) |
| `diag.subscribe` | `logs` (düzey veya `null`), `link` (bool), `receiver` (bool, isteğe bağlı) | `null`; bu bağlantı için `log` / `link` / `receiver` olaylarını başlatır veya durdurur |
| `diag.info` | `{"mask": bool}` (isteğe bağlı) | `DiagInfo` ("Tanılamayı kopyala" metni) |
| `rfcomm.open`, `rfcomm.send`, `rfcomm.close` | bkz. [RFCOMM geçişi](#rfcomm-passthrough) | |
| `gatt.devices`, `gatt.open`, `gatt.read`, `gatt.write`, `gatt.subscribe`, `gatt.close` | bkz. [GATT geçişi](#gatt-passthrough) | |

{: .note }
Her `diag.subscribe` çağrısında hem `logs` hem de `link` gönderin. Her çağrı iki değeri de ayarlar. Bu nedenle `logs` gönderilmezse günlük olayları kapanır.

Tek bir ayarı değiştirmek için `profile.save` veya `settings.set` yerine [hızlı denetimleri](#quick-controls) kullanın.

#### Dikkatli kullanılmalı {#use-with-care}

BlueCaster penceresi bu yöntemleri kullanır. Araçlar bu yöntemleri yalnızca dikkatle kullanmalıdır:

- `profile.save` / `profile.delete`
- `settings.set`: **tüm** ayarları değiştirir. Değişikliğinizi en son alınan `settings` ile birlikte gönderin, hiçbir zaman eksik bir nesne göndermeyin.
- `device.forget` / `device.rename`
- `adapter.*`:
  - `adapter.assign_winusb`, `adapter.assign`, `adapter.restore_driver` ve `adapter.repair` bir UAC istemi gösterir.
  - Geliştirici modunun yonga araçları olan `adapter.probe` ve `adapter.run_script`, Bluetooth yığınını durdurur.
- `app.quit`

#### Yalnızca pencere için yöntemler {#window-only-methods}

Yukarıda listelenmeyen tüm yöntemler pencerenin kendi ekranlarına hizmet eder ve haber verilmeden değişebilir. Örnekler:

- diğer `stream.*` ve `settings.*` yöntemleri
- diğer `device.*` yöntemleri (`device.import_windows_pairings` bir UAC istemi gösterir)
- diğer `audio.*`, `diag.*` ve `app.*` yöntemleri
- `auracast.*`, `outputs.*`, `measure.*`, `hid.*` ve `receiver.*`

Parametreleri ve sonuçlarıyla birlikte tam liste, `protocol.rs` içindeki `Method` numaralandırmasıdır.

## RFCOMM geçişi {#rfcomm-passthrough}

`welcome.features` içinde `"rfcomm"` olduğunda kullanılabilir (2.0.2-beta.10 ve sonrası). Geçiş sayesinde araçlar, BlueCaster'ın mevcut bağlantısı üzerinden kulaklığın kendi RFCOMM hizmetlerine erişebilir (üretici denetim uygulamalarının kullandığı pil, gürültü denetimi, ekolayzer gibi hizmetler). BlueCaster üzerinden bağlanan kulaklıkları Windows'un kendisi görmez.

```mermaid
sequenceDiagram
    participant C as İstemci
    participant B as bluecaster-core
    participant H as Kulaklık
    C->>B: rfcomm.open (address, uuid)
    B->>H: RFCOMM kanalını aç
    B-->>C: channel_id, mtu
    loop Kanal açık olduğu sürece
        C->>B: rfcomm.send (channel_id, data)
        B->>H: Veri, çerçeve başına en çok mtu
        H-->>B: Veri
        B-->>C: rfcomm_data (channel_id, data)
    end
    C->>B: rfcomm.close (channel_id)
```

### Kanal açma {#opening-a-channel}

`rfcomm.open {address, uuid}` → `{channel_id, mtu}`

- `address`, akışın gönderildiği cihaz olmalıdır. Çekirdek bunun için hiçbir zaman bağlanmaz veya eşleştirme yapmaz (`rfcomm.not_connected`).
- `uuid`, tam 128 bit UUID veya Bluetooth temel UUID'sine dayanan 16 bit `"xxxx"` değeridir.
- Yanıt, istek başka açma isteklerinin arkasında sırada beklese bile 20 sn içinde gelir. Bu nedenle en az 25 sn bekleyin.
- Hatalar: `rfcomm.not_connected`, `rfcomm.service_not_found`, `rfcomm.service_reserved`, `rfcomm.open_failed`, `rfcomm.busy`.
- Kulaklık seti ve eller serbest hizmetleri (`1108`, `1112`, `111E`, `111F`), UUID biçimi ne olursa olsun `rfcomm.service_reserved` hatasıyla reddedilir. BlueCaster bu hizmetleri kulaklık seti mikrofonu için kullanır.
- Geçiş için Classic (A2DP) bağlantısı gerekir. LE Audio üzerinden bağlanan bir cihaz için `rfcomm.open` her zaman `rfcomm.not_connected` döndürür. Bu cihazlar için [GATT geçişini](#gatt-passthrough) kullanın.
- Birçok kulaklık, denetim hizmetinde yalnızca bir istemci kabul eder. Bir istemci kulaklığa kanal açtığı anda BlueCaster kendi denetim kanalını kapatır. İstemcinin çekirdekle bağlantısı sona erdiğinde BlueCaster bu kanalı yeniden açar.
- İstemci kulaklığı denetlediği sürece BlueCaster, kulaklığın istemciye bildirdiği gürültü denetimi, ekolayzer ve çoklu bağlantı ayarlarını gösterir. Kullanıcılar bu ayarları BlueCaster'da değiştiremez.

### Gönderme ve alma {#sending-and-receiving}

`rfcomm.send {channel_id, data}` → `null`

- `data`, base64 biçimindedir (standart, dolgulu) ve istek başına en fazla 64 KiB olabilir.
- Çekirdek, verileri istek sırasıyla ve en fazla `mtu` boyutundaki çerçevelerle gönderir.
- Hatalar: `rfcomm.no_channel`, `rfcomm.busy` (kuyruk dolu, gönderilmedi), `rfcomm.timeout` (gönderilip gönderilmediği bilinmiyor: isteği yinelemeyin, kanalı yeniden açın).
- Alınan veriler `rfcomm_data` olayları `{channel_id, data}` olarak yalnızca kanalı açan bağlantıya gelir.

{: .warning }
Büyük miktarda veriyi, örneğin üretici yazılımı güncelleştirmesi sırasında, yavaş gönderin. Kanal, radyo bağlantısını sesle paylaşır ve hızlı toplu yazmalar ses kesintilerine neden olabilir.

### Kanalı kapatma {#closing-a-channel}

`rfcomm.close {channel_id}` → `null`. Yanıt, kapatmadan önce gönderilen veriler iletildikten sonra gelir. Ardından `rfcomm_closed` olayı gelmez.

RFCOMM kanalı, adlandırılmış kanal bağlantısı sona erdiğinde de kapanır. Çekirdek kanalı bir `rfcomm_closed` olayıyla `{channel_id, reason}` da kapatabilir:

| `reason` | Anlamı |
|:--|:--|
| `remote` | Cihaz kanalı kapattı veya bağlantı koptu |
| `disconnected` | A2DP bağlantısı sona erdi |
| `stopped` | Bluetooth yığını durdu |
| `overflow` | İstemci, alınan verilerin 1 MiB'tan fazlasını okumadan bıraktı |

## GATT geçişi {#gatt-passthrough}

`welcome.features` içinde `"gatt"` olduğunda kullanılabilir. RFCOMM geçişi Classic cihazlar için ne yapıyorsa GATT geçişi de LE cihazlar için aynısını yapar. Araçlar, BlueCaster'ın mevcut LE bağlantısı üzerinden kulaklığın kendi GATT hizmetlerine erişebilir (örneğin Qualcomm GAIA, `00001100-d102-11e1-9b23-00025b00a5a5`).

Yalnızca üretici hizmetlerine erişilebilir: 128 bit UUID'ler ve `FD00`-`FFFF` aralığındaki üye UUID'leri (örneğin Fast Pair, `FE2C`). Standart Bluetooth SIG hizmetleri (LE Audio, pil ve cihaz bilgisi gibi, `FD00` altındaki 16 bit UUID'ler) ve işitme cihazı hizmeti (`FDF0`) BlueCaster'a ayrılmıştır. `gatt.open` bu hizmetleri `gatt.service_reserved` hatasıyla reddeder. BlueCaster'ın kendi araçlarından birinin (örneğin Geliştirici > Araçlar > GAIA) o anda kullandığı bir üretici hizmeti de aynı şekilde reddedilir.

UUID'ler `rfcomm.open` ile aynı biçimlerde yazılır. Çekirdek, yanıtlarında küçük harfli tam 128 bit UUID kullanır.

### Cihazı ve hizmetlerini bulma {#finding-the-device-and-its-services}

`gatt.devices` → `GattDevice[]`: BlueCaster'a bağlı LE cihazları, her biri `{address, name, services}` biçiminde. `services`, `gatt.open` ile açılabilen hizmetleri ve her hizmetin özelliklerini (characteristic) `{uuid, properties}` olarak listeler. `properties` şu değerleri içerebilir: `read`, `write`, `write_without_response`, `notify`, `indicate`.

LE Audio üzerinden bağlanan kulak içi kulaklıklar, her kulaklık için bir tane olmak üzere iki cihazdır. Bir üretici hizmeti bunlardan yalnızca birinde veya ikisinde de bulunabilir.

### Oturum açma {#opening-a-session}

`gatt.open {address, service}` → `{session_id, characteristics}`

- `address`, BlueCaster'a bağlı bir LE cihazı olmalıdır (`gatt.devices`). Çekirdek bunun için hiçbir zaman bağlanmaz veya eşleştirme yapmaz (`gatt.not_connected`).
- Hatalar: `gatt.not_connected`, `gatt.service_not_found`, `gatt.service_reserved`.

### Okuma, yazma ve bildirimler {#reading-writing-and-notifications}

`characteristic`, oturumun `characteristics` listesindeki bir özelliğin UUID'sidir. Her isteğe, cihaz yanıt verdikten sonra yanıt verilir. Bir bağlantının istekleri sırayla çalışır.

| Yöntem | Parametreler | Sonuç |
|:--|:--|:--|
| `gatt.read` | `session_id`, `characteristic` | `{data}`, base64; uzun bir değerin tamamı okunur |
| `gatt.write` | `session_id`, `characteristic`, `data` (base64, en fazla 512 bayt), `without_response` (bool, isteğe bağlı) | `null`. Cihazın yanıtladığı bir Write Request gönderir. `without_response` ile bir Write Command gönderir (en fazla ATT MTU - 3 bayt) |
| `gatt.subscribe` | `session_id`, `characteristic` | `null`. Bildirimleri (notification) açar. Yalnızca indication destekleyen bir özellikte indication'ı açar |
| `gatt.close` | `session_id` | `null`. Ardından `gatt_closed` olayı gelmez |

- Bildirimler `gatt_notification` olayları `{session_id, characteristic, data}` olarak yalnızca oturumu açan bağlantıya gelir.
- Hatalar: `gatt.no_session`, `gatt.no_characteristic`, `gatt.failed` (cihazın ATT hatası, örneğin `0x03` yazmaya izin verilmiyor), `gatt.timeout` (zamanında yanıt gelmedi: istek tamamlanmış da olabilir, tamamlanmamış da), `gatt.bad_request`.
- `gatt.close` sonrasında bildirimler cihazda açık kalır. Çekirdek bildirimleri artık iletmez.
- İki istemci aynı hizmeti açarsa ikisi de hizmetin tüm bildirimlerini alır.

{: .warning }
RFCOMM'da olduğu gibi LE bağlantısı da sesi taşır. Büyük miktarda veriyi yavaş gönderin.

### Oturumun sona ermesi {#end-of-a-session}

Oturum, adlandırılmış kanal bağlantısı sona erdiğinde veya bir `gatt_closed` olayıyla `{session_id, reason}` da sona erer:

| `reason` | Anlamı |
|:--|:--|
| `disconnected` | Cihazla LE bağlantısı koptu |
| `stopped` | Bluetooth yığını durdu |
| `overflow` | İstemci, bildirimlerin 1 MiB'tan fazlasını okumadan bıraktı |

## Kulaklık düğmeleri {#headphone-buttons}

`welcome.features` içinde `"media_button"` olduğunda kullanılabilir. Kulaklıktaki bir düğmeye basıldığında veya düğme bırakıldığında her istemci bir `media_button` olayı alır. Abonelik gerekmez.

```json
{"type": "event", "rev": 42, "event": {"kind": "media_button", "value": {"button": "play", "pressed": true, "le_audio": false}}}
```

| Alan | Değer |
|:--|:--|
| `button` | Şu değerlerden biri: `play`, `pause`, `stop`, `next`, `previous`, `fast_forward`, `rewind`, `volume_up`, `volume_down`, `mute`. Diğer düğmeler bildirilmez |
| `pressed` | Düğmeye basıldığında `true`, düğme bırakıldığında `false`. LE Audio kulaklıklar yalnızca basmayı bildirir |
| `le_audio` | Olay LE Audio kulaklıktan geldiğinde `true` |

- Kulaklık, sesin çalındığını düşünüp düşünmediğine göre `play` veya `pause` gönderir. Kulaklığın bu tahmini güncel olmayabilir. Çalmayı açıp kapatmak için iki değeri de aynı şekilde işleyin.
- BlueCaster, oynat/duraklat, sonraki, önceki ve durdur düğmelerini Windows'a medya tuşları olarak iletmeye devam eder. Linux'ta bu düğmeler medya oynatıcıyı doğrudan denetler. macOS'ta BlueCaster bu düğmeleri henüz iletmez. Aracınız düğmeleri kendisi işliyorsa kullanıcıdan **Ses cihazları > Çalmayı ses cihazının düğmeleriyle denetle** ayarını kapatmasını isteyin. Bu ayar kapalıyken de olaylar gelmeye devam eder.

## Hızlı denetimler {#quick-controls}

`welcome.features` içinde `"tool_controls"` olduğunda kullanılabilir. Her yöntem tek bir ayarı değiştirir. Böylece araçların hiçbir zaman profilin tamamını göndermesi gerekmez.

Bu yöntemlerde uyumsuz bir değişiklik olursa `"tool_controls"` yerine yeni bir özellik adı kullanılır. Böylece araçlar, çekirdeğin hangi sürümü desteklediğini anlayabilir.

### Tüm hızlı denetimler için {#for-every-quick-control}

- `name`, kayıtlı bir profilin adıdır. `name` gönderilmezse akıştaki profil, akış yoksa etkin profil kullanılır.
- Bilinmeyen bir ad `profile.not_found` döndürür.
- Değişiklik, BlueCaster penceresinde yapılan bir değişiklik gibi profile kaydedilir ve akışa uygulanır. Her istemci bir `profiles` olayı alır.
- Geçerli değeri göndermek hiçbir şeyi değiştirmez.

### Mikrofon {#microphone}

- `profile.set_headset_mic`, penceredeki mikrofon modu düğmeleri gibi çalışır:
  - `off`, mikrofonu sessize alır ancak geçerli modu korur.
  - `auto` ve `on`, o moda geçer ve mikrofonun sesini açar.
  - Geliştirici modu kapalıyken `on`, `developer.off` döndürür.
- `profile.set_mic_muted`, modu değiştirmeden kulaklık seti mikrofonunu sessize alır veya sesini açar.
- Cihaz için kulaklık seti mikrofonu ayarlanana kadar iki mikrofon yöntemi de `profile.no_mic_output` döndürür.
- Cihaz bağlanırken iki mikrofon yöntemi de `stream.busy` döndürür.

### Ekolayzer ve ses düzeyi {#eq-and-volume}

- `profile.set_media_eq`, akışı yeniden bağlamadan çalma ekolayzerini açar veya kapatır. Ekolayzer noktaları korunur.
- `stream.volume_step`, kulaklığın ses düzeyini `delta` kadar değiştirir ve yeni ses düzeyini (0-127) döndürür.
  - Adım, kulaklığın en son bildirdiği ses düzeyinden başlar.
  - Akış yoksa veya kulaklık henüz ses düzeyi bildirmediyse yöntem `stream.volume_unknown` döndürür.
  - -127 ile 127 aralığının dışındaki bir `delta`, `stream.bad_volume_step` döndürür.

## Uyumluluk {#compatibility}

- **Özellikler.** Bir eklemeyi kullanmadan önce `welcome.features` alanını denetleyin. 2.0.2-beta.10'dan eski çekirdekler bu alanı göndermez.
- **Bilinmeyen istekler.** Çekirdeğin okuyamadığı bir isteğe (bilinmeyen yöntem, hatalı parametreler) `ipc.bad_request` hatasıyla yanıt verilir ve bağlantı açık kalır.
  - 2.0.2-beta.10'dan eski çekirdekler bunun yerine bağlantıyı kapatır.
  - Okunamayan diğer tüm çerçeveler bağlantıyı kapatır.
- **Başlatma sırasındaki istekler.** `snapshot` gelmeden önce her istemcinin, toplamı 256 KiB'ı aşmamak üzere en fazla 16 isteği bekleyebilir. Çekirdek, bu sınırı aşan isteklere `ipc.busy` hatasıyla yanıt verir. Tek başına 256 KiB'tan büyük bir istek bu hatayı almaz; çekirdek bu isteği başlatma tamamlandıktan sonra yanıtlar.
- **Yeni alanlar.** Çekirdek zamanla duruma ve olaylara yeni alanlar ekler.
  - Bilinmeyen alanları yok sayın ve bir iletiyi bu alanlar yüzünden reddetmeyin.
  - Yeni olay türleri de aynı şekilde eklenir: `kind` değerini tanımadığınız olayları atlayın.
- **3.0.0'daki ad değişikliği** ([#193](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/193)):
  - Çekirdek, 3.0.0'dan sonra en az 6 ay boyunca aynı protokolle `\\.\pipe\a2dpwb-<SID>` kanalını da dinlemeye devam eder. Eski adın kaldırılması önce sürüm notlarında duyurulur.
  - Çekirdeğin mutex'i `Local\BlueCaster_Core` olur. Çekirdek aynı süre boyunca `Local\A2DPWB_v2_Core` mutex'ini de tutar. Eski kanalın ve eski mutex'in kaldırılması birlikte duyurulur.

## Örnek {#example}

Akış durumunu yazdıran ve değişikliklerini izleyen basit bir Python istemcisi (yalnızca standart kitaplık):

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

Linux ve macOS'ta kanalı açmak yerine yuvaya bağlanın. Kodun geri kalanı aynı kalır:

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

Yüklü BlueCaster'a dokunmadan bir aracı denemek için `BLUECASTER_INSTANCE` ve `BLUECASTER_CONFIG_DIR` ayarlanmış bir geliştirme derlemesi çalıştırın (bkz. [Derleme](building)) ve o derlemenin kanalına veya yuvasına bağlanın.
