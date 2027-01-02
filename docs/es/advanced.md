---
title: Opciones avanzadas y modo de desarrollador
layout: default
parent: Inicio
nav_order: 2.3
---

# Opciones avanzadas y modo de desarrollador
{: .no_toc }

Herramientas para probar dispositivos, ajustar el enlace y comprobar lo que envía KikuLink. La mayoría de los usuarios nunca las necesita.

- La mayoría de estas herramientas necesitan **Configuración > Avanzado > Modo de desarrollador**.
- Las demás son herramientas para expertos: la línea de comandos, las capturas HCI y la prueba con receptor par.

## Contenido
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Modo de desarrollador {#developer-mode}

**Configuración > Avanzado > Modo de desarrollador** se aplica sin reiniciar. El modo de desarrollador añade:

- las pantallas [Desarrollador](#developer) y **Herramientas**
- la **Estructura de las tramas** de SBC en los ajustes del códec (consulte [Opciones de códec](#developer-codec-options))
- más detalles en el registro
- el ajuste **Micrófono** para auriculares LE Audio (consulte [Micrófono de los auriculares](#mic-earbud))

Estos elementos necesitan además su propio interruptor:

- el códec **Opus (PipeWire)**: **Códec Opus (PipeWire)** en **Desarrollador > Transmisión > Ajustes de códec**
- la etiqueta **Servicios** de **Dispositivos de audio** y sus claves de emparejamiento: **Mostrar servicios** y **Mostrar claves de emparejamiento** en **Desarrollador > Depuración** (consulte [Servicios y claves de emparejamiento](#shared-pairing))
- **Leer datos del chip** en **Adaptador**: **Herramientas del chip y adaptadores no compatibles** en **Herramientas > Elegir herramientas** (consulte [Chip](#developer-chip))

## Desarrollador {#developer}

La pantalla **Desarrollador** sirve para probar dispositivos y resolver problemas. Algunos de sus ajustes solo funcionan con ciertos dispositivos.

La pantalla **Herramientas** muestra las herramientas que active en **Herramientas > Elegir herramientas**.

### Funciones {#developer-app-settings}

Una función desactivada queda oculta y no se usa.

| Ajuste | Qué hace | Predeterminado |
|:-------|:---------|:---------------|
| **Usar el mezclador de volumen** | Activa la pantalla **Mezclador de volumen**, la lista de aplicaciones del panel desplegable y el silencio de la salida (consulte [Mezclador de volumen y silencio de la salida](#volume-mixer)). No se recomienda: VB-CABLE es una forma mejor de mantener el PC en silencio | Desactivado |
| **Mostrar todos los dispositivos de audio en las listas de fuentes** | **Origen de salida** y **Origen de entrada**, en **Dispositivos de audio**, ofrecen todos los dispositivos, incluso los que no son adecuados (consulte [Todos los dispositivos de audio en las listas de fuentes](#every-audio-device)) | Desactivado |
| **Ocultar el aviso de dispositivos de audio virtuales** | Quita el aviso de que falta un cable de VB-Audio (consulte [Cables virtuales](usage#virtual-cables)) | Desactivado |
| **Incluir versiones alfa al buscar actualizaciones** | Ofrece también versiones alfa: compilaciones entre dos betas, por ejemplo con compatibilidad con chips nuevos, que salen más a menudo y se prueban menos | Activado en las versiones alfa |

La pestaña también incluye **Crossfeed** (consulte [Crossfeed](#crossfeed)) y **Mostrar el nivel de batería en el icono de la bandeja** (consulte [Bandeja y panel desplegable](usage#tray)).

En un Mac, la pestaña también incluye **Controlar la reproducción con los botones del dispositivo de audio**. Al activar la opción, macOS solicita el permiso de Accesibilidad. Puede cambiar su elección en **Ajustes del Sistema > Privacidad y seguridad > Accesibilidad**. Los botones funcionan entonces como las teclas multimedia de un teclado, por lo que macOS puede abrir Música si ninguna aplicación está reproduciendo contenido. El botón de detener no hace nada. Esta función aún no se ha probado en un Mac.

### Ajustes de códec {#developer-codec-settings}

En la pestaña **Transmisión**, en **Ajustes de códec**:

- **Códec Opus (PipeWire)**: añade la tarjeta **Opus (PipeWire)** a **Códecs** (consulte [Opus (PipeWire)](#opus-pipewire)).
- Interruptores para averiguar por qué un dispositivo no suena: bit marcador RTP, configuración de AAC y opciones del codificador.
- El **Tamaño máx. de paquete multimedia** de cada dispositivo guardado (consulte [Tamaño máximo del paquete multimedia](#max-packet)).
- **Usar los ajustes de cada códec al elegir el códec automáticamente**: con la selección automática activada, el **…** de una tarjeta de códec se abre sin desactivarla. El códec que elige la selección automática se conecta entonces con esos ajustes en lugar de los predeterminados.
- **Igualar la frecuencia y la profundidad de bits a la salida del PC**: una frecuencia de muestreo o profundidad de bits en Automático sigue el formato del dispositivo de salida en la configuración de sonido de Windows, en lugar de usar 48 kHz.
  - De las frecuencias que el dispositivo anuncia para el códec, KikuLink toma la del PC; si no está, la más cercana de la misma familia (múltiplos de 44,1 o 48 kHz), y si no, la más cercana por encima.
  - Una salida de 16 bits transmite a 16 bits.
- **Ignorar la tasa de bits máxima del dispositivo**: todos los códecs funcionan a la tasa de bits de la calidad elegida aunque el dispositivo anuncie un máximo inferior (la tasa de bits de LHDC V5, AAC u Opus 05, o el bitpool de SBC).
  - La pantalla **Códecs** ofrece entonces todas las calidades y bitpools.
  - Por encima de su máximo, un dispositivo puede cortarse o quedarse en silencio.
- **ABR más rápido y con tasas de bits más altas**: con ABR activado, LHDC V5 sube por encima de 400 kbps, hasta 1000 kbps o el máximo del dispositivo.
  - Por encima de 400 kbps, LHDC V5 baja de nivel en nivel cuando la conexión tiene problemas.
  - LDAC sube la calidad un nivel por segundo en lugar de cada 2 a 6 segundos.
  - Con una conexión débil, habrá más cortes.
- **Pausar A2DP tras un período de silencio** (segundos; vacío o 0 = desactivado): cuando Windows indica silencio durante ese tiempo, KikuLink deja de enviar a los auriculares, pero sigue capturando. El envío se reanuda en cuanto vuelve a sonar audio.
  - Solo funciona con una fuente de bucle invertido de Windows, y no mientras haya auriculares añadidos en **Más auriculares**.
  - Una llamada reinicia la cuenta.
  - Si los auriculares se niegan a reanudar, por ejemplo porque un teléfono está reproduciendo audio en ellos, KikuLink lo intenta dos veces más. Después, la transmisión sigue en pausa y, si hay audio, KikuLink vuelve a intentarlo a los 5 segundos.
  - Si la reanudación tarda, puede perderse audio, porque el búfer de captura es limitado.
- **Límite de la cola de envío** (consulte [Límite de la cola de envío](#send-queue-limit)).
- **Codificar al enviar**: mientras el enlace está atascado, el audio espera sin codificar en lugar de como paquetes ya codificados.
  - Con ABR activado (SBC, SBC XQ, LDAC, LHDC V5 y aptX Adaptive), ese audio se envía después a la tasa de bits a la que ABR haya bajado entretanto, no a la que estaba en uso cuando empezó el atasco.
  - El atasco en sí no se acorta: no se envía nada hasta que la radio se recupera. Solo la recuperación posterior necesita menos datos.
  - En ambos casos, el audio que espera más que el límite de la cola de envío se descarta. Diagnóstico cuenta el audio en espera como tiempo de espera en la cola de envío.

En **Códecs**, la configuración de AAC, LHDC V5, Opus y Opus (PipeWire) incluye **Tasa de bits del codificador (kbit/s)** en la pestaña **Desarrollador**:

- El codificador usa esta tasa de bits en lugar de la de la calidad elegida. Deje el campo vacío para volver a usar la tasa de bits de la calidad.
- LHDC V5 acepta cualquier tasa de bits de 64 a 1000 kbit/s, no solo los pasos que usa Android. Una tasa de bits entre dos pasos puede meter dos tramas en cada paquete en lugar de una, así que los auriculares reciben la mitad de paquetes.
- Los límites del dispositivo y el tamaño del paquete multimedia se siguen aplicando. El registro muestra la tasa de bits en uso. Para LHDC V5, también muestra las tramas por paquete.
- Al fijar una tasa de bits, se desactiva el ABR de LHDC V5.
- Algunos auriculares se quedan en silencio con tasas de bits que Android nunca usa.

Todos estos ajustes están desactivados de forma predeterminada y se aplican al iniciarse la siguiente transmisión.

### Fabricantes {#developer-vendors}

En la pestaña **Transmisión**, **Fabricantes** define si KikuLink usa los protocolos propios de los auriculares: Huawei para LDAC y baja latencia, OPPO para Hi-Res, vivo para LE Audio, y AirPods y muchos otros auriculares para la batería, el control de ruido, el ecualizador y la conexión multipunto (consulte [Códecs](usage#codecs)).

- Cada fabricante tiene **Protocolo del fabricante**:
  - **Automático** (el valor predeterminado): auriculares que KikuLink reconoce como de ese fabricante, por el fabricante que indican o por el servicio Bluetooth propio de la marca. El nombre no importa
  - **Siempre**: cualquier dispositivo
  - **Nunca**
- OPPO tiene además **Pedir Hi-Res en cada conexión (se reconecta cada vez)**.
- vivo tiene además **Comprobar LE Audio en cada conexión**.

Al elegir uno de estos códecs, KikuLink cambia también el ajuste del propio dispositivo. Todavía no se ha probado con dispositivos reales, así que solo funciona en el modo de desarrollador:

| Fabricante | Códec elegido | Qué cambia KikuLink en el dispositivo |
|:--|:--|:--|
| Sony | LDAC | Activa el modo de calidad de sonido |
| Nothing, CMF | LDAC o LHDC V5 | Selecciona ese códec en el ajuste de alta resolución |
| Soundcore, Technics, Edifier, UGREEN, Cambridge Audio, Audio-Technica (solo algunos modelos) | LDAC | Activa el ajuste LDAC |
| EarFun | LDAC o un códec aptX | Adapta el ajuste de códec |
| Receptores FiiO (serie BTR) | LDAC, aptX, aptX HD o AAC | Añade el códec a la lista de códecs del receptor si el receptor no lo ofrece |
| SoundPEATS, QCY, Moondrop | LDAC | Activa el ajuste LDAC, solo con **Siempre** |

- EarFun: si los auriculares no indican EarFun como fabricante, elija **Siempre**.
- FiiO: FiiO Control desactiva todos los códecs que no estén marcados en la app. KikuLink nunca desactiva un códec. Si el códec sigue sin aparecer, KikuLink restaura la lista de códecs anterior. Solo se modifican los modelos que KikuLink conoce.
- SoundPEATS, QCY y Moondrop: KikuLink no puede reconocer estos auriculares por su fabricante, así que **Automático** nunca lo aplica. En su lugar, elija **Siempre** para ese fabricante. Así, KikuLink solo modifica los auriculares que responden como los de ese fabricante y no toca los demás dispositivos. En los auriculares SoundPEATS no se cambia nada mientras la conexión multipunto está activada. Para QCY, LE Audio o los audífonos deben estar activados, porque KikuLink encuentra los auriculares QCY mediante Bluetooth LE.
- SoundPEATS, EarFun, UGREEN, 1MORE, Moondrop, Technics, Shokz, Baseus y Haylou: con **Automático**, KikuLink puede reconocer estos auriculares por su forma de responder para el control de ruido. Si el control de ruido no aparece, elija **Siempre** para el fabricante y vuelva a conectar los auriculares.
- Auriculares Sony por LE Audio: durante la reproducción, **Otros ajustes**, en **Dispositivos de audio**, incluye **Calidad de conexión de LE Audio**, el mismo ajuste que en la aplicación de Sony. Si el sonido se entrecorta o se oye apagado con el micrófono activado, elija **Baja latencia**. Los auriculares guardan el ajuste y se vuelven a conectar tras el cambio. El ajuste solo aparece si los auriculares lo ofrecen.
- Si elige **Siempre** para varios fabricantes, KikuLink los prueba uno tras otro para el control de ruido, empezando por el fabricante que indican los propios auriculares.
- Los cambios se aplican al iniciarse la siguiente transmisión.
- Estos ajustes no se usan mientras el modo de desarrollador está desactivado.

### Adaptador {#developer-adapters}

Estas opciones están en la pestaña **Desarrollador** de la página **Adaptador**.

- **Modo combinado para evitar canales Wi-Fi** (consulte [Combinado](#afh-blend)).
- **Cargar el firmware desde el controlador del adaptador en chips Realtek que no sean RTL8761B**.
- **Mostrar dispositivos que no sean adaptadores Bluetooth**: para un adaptador que no aparece en la lista de **Adaptador**.
- **Recibir las notificaciones de finalización de USB en subprocesos con prioridad de audio**: activado de forma predeterminada. En los adaptadores con WinUSB, mantiene bajo el retraso cuando el PC está ocupado. Desactívelo para usar el grupo de subprocesos predeterminado de Windows. El cambio se aplica la próxima vez que se inicie el adaptador. Sin el modo de desarrollador, siempre está activado.
- **MediaTek LE Audio**: experimentos para adaptadores MediaTek.

### Registro {#developer-logging}

- Cuánto tiempo se conservan los archivos de registro (7 días de forma predeterminada).
- El límite de tamaño diario (100 MB de forma predeterminada).
- Un registro detallado permanente: sin el límite de 24 horas o 1 hora, y activo desde que se inicia el núcleo.
- La línea de estado de la transmisión, cada 10 segundos.
- **Registrar los primeros paquetes**: escribe en el registro el tamaño, la marca de tiempo y los primeros bytes de cada paquete.
- **Añadir marcador**: escribe una línea numerada en el registro para que pueda encontrar ese momento más tarde.

Al desactivar el modo de desarrollador se restablecen los valores predeterminados.

### Prueba con receptor par {#developer-receiver}

La herramienta transmite al receptor de medición de otro PC y compara lo que se envió con lo que llegó (consulte [Prueba con receptor par](#receiver)).

### Receptor A2DP {#developer-sink}

Reproduce en este PC el audio de un teléfono o de otro PC, como un altavoz Bluetooth (consulte [Receptor A2DP](#a2dp-sink)).

### Receptor LE Audio {#developer-le-sink}

Reproduce en este PC el audio de un teléfono o PC con LE Audio (consulte [Receptor LE Audio](#le-audio-sink)).

### Más auriculares {#developer-more-headphones}

Reproduce la transmisión en más auriculares al mismo tiempo (consulte [Más auriculares](#more-headphones)).

### Enlace de audio entre PC {#developer-pc-link}

Reproduce el audio de otros PC en los auriculares de este PC a través de la red doméstica. Los PC se emparejan una sola vez con un código (consulte [Enlace de audio entre PC](#pc-audio-link)).

### Prueba de velocidad de bits {#developer-rate-test}

Prueba la transmisión con varias tasas de bits y cuenta los paquetes perdidos en cada una (consulte [Prueba de velocidad de bits](#rate-test)).

### TWS {#developer-tws}

La herramienta contiene el **Mezclador matricial TWS**, **Desfase entre auriculares** y **Balance entre auriculares**.

**Desfase entre auriculares** vuelve a centrar el sonido en auriculares true wireless cuyos lados izquierdo y derecho suenan desacompasados con LE Audio.

- Funciona durante la reproducción LE Audio (no con Auracast).
- Con Bluetooth clásico, active primero **Usar la matriz** y vuelva a conectar.
- Arrastre el control hacia el lado al que quiera mover el sonido. Los botones cambian el desfase en 0,1 ms o en una trama del códec (1 ms con Bluetooth clásico). El desfase de los auriculares suele ser un número entero de tramas.
- Active **Mono** para oír lo mismo en ambos lados. Así es más fácil encontrar el centro.
- La corrección, el balance y **Mono** no se guardan. Se mantienen al cambiar de códec y se restablecen al conectar otros auriculares o al cambiar entre LE Audio y Bluetooth clásico. La corrección también vuelve a 0 si se pierde la conexión LE Audio, porque el desfase suele cambiar.
- Al cambiar la corrección puede oírse un clic.
- Al desactivar **TWS** o el modo de desarrollador, la corrección y el balance vuelven a 0 y se desactiva **Mono**.

**Balance entre auriculares** hace que un lado suene hasta 12 dB más fuerte que el otro. Sirve para comprobar si un auricular suena más bajo. Para ello baja el volumen del otro lado, de modo que el sonido no se distorsiona.

Si una corrección centra el sonido, comuníquelo en GitHub e indique los auriculares, el adaptador, el códec y el número de tramas. Esos informes nos ayudan a crear una corrección automática.

### Chip {#developer-chip}

- Para usar esta herramienta, active **Herramientas del chip y adaptadores no compatibles** en **Herramientas > Elegir herramientas**.
- Ejecuta un script de chip en un adaptador con WinUSB: solicitudes al chip, escritas o cargadas desde un archivo.
- La herramienta es para quien quiera añadir compatibilidad con un chip (consulte [Añadir compatibilidad con chips](chip-support#chip-scripts)).
- Las líneas que pueden cambiar el chip solo se ejecutan después de hacer clic en **Permitir ejecutarlas**.
- Para ello, Bluetooth se detiene y se vuelve a iniciar la próxima vez que se necesite.
- Las herramientas del chip también funcionan en Linux y macOS, sin WinUSB. Consulte [Linux y macOS](chip-support#linux-macos).

Con el mismo interruptor activado, **Adaptador** ofrece también:

- **Leer datos del chip**, en un adaptador con WinUSB: guarda en `logs\probe\` las respuestas del chip a unos comandos de lectura, para quien quiera añadirle compatibilidad. Para ello, Bluetooth se detiene y se vuelve a iniciar la próxima vez que se necesite. Después, **Informar en GitHub** abre una incidencia con esos datos ya rellenados.
- WinUSB para un adaptador que KikuLink no puede usar (consulte [Adaptadores que KikuLink no puede usar](usage#unsupported-adapters)).

### Depuración {#developer-debug}

Experimentos, todos desactivados de forma predeterminada.

- **Mostrar servicios** (consulte [Servicios y claves de emparejamiento](#shared-pairing)).

En **Claves de emparejamiento y Windows**:

- **Mostrar claves de emparejamiento** (consulte [Claves de emparejamiento](#pairing-keys)).
- **Copiar también las claves LE a Windows al restaurar el controlador original**: al hacer clic en **Restaurar el controlador original**, escribe en Windows las claves LE de KikuLink (Long Term Key, EDIV, Rand, tamaño de clave, Identity Resolving Key).
  - Solo para los dispositivos de los que Windows ya guarda claves LE en ese adaptador.
  - Las claves antiguas de Windows se guardan en `pairing\replaced_windows_keys.json`, que solo puede leer su usuario de Windows.
- **Comparar con Windows** (requiere permiso de administrador): cuenta, para un adaptador, los dispositivos cuyas claves de enlace y claves LE coinciden en KikuLink y Windows, son distintas o solo existen en uno de los dos.
  - El resultado solo muestra y registra números, nunca una dirección ni una clave, así que se puede compartir sin riesgo.
  - El resultado también enumera los nombres, tipos y tamaños de los valores que Windows guarda para el adaptador y sus dispositivos LE, nunca su contenido.

## Opciones de códec {#developer-codec-options}

### Estructura de las tramas de SBC {#sbc-frame-setup}

**Estructura de las tramas**, en los ajustes de SBC y SBC XQ, necesita el modo de desarrollador.

- Define los bloques, las subbandas, la asignación de bits y, para SBC, el modo de canal.
- Automático mantiene 16 bloques, 8 subbandas, Loudness y Joint stereo.
- Si el dispositivo no acepta un valor, KikuLink usa Automático para ese valor al conectar.
- En un dispositivo Sony que probó un usuario, 12 bloques distorsionan el sonido y pueden provocar una desconexión. La salida del codificador se decodifica correctamente, y los demás números de bloques suenan bien.
- Sus elecciones quedan guardadas, pero no se usan mientras el modo de desarrollador está desactivado.

### aptX Adaptive: Temporizado por la fuente {#aptx-adaptive-source-timed}

El interruptor **Temporizado por la fuente** está en los ajustes de aptX Adaptive y aptX Adaptive LL. No requiere el modo de desarrollador.

- Sirve para auriculares que no suenan con aptX Adaptive, como los Bose QC Ultra Headphones.
- KikuLink indica en cada paquete cuándo reproducirlo, según el reloj del adaptador Bluetooth.
- El adaptador debe poder informar de ese reloj. Si no puede, la transmisión no se inicia y el registro indica el motivo.

### Opus (PipeWire) {#opus-pipewire}

- La tarjeta **Opus (PipeWire)** es el códec Opus 05 de PipeWire, para receptores PipeWire. La tarjeta solo aparece con **Desarrollador > Transmisión > Ajustes de códec > Códec Opus (PipeWire)** activado.
- KikuLink solo usa Opus 05 si lo elige, esté donde esté su tarjeta. Con ese interruptor desactivado, Opus 05 no se usa aunque esté elegido.

#### Detalles de Opus 05 {#opus-05}

Opus 05 es el códec de fabricante Opus A2DP propio de PipeWire (ID de fabricante 0x000005F1, códec 0x1005; `opus_05` de PipeWire). Solo PipeWire lo implementa, así que el receptor tiene que ser un PC con PipeWire como receptor A2DP.

- KikuLink solo envía música estéreo (sin 5.1 / 7.1 ni canal de retorno).
- 48 kHz, tramas de 10 ms (20 ms si el receptor solo admite esas).
- El mismo codificador libopus y las mismas tasas de bits que Opus, limitadas al máximo del receptor.
- Opus 05 supera la prueba de extremo a extremo con un receptor virtual que ofrece las capacidades de PipeWire, pero no se ha probado con un receptor PipeWire real.

| Ubuntu | PipeWire | Decodifica |
|:--|:--|:--|
| 24.04 LTS | 1.0.5 | Solo Opus 05 |
| 25.10 | 1.4.7 | Opus 05 y el Opus de Android |
| 26.04 LTS | 1.6.2 | Opus 05 y el Opus de Android |

Como receptor A2DP, PipeWire decodifica Opus 05 desde la 0.3.57 y el Opus de Android (`opus_g`) desde la 1.2.0. Ninguno de los dos códecs se ha probado aún con KikuLink.

### SSC {#ssc}

- La tarjeta **SSC** es el códec de Samsung para los Galaxy Buds. SSC significa Samsung Scalable Codec; Samsung llama Samsung Seamless Codec a los modos de 24 bits.
- KikuLink solo usa SSC si lo elige, esté donde esté su tarjeta.
- SSC funciona con los Galaxy Buds 2 (consulte [Hardware verificado](hardware#headphones)). Los demás modelos de Galaxy Buds aún no se han probado.

| Frecuencia de muestreo | Profundidad de bits | Tasa de bits | Con ABR |
|:--|:--|:--|:--|
| 44,1 kHz | 16 bits | 192 kbps | baja a 128 y luego a 88 kbps |
| 48 kHz | 16 o 24 bits | 192 kbps | baja a 128 y luego a 88 kbps |
| 96 kHz | 24 bits | 584 kbps | baja a 291 y luego a 152 kbps |

- En **Automático**, SSC funciona a 48 kHz, y a 24 bits si los auriculares anuncian ese modo.
- A 44,1 y 48 kHz, SSC funciona a 128 kbps si los auriculares no anuncian 192 kbps.
- **ABR** baja la tasa de bits cuando el enlace está congestionado y la vuelve a subir cuando el enlace se recupera. Los teléfonos Galaxy hacen lo mismo.
- En la línea de comandos, use `-c ssc`. Añada `--rate 96000` para 96 kHz.
- El modo de 96 kHz solo está disponible con auriculares que lo anuncian.
- Los Galaxy Buds 2 anuncian 44,1 y 48 kHz a 16 bits y 48 kHz a 24 bits, pero ningún modo de 96 kHz. Por eso, con estos auriculares SSC funciona a 48 kHz, 24 bits y 192 kbps.
- KikuLink no está afiliado a Samsung, y Samsung no ha certificado la compatibilidad de KikuLink con SSC.

### Modo juego (LE Audio) {#game-mode}

- El **Modo juego** es un códec de juego de baja latencia que algunos auriculares LE Audio admiten además de LC3.
- Para mostrar la tarjeta **Modo juego**, active el modo de desarrollador y abra **Ajustes de LC3** (el engranaje de la tarjeta **LC3**) en **Códecs**. Después, active el interruptor del Modo juego en la pestaña **Desarrollador**.
- KikuLink solo usa el Modo juego si lo elige. Si los auriculares no admiten el códec, KikuLink usa LC3 en su lugar.
- El Modo juego funciona a 48 kHz. La tasa de bits es de 328 kbps con unos auriculares estéreo de diadema, o de 138 kbps por auricular con unos auriculares de botón.
- El sonido puede tener artefactos. El Modo juego funciona con los Creative Aurvana Ace 2 (consulte [Hardware verificado](hardware#headphones)).

### OPPO Hi-Res {#oppo-hi-res-again}

**Volver a pedir Hi-Res**, en los ajustes de LHDC V5, olvida lo que anunció el dispositivo y que KikuLink ya se lo pidió. La siguiente conexión vuelve a pedirlo (consulte [OPPO Hi-Res](usage#oppo-hi-res)).

## Opciones de los dispositivos de audio {#developer-audio-options}

### Crossfeed {#crossfeed}

Con **Desarrollador > Funciones > Crossfeed** activado, cada dispositivo de **Dispositivos de audio** tiene el ajuste **Crossfeed** debajo de **Ecualizador**. Con esto, los auriculares suenan más como altavoces: por debajo de la frecuencia del ajuste preestablecido, cada oído oye también un poco del otro canal.

- Los ajustes preestablecidos son los de bs2b: **Predeterminado** (700 Hz, 4,5 dB), **Chu Moy** (700 Hz, 6 dB) y **Jan Meier** (650 Hz, 9,5 dB).
- **Muy fuerte** (1000 Hz, 2 dB) y **Fuerte** (700 Hz, 3 dB) mezclan más del otro canal que cualquier ajuste preestablecido de bs2b.
- El panel desplegable tiene un interruptor **Crossfeed** para el dispositivo en uso. Al desactivarlo, se conserva el ajuste preestablecido.
- Crossfeed solo funciona en transmisiones estéreo. Los cambios se aplican al instante, incluso durante la reproducción.

### Micrófono de los auriculares {#mic-earbud}

En el modo de desarrollador, los auriculares LE Audio tienen un ajuste **Micrófono** en **Dispositivos de audio**, dentro de **Ajustes del micrófono**: **Auto**, **Izquierdo** o **Derecho**.

- **Izquierdo** o **Derecho** usa el micrófono de ese auricular. Si ese auricular no tiene micrófono o no está conectado, KikuLink usa el otro.
- Al cambiar este ajuste, la transmisión se configura de nuevo.
- Aún no se ha probado con auriculares reales. Fuera del modo de desarrollador, KikuLink siempre usa **Auto**.

### Dispositivos predeterminados de Windows {#developer-default-devices}

En el modo de desarrollador, **Dispositivos de audio** muestra **Usar como entrada predeterminada de Windows mientras hay conexión** en **Origen de entrada**. Este interruptor convierte el lado de grabación del cable (*CABLE Output*) en el micrófono predeterminado de Windows mientras el dispositivo está conectado. Sin el modo de desarrollador, el interruptor está siempre activado.

- **Usar como salida predeterminada de Windows mientras hay conexión**, con un dispositivo virtual o un dispositivo de sonido (consulte [Salida predeterminada de Windows mientras hay conexión](usage#default-output-while-connected)). Windows no tiene una API pública para cambiar el dispositivo predeterminado. KikuLink usa la interfaz no documentada IPolicyConfig, igual que otras herramientas para cambiar de dispositivo de audio (Windows 10 y 11).
- **Usar como entrada predeterminada de Windows mientras hay conexión**, en **Origen de entrada**: convierte el lado de grabación del cable (*CABLE Output*) en el micrófono predeterminado de Windows mientras el dispositivo está conectado.

El modo **Activado** del micrófono mantiene el micrófono abierto. Así, una aplicación que graba un dispositivo de salida (por ejemplo, la captura de salida de audio de OBS) puede tomar el micrófono de ahí. **Auto** no puede saber quién escucha una tarjeta de sonido. Sin el modo de desarrollador, un dispositivo en **Activado** funciona como en **Auto**.

### Reconectar fuera de alcance {#away-reconnect}

En el modo de desarrollador, puede elegir con qué frecuencia KikuLink intenta reconectar unos auriculares que quedaron fuera de alcance. El ajuste está en la pestaña **Desarrollador** de **Dispositivos de audio > Todos los dispositivos de audio**. Sin el modo de desarrollador, KikuLink lo intenta durante unos 9 minutos, cada vez con menos frecuencia.

- **Limitado**: KikuLink hace el número de **Intentos** indicado, con el intervalo de **Intentar cada**.
- **Sin límite**: KikuLink sigue intentándolo con el intervalo de **Intentar cada** mientras **Reconectar automáticamente** está activado.
- **Desactivado**: KikuLink solo hace tres intentos rápidos. Después, los auriculares se vuelven a conectar cuando ellos mismos se conectan al PC.

Cada intento puede quitarle los auriculares a un teléfono al que se hayan cambiado mientras tanto.

### Todos los dispositivos de audio en las listas de fuentes {#every-audio-device}

Con **Desarrollador > Funciones > Mostrar todos los dispositivos de audio en las listas de fuentes** activado, las listas **Origen de salida** y **Origen de entrada** ofrecen todos los dispositivos:

- Las salidas sin lado de grabación (altavoces, etc.) aparecen en **Monitorización**, ya que solo reproducen el micrófono.
- El cable de 16 canales de VB-CABLE aparece como *CABLE Output · CABLE In 16ch*: primero el lado de grabación que comparte y después su propio nombre.
- El cable del origen de salida aparece atenuado, con *(en uso como origen de salida)* tras su nombre.

### Mezclador de volumen y silencio de la salida {#volume-mixer}

Con **Desarrollador > Funciones > Usar el mezclador de volumen** activado, KikuLink puede silenciar la salida del PC y ajustar el volumen de cada aplicación.

- **Silenciar la salida predeterminada de Windows mientras hay conexión** (en la pantalla **Mezclador de volumen**; desactivado de forma predeterminada) silencia ese dispositivo durante la transmisión y le quita el silencio al terminar.
  - El silencio se aplica con todos los orígenes de captura salvo el tono de prueba.
  - El silencio no afecta a lo que captura KikuLink.
- La tecla de silencio de Windows silencia entonces los auriculares: KikuLink envía silencio. Vuelva a pulsar la tecla para reanudar. El dispositivo sigue silenciado.
- Las teclas de volumen, que en Windows también quitan el silencio, mantienen el dispositivo silenciado y los auriculares sonando.
- Con un dispositivo LE Audio, la tecla de silencio solo mantiene silenciado el dispositivo.
- Un dispositivo que silenció usted sigue silenciado.
- Con el modo de desarrollador desactivado, nunca se silencia, diga lo que diga este ajuste.
- La pantalla **Mezclador de volumen** y el panel desplegable ajustan el volumen de cada aplicación, con o sin el silencio. Siguen funcionando con la salida silenciada, cuando el mezclador de Windows puede cortar el sonido.
- Si la salida predeterminada de Windows es un dispositivo virtual, silenciarla también puede dejar sin sonido la transmisión. En ese caso, desactive el silencio.

{: .warning }
Si KikuLink se cierra de forma inesperada, el dispositivo queda silenciado. Quite el silencio en Windows.

## Tamaño máximo del paquete multimedia (por dispositivo) {#max-packet}

**Tamaño máx. de paquete multimedia** fija el límite de datos de audio de cada paquete Bluetooth, de 679 a 1679 bytes.

- Se ajusta en **Desarrollador > Transmisión > Ajustes de códec**, con un campo por dispositivo guardado, o con `--max-packet <bytes>` en el modo CLI.
- El límite propio del dispositivo de audio (MTU) también se aplica siempre, y KikuLink usa el menor de los dos.
- Los cambios se aplican a partir de la siguiente conexión.
- El valor queda guardado, pero no se usa mientras el modo de desarrollador está desactivado. En ese caso se aplica el valor predeterminado.

**Se recomienda 1005 (predeterminado).**

- 1005 cabe en un paquete de banda base Bluetooth (3-DH5).
- Los valores mayores solo ahorran un 1-2 % de sobrecarga, y cada paquete perdido se lleva entonces más audio.
- 679 cabe en un paquete 2-DH5 y es el mínimo que acepta LDAC.

## Límite de la cola de envío {#send-queue-limit}

**Desarrollador > Transmisión > Ajustes de códec > Límite de la cola de envío** define cuánto tiempo puede esperar un paquete multimedia en la cola de envío antes de descartarse: de 50 a 2000 ms (vacío = 100 ms).

- Con un buen enlace, el límite no cambia nada: ningún paquete se acerca a él y el retardo es el mismo (consulte [Latencia](usage#latency)).
- El límite solo importa cuando la radio se detiene. Entonces, un límite más corto cambia un corte en el sonido por menos retardo después.

## Audio obsoleto y reinicios del flujo {#stale-audio}

Cuando la radio se detiene, el audio atrasado se descarta para que el retardo no siga creciendo:

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    q{"¿Pasa el paquete al adaptador<br>dentro del límite de la cola<br>de envío (100 ms)?"}
    q -->|"Sí"| a{"¿Lo entrega el adaptador<br>en 100 ms?"}
    q -->|"No"| drop["Descartado"]
    a -->|"Sí"| play["Suena en los auriculares"]
    a -->|"No"| drop
    drop -->|"40 % o más del audio<br>perdido en 10 s"| rs["El flujo se reinicia cuando el enlace<br>lleva 5 s sin pérdidas"]
```

- Solo se descarta el audio: los mensajes de control, AVRCP y las llamadas siempre llegan. Un adaptador que no puede descartar paquetes atrasados los conserva todos.
- La variable de entorno `KIKULINK_MEDIA_FLUSH_MS` define otro límite para el adaptador, de hasta 1279 ms. `0` desactiva el descarte, y el límite de la cola de envío vuelve a 350 ms (100 ms con baja latencia de LHDC V5).
- El flujo se reinicia automáticamente como máximo una vez cada 30 s. `KIKULINK_RESYNC_LOSS_PCT` define otro umbral, y `0` desactiva el reinicio.
- **Paquetes descartados** en **Diagnóstico > Transmisión** incluye los paquetes que descartó el adaptador.

## Verificar el flujo multimedia (kikulink_decode) {#verify-stream}

La mayoría de los auriculares no pueden mostrar qué códec está en uso. Una captura HCI le permite comprobar lo que KikuLink envió realmente.

### Grabar una captura {#hci-capture}

- **Diagnóstico > Iniciar captura HCI** / **Detener captura HCI** graba un registro de paquetes HCI: `hci_<date>_<time>.pklg`, en la raíz de la carpeta de configuración.
- El registro contiene la negociación del códec y todos los paquetes multimedia enviados.
- En el modo CLI, `--hci-capture <file.pklg>` graba toda la ejecución.
- De forma predeterminada, la captura está enmascarada. No contiene audio, direcciones Bluetooth, nombres de dispositivos, claves de emparejamiento ni entradas de teclado y ratón. Se conservan el tamaño de los paquetes y los tiempos.
- **Guardar paquete de diagnóstico** incluye las capturas enmascaradas.
- Para conservar el audio para `kikulink_decode`, active **Desarrollador > Registro > Conservar el audio en las capturas HCI** antes de iniciar la captura. En el modo CLI, añada `--hci-capture-keep audio`.
- **Conservar direcciones, claves y entradas en las capturas HCI** conserva también los nombres de dispositivos. Una captura grabada con cualquiera de los dos interruptores activado no se incluye en el paquete de diagnóstico.
- Si la inicia durante una conexión, KikuLink escribe primero los paquetes de establecimiento de la conexión que tiene guardados (establecimiento del canal L2CAP y señalización AVDTP, incluida la negociación del códec). Así, el archivo se puede analizar igualmente.

{: .warning }
Con LDAC a 990 kbps, una captura crece unos 0,5 GB por hora. Capture solo el tiempo que necesite.

### Comprobar una captura {#check-capture}

Abra la captura en Wireshark o compruébela con la herramienta para desarrolladores `kikulink_decode` (se compila desde el código fuente; consulte [Compilación](building)):

```
kikulink_decode "%APPDATA%\KikuLink\hci_20260925_120000.pklg" -o C:\temp\check
```

La herramienta sigue la señalización AVDTP (SET_CONFIGURATION / RECONFIGURE y si los auriculares la aceptaron). Extrae los paquetes multimedia que envió KikuLink y los compara con la configuración negociada:

| Códec | Qué se comprueba | Salida |
|:------|:-----------------|:-------|
| SBC, SBC XQ, FastStream, AAC, aptX, aptX HD, aptX LL, Opus, Opus 05, SSC | Decodificación completa con los decodificadores de referencia; parámetros de trama frente a la configuración; número de tramas en el encabezado de la carga útil multimedia | `<prefix>.<n>.<codec>.wav` para escuchar |
| LDAC | Solo los encabezados de trama (palabra de sincronización, frecuencia de muestreo, modo de canal, longitud de trama), número de tramas, tasa de bits. `kikulink_decode` no incluye un decodificador LDAC | Solo informe |
| LHDC V5 | Solo los encabezados de trama (número de tramas en el encabezado de la carga útil multimedia, números de secuencia), tasa de bits. `kikulink_decode` no incluye un decodificador LHDC V5 | Solo informe |
| aptX Adaptive | Solo su propio encabezado RTP (marca de tiempo por número de muestras, modo de latencia) y el encabezado de paquete del códec. No existe ningún decodificador de código abierto | Solo informe |

- `kikulink_decode --le-audio` hace lo mismo con una captura de LE Audio (LC3 sobre CIS).
- Para cada flujo, la herramienta también informa de los saltos en la secuencia RTP, de la velocidad a la que avanza la marca de tiempo RTP, de la tasa de bits y de cuántos paquetes ACL indicó el controlador Bluetooth como completados.
- La última línea es `RESULT: OK` o `RESULT: PROBLEMS FOUND` (código de salida 0 o 1).

{: .note }
Esto muestra lo que envió KikuLink y que es válido para el códec negociado. Como un receptor solo puede decodificar el códec negociado, si los auriculares suenan bien y el informe no tiene errores, es una prueba sólida de que el códec se está usando de verdad.

## Pestaña Radio y modo Combinado {#radio-and-blend}

### La pestaña Radio {#radio-tab}

**Diagnóstico > Radio** dibuja el mapa de canales que el adaptador indica para el enlace (Read AFH Channel Map). Así puede ver dónde encuentra interferencias el enlace, incluso en un PC sin Wi-Fi.

- Los canales en rojo son los que el AFH del propio adaptador ha dejado fuera. Con LHDC V5 a 900 o 1000 kbps fijos en un adaptador RTL8761BU, KikuLink también deja fuera los canales en los que los paquetes fallan repetidamente.
- Cuando la mayor parte de un canal Wi-Fi está en rojo, la pestaña indica ese canal.
- Los canales en gris con contorno son los que KikuLink pidió al adaptador que evitara (con Automático o Manual; consulte [Evitar canales Wi-Fi](usage#avoid-wifi)). Los canales Wi-Fi correspondientes aparecen resaltados. Un canal Wi-Fi ocupa unos 22 MHz, pero los números están separados solo 5 MHz: si evita del 4 al 9, aparecen en gris aproximadamente del 2 al 11.

En el modo de desarrollador, **Escanear** pide a Windows un nuevo escaneo Wi-Fi y dibuja cada red de 2,4 GHz sobre la banda, más alta cuanto más fuerte es.

- En Windows 11 24H2 y versiones posteriores, la lista cuenta como datos de ubicación. Windows puede pedir acceso a la ubicación y, si **Permitir que las aplicaciones de escritorio accedan a la ubicación** está desactivado, Windows no devuelve ninguna lista.
- El escaneo no cambia AFH: Automático sigue evitando solo el canal del propio PC (el motivo se explica en [Evitar canales Wi-Fi](usage#avoid-wifi)).

En el modo de desarrollador, la tarjeta del dispositivo también muestra **Fabricante indicado**: el fabricante que indican los auriculares. Suele ser el fabricante de su chip Bluetooth y no la marca. El registro lo anota en cada conexión. Si nos lo comunica, KikuLink podrá reconocer más auriculares.

### Combinado {#afh-blend}

Con **Adaptador > Desarrollador > Modo combinado para evitar canales Wi-Fi** activado, **Evitar canales Wi-Fi** ofrece además **Combinado**, con **Suave**, **Medio** o **Estricto**. Combinado evita lo mismo que Automático y, además, los canales Bluetooth en los que dos señales indican interferencias:

- Las redes Wi-Fi que se detectan a menos de 11 MHz. Cuentan a partir de -90 dBm, y por completo a -50 dBm.
- La frecuencia con la que el propio adaptador ha dejado fuera el canal en sus mapas de canales recientes.

| Ajuste | Canales que siempre quedan en uso (de 79) |
|:-------|:------------------------------------------|
| **Suave** | 56 |
| **Medio** | 48 |
| **Estricto** | 40 |

- Cuanto más estricto es el ajuste, antes se evita un canal y menos canales quedan siempre en uso.
- Con Suave o Medio, una red fuerte no basta por sí sola si el adaptador sigue usando el canal sin problemas.
- Mientras Combinado está activo, KikuLink busca redes Wi-Fi cada 2 minutos. La búsqueda requiere acceso a la ubicación, igual que **Escanear**. Sin ese acceso, decide solo el mapa del adaptador.
- Con ese interruptor o el modo de desarrollador desactivados, Combinado funciona como Automático.
- En `settings.json` y con `--afh`, los valores son `blend-mild`, `blend-medium` y `blend-strong`.

{: .warning }
Combinado aún no se ha medido con adaptadores reales y puede empeorar el enlace respecto a Automático. Compárelo con la [prueba con receptor par](#receiver) antes de quedarse con él.

## Prueba con receptor par (kikulink-sink) {#receiver}

La vista de calidad del enlace muestra lo que envía KikuLink. Para ver lo que llega realmente, ejecute `kikulink-sink` en un segundo PC con Linux.

- El receptor controla directamente el adaptador Bluetooth normal de ese PC. Sirve el adaptador integrado.
- Funciona como receptor A2DP para todos los códecs, LDAC incluido.
- Mide cada paquete multimedia que llega y ofrece las estadísticas por la red.

### Desde la línea de comandos {#receiver-cli}

1. En el PC con Linux, ejecute:

   ```bash
   git clone --depth 1 https://github.com/ThemeHackers/kiku-link
   cd KikuLink/tools/kikulink-sink
   sh setup.sh             # una vez: instala lo que falta y compila el receptor (Ubuntu / Debian)
   sudo ./kikulink-sink  # iniciar el receptor (root: toma el control del adaptador Bluetooth)
   ```

2. En el PC con Windows, cierre KikuLink (bandeja > **Salir**) y ejecute:

   ```bash
   kikulink-core.exe --cli --remote-sink auto -c ldac --test-tone
   ```

- `--remote-sink auto` busca el receptor en la red local y transmite a su adaptador Bluetooth, salvo que `-d` indique otro dispositivo.
- `--remote-sink <host[:port]>` indica el receptor en lugar de buscarlo.
- Sin `--test-tone`, la prueba envía el audio del sistema.
- Las estadísticas del receptor se muestran cada 5 segundos y al final:
  - tasa de bits
  - paquetes perdidos y tardíos (números de secuencia RTP)
  - jitter y huecos
  - cortes y saltos de un búfer de reproducción simulado
  - errores de flujo / decodificación
  - el RSSI en el receptor, respecto a su rango de recepción óptimo: 0 = bien, negativo = demasiado débil

### Desde la ventana {#receiver-window}

No hace falta cerrar nada antes: la ventana usa el KikuLink que ya está en ejecución.

1. Abra **Herramientas > Elegir herramientas** y active **Prueba con receptor par**. Después, abra **Herramientas > Prueba con receptor par**.
2. Deje **Receptor** vacío para buscar el receptor en la red local, o escriba su dirección. **Conectar** se conecta a sus estadísticas.
3. Elija el códec, sus ajustes y la fuente (**Tono de prueba** o **Audio del sistema**). Si hace falta, ajuste la MTU de L2CAP y el búfer de reproducción que ofrece el receptor.
4. Haga clic en **Iniciar**. La prueba comprueba cada paso y muestra lo que envió este PC junto a lo que contó el receptor.

### Interpretar los resultados {#receiver-results}

- Ambos lados cuentan los paquetes de un flujo desde su primer paquete, así que se pueden comparar los paquetes enviados y los recibidos: los recuentos deberían coincidir.
- Bluetooth retransmite dentro de los controladores los paquetes de radio perdidos. El adaptador descarta el audio que no pudo entregar en 100 ms (consulte [Audio obsoleto y reinicios del flujo](#stale-audio)).
- Por eso, un enlace de radio deficiente se manifiesta como huecos, jitter y cortes en el receptor, y como paquetes descartados en el lado emisor.
- Ninguno de los dos lados ve con qué frecuencia retransmiten los controladores.
- Las transmisiones abandonadas solo incluyen los paquetes que el adaptador renunció a enviar. También pueden incluir el audio descartado a los 100 ms. Con buena conexión, el valor se queda en 0.

Notas:

- Mientras la herramienta se ejecuta, la pila Bluetooth de ese PC no puede usar el adaptador del receptor.
- La búsqueda usa una difusión UDP en el puerto 51201, así que ambos PC deben estar en el mismo segmento de red. Si no, escriba la dirección.
- Consulte `tools/kikulink-sink/README.md` para ver todas las opciones y el protocolo de estadísticas.

## Receptor A2DP {#a2dp-sink}

Un teléfono u otro PC transmite a KikuLink, y el audio suena en el dispositivo de salida que elija.

- Abra **Herramientas > Elegir herramientas** y active **Receptor A2DP**. Después, active **Recibir audio** en **Herramientas > Receptor A2DP**.
- Durante 3 minutos, otros dispositivos encuentran el PC como receptor de audio. Empareje y conecte desde el teléfono. Un dispositivo ya emparejado puede conectarse más tarde, mientras la herramienta esté activada.
- Elija la salida en la herramienta. Si no elige ninguna, se usa la predeterminada.
- El volumen del teléfono determina el volumen de reproducción (volumen absoluto de AVRCP).
- Los códecs admitidos son SBC (también SBC XQ), AAC, aptX, aptX HD, aptX LL, FastStream, Opus, Opus 05, SSC, LDAC y LHDC V5. KikuLink no tiene decodificador para aptX Adaptive, así que no lo ofrece.
- En **Códecs permitidos** se define qué códecs puede elegir el teléfono. Solo se pueden cambiar mientras **Recibir audio** está desactivado. SBC siempre está permitido. El Opus de Google está desactivado de forma predeterminada: un Pixel alternaba entre Opus y aptX HD cada vez que empezaba la reproducción, y no sonaba nada.
- La transmisión a los auriculares continúa mientras la herramienta recibe. Ambas comparten el tiempo de radio de un adaptador: con códecs de alta tasa de bits en las dos, cualquiera puede entrecortarse. Ayuda bajar la calidad de los auriculares o usar un [segundo adaptador](#a2dp-sink-second-adapter).
- Al desactivar la herramienta, el dispositivo se desconecta y el PC deja de ser visible. La herramienta también se desactiva al reiniciar KikuLink o Bluetooth.
- El reloj del teléfono nunca coincide exactamente con el del PC. KikuLink reproduce un poco más rápido o más despacio para mantener estable el búfer, sin descartar ni repetir muestras. **Corrección de reloj** muestra la diferencia en ppm.
- Mientras la herramienta está activada, **Diagnóstico > Recepción** muestra gráficos del último minuto, para ver los chasquidos y la deriva en el momento en que ocurren. La página también muestra la conexión con el teléfono: señal (RSSI), salto de canales (AFH) y el tiempo de radio que usa la transmisión recibida. El tiempo de radio se calcula a partir de los paquetes que llegan, por lo que no incluye los reenviados.
- **Diagnóstico > Radio** también muestra la conexión con el teléfono, en su propia tarjeta **Recepción**. Cuando la herramienta usa el adaptador de los auriculares, **Total con recepción** suma el tiempo de radio de ambas transmisiones. Por encima del 80 % aproximadamente, cualquiera de las dos puede entrecortarse.

Desde la línea de comandos: `kikulink-core.exe --cli --a2dp-sink`, con `--sink-output <archivo>.wav` si lo desea, o junto a una transmisión (`-d <dirección>`). `--sink-codecs sbc,aac,aptxhd,opus` define los códecs permitidos.

{: .warning }
Mientras la herramienta está activada, cualquier dispositivo cercano puede emparejarse con el PC sin confirmación. Desactívela cuando termine.

### Reenviar el audio recibido {#a2dp-sink-relay}

El audio recibido puede ser el origen de una transmisión a unos auriculares o de una emisión Auracast. También funciona con un teléfono sin LE Audio.

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart LR
    phone["Teléfono u<br>otro PC"] -->|"Bluetooth"| bc["KikuLink:<br>decodifica, almacena unos 80 ms<br>y vuelve a codificar"]
    bc -->|"Bluetooth"| hp["Auriculares"]
    bc -->|"Auracast"| au["Oyentes de<br>la emisión"]
```

- En **Dispositivos de audio**, elija **Recibido por Bluetooth** como origen del dispositivo. Para una emisión, elíjalo como origen en la pestaña **Auracast**.
- El audio va directamente a la transmisión, sin pasar por un dispositivo de Windows. Mientras una transmisión lo usa, no suena en la salida del PC.
- Si no se recibe nada, la transmisión envía silencio y continúa.
- Si la frecuencia de muestreo del teléfono es distinta de la de la transmisión, KikuLink la convierte. KikuLink también sigue el reloj del teléfono, de modo que el búfer se mantiene en unos 80 ms.
- Los retardos se suman: la conexión con el teléfono, el búfer y el retardo propio de los auriculares o de la emisión.
- Fuera del modo de desarrollador, un dispositivo con este origen recibe lo que reproduce Windows.
- También funciona con la herramienta en un [segundo adaptador](#a2dp-sink-second-adapter). En ese caso, la recepción y el envío tienen cada uno su propia radio.

Desde la línea de comandos: añada `-m bluetooth` a `--a2dp-sink -d <dirección>` o a `--a2dp-sink --auracast <nombre>`.

### Recibir con un segundo adaptador {#a2dp-sink-second-adapter}

Con un segundo adaptador USB para recibir, la recepción y la transmisión a los auriculares tienen cada una su propia radio. El segundo adaptador debe usar WinUSB.

- Elija el adaptador en **Adaptador de recepción**. El valor predeterminado es **El mismo que usan los auriculares**. La lista no se puede cambiar mientras solo haya un adaptador con WinUSB.
- El segundo adaptador funciona en un proceso propio mientras la herramienta está activada. El Bluetooth principal de KikuLink no usa ese adaptador hasta que se desactiva la herramienta.
- El teléfono se empareja con el segundo adaptador por separado. Estos emparejamientos se guardan en `sink-adapter\pairing\`, aparte de los de sus auriculares.
- Ese proceso termina al desactivar la herramienta o salir de KikuLink. Si se detiene de forma inesperada, la herramienta se desactiva y los auriculares siguen sonando.
- **Diagnóstico > Recepción** muestra la conexión y el tiempo de radio del segundo adaptador. Ese tiempo no cuenta para el adaptador de los auriculares.
- Dos adaptadores juntos siguen compartiendo la banda de 2,4 GHz. Un cable alargador USB ayuda a separarlos.
- Aún no se ha probado con dos adaptadores reales.

Desde la línea de comandos: añada `--sink-adapter <ID de instancia>` a `--a2dp-sink`. Es el mismo ID de instancia que usa `-u`.

## Receptor LE Audio {#le-audio-sink}

Un teléfono u otro PC transmite a KikuLink por LE Audio, y el audio suena en el dispositivo de salida que elija.

- El adaptador debe admitir LE Audio (consulte [LE Audio](usage#le-audio)). La herramienta no funciona mientras el uso compartido con Windows esté configurado en **Herramientas > Periféricos**.
- Abra **Herramientas > Elegir herramientas** y active **Receptor LE Audio**. Después, active **Recibir audio** en **Herramientas > Receptor LE Audio**.
- En el teléfono, empareje con **KikuLink**. El PC es visible mientras la herramienta está activada.
- El códec es LC3, hasta 48 kHz en estéreo. El teléfono no puede usar el micrófono del PC.
- En un mismo adaptador solo puede estar activado uno de los dos: este receptor o el [receptor A2DP](#a2dp-sink). Al activar uno, se desactiva el otro. Un receptor A2DP en un [segundo adaptador](#a2dp-sink-second-adapter) sigue activado.
- Mientras la herramienta está activada, los dispositivos no pueden conectarse al PC por Bluetooth clásico. Conecte los auriculares desde KikuLink.
- Al desactivar la herramienta, se desconecta el teléfono.

Desde la línea de comandos: `kikulink-core.exe --cli --le-audio-sink`, con `--sink-output <archivo>.wav` si lo desea.

{: .warning }
Mientras la herramienta está activada, cualquier dispositivo cercano puede emparejarse con el PC sin confirmación. Desactívela cuando termine.

## Más auriculares {#more-headphones}

El audio de Windows suena en hasta 3 auriculares más a la vez, además de los auriculares de la transmisión (solo A2DP).

- Abra **Herramientas > Elegir herramientas** y active **Más auriculares**. Después, en **Herramientas > Más auriculares**, elija **Añadir** junto a los auriculares guardados que quiera.
- Los auriculares añadidos se conectan siempre que hay una transmisión en curso. Si se apagan o quedan fuera de alcance, se reconectan automáticamente. **Quitar** los desconecta.
- **Códec.** Cada uno de los auriculares añadidos usa su propio códec. Al cambiar el códec, esos auriculares se reconectan.
  - En **Automático**, KikuLink elige un códec de tasa de bits moderada para que todas las transmisiones quepan en un adaptador. Usa el códec de la transmisión si es AAC, aptX Adaptive, aptX o SBC y los auriculares lo admiten. Si no, usa el primero de esa lista que admitan.
  - En modo automático, AAC funciona a 192 kbps y SBC con bitpool 35. aptX Adaptive empieza en su tasa intermedia, con ABR. Los códecs aptX HD, LDAC, LHDC V5, SBC XQ y Opus nunca se eligen automáticamente para los auriculares añadidos.
  - Puede elegir cualquier códec que admitan los auriculares, y KikuLink lo usa sin cambios.
- Si unos auriculares en modo automático siguen perdiendo audio (al menos el 2 % de los paquetes durante 15 segundos), KikuLink los reconecta una vez con una tasa de bits menor: AAC a 128 kbps o SBC con bitpool 29. La mantienen hasta que termina la transmisión o se elige otro códec.
- Los auriculares añadidos usan la frecuencia de muestreo de la transmisión si su códec la admite, hasta 48 kHz en modo automático. Si no, KikuLink remuestrea el audio.
- Cada uno de los auriculares añadidos tiene su propia cola de envío, su ABR y su descarte de audio obsoleto (consulte [Audio obsoleto](#stale-audio)). Salvo en una pareja TWS, los ajustes de la transmisión (ecualizador, crossfeed, intercambio I/D, sincronización de volumen) solo se aplican a los auriculares de la transmisión. Los auriculares añadidos conservan su propio volumen.
- **Sincronización.** Los auriculares reproducen cada paquete un poco después de recibirlo, y muchos informan de ese retardo (**Retardo del dispositivo (informado)** en Diagnóstico). KikuLink envía el audio más tarde a los auriculares con menos retardo, de modo que todos suenan a la vez si sus datos son correctos. La herramienta muestra este retardo añadido como **Retraso de sincronización**. Si unos auriculares informan de un retardo incorrecto, use **Desfase** para que suenen antes o después.
- Si los auriculares añadidos tienen más retardo que los de la transmisión, KikuLink retrasa estos últimos para igualarlos, y su audio se interrumpe una vez.
- **Tiempo de radio.** Un solo adaptador lleva todas las transmisiones. El Bluetooth clásico transporta aproximadamente entre 1 y 1,4 Mbit/s de audio con buena conexión, y menos si hay interferencias.
  - Deberían caber tres o cuatro transmisiones de 200 a 380 kbps. Los códecs de alta tasa de bits (LDAC, LHDC V5, aptX HD) en dos o más auriculares pueden no caber.
  - Una transmisión que no da abasto descarta el audio antiguo. Si su códec admite ABR, este baja la tasa de bits. En los auriculares añadidos, ABR siempre está activado.
  - Añadir auriculares no cambia el códec de la transmisión. Si ese códec usa una tasa de bits alta, elija una menor en su tarjeta.
- En **Canales** se define qué reproduce cada uno de los auriculares: **Estéreo**, **Izquierdo**, **Derecho** o **Mono**. Por ejemplo, dos altavoces pueden reproducir un lado cada uno.
- **Añadir TWS** une los auriculares de la transmisión y los añadidos en una sola pareja estéreo (**Pareja TWS**). Los de la transmisión reproducen el lado izquierdo y los añadidos, el derecho. Solo puede haber una pareja a la vez.
  - El ecualizador, el crossfeed y el intercambio I/D de la transmisión se aplican a ambos lados. El lado añadido usa el códec de la transmisión si los auriculares lo admiten.
  - **Desfase de la pareja** corrige un retardo entre los dos lados. Con **Volumen conjunto** activado, ambos volúmenes cambian a la vez.
  - El modo de auriculares con micrófono no se inicia mientras haya una pareja añadida.
- Los auriculares con códecs distintos pueden sonar ligeramente desacompasados aunque informen bien de su retardo. Usar el mismo códec en todos suele dar la mejor sincronización.
- La herramienta Receptor A2DP puede funcionar al mismo tiempo: un teléfono que se conecta al PC va a esa herramienta, y los auriculares que conecta KikuLink van a las transmisiones.
- No funciona con transmisiones LE Audio. El modo de auriculares con micrófono (el enlace de voz) pone en pausa los auriculares añadidos junto con la transmisión.

Desde la línea de comandos: `kikulink-core.exe --cli -d <dirección> --also <dirección>[,<dirección>]`, con `--also-at`, `--also-for`, `--also-offset`, `--also-codec` y `--also-codec-at` (consulte `--help`).

## Enlace de audio entre PC {#pc-audio-link}

Escuche otros PC en los auriculares conectados a este PC. Las apps de esos PC también pueden usar el micrófono de los auriculares.

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart LR
    send["PC emisores<br>(hasta 4)"] -->|"Audio por la<br>red doméstica"| recv["PC receptor"]
    recv -->|"Bluetooth"| hp["Auriculares"]
    hp -.->|"Micrófono"| recv
    recv -.->|"Micrófono"| send
```

Empareje los PC una sola vez con un código, como un dispositivo Bluetooth:

1. En cada PC, active **Configuración > Avanzado > Modo de desarrollador**. Después, abra **Herramientas > Elegir herramientas** y active **Enlace de audio entre PC**.
2. En el PC con los auriculares, elija **Reproducir el audio de otros PC** en **Herramientas > Enlace de audio entre PC**. Cuando Windows lo pregunte, permita KikuLink en el Firewall de Windows.
3. En ese PC, seleccione **Permitir un PC nuevo** en **PC emparejados**. Aparece un código de 6 dígitos, válido durante 2 minutos.
4. En el PC emisor, elija **Enviar el audio de este PC** y seleccione **Buscar** en **PC receptores en la red**.
5. Seleccione **Emparejar** junto al PC receptor, escriba el código y vuelva a seleccionar **Emparejar**. La herramienta muestra **Conectado al PC receptor** cuando empieza a llegar el audio.

Más sobre el emparejamiento:

- El emparejamiento se cierra tras 3 códigos incorrectos o 2 minutos. Seleccione **Permitir un PC nuevo** de nuevo para obtener otro código.
- El código solo aparece en la ventana donde seleccionó **Permitir un PC nuevo**. Si cerró esa ventana, seleccione **Obtener un código nuevo**. El código anterior deja de funcionar.
- Ambos PC recuerdan el emparejamiento. **Quitar**, en **PC emparejados**, solo lo borra en el PC donde lo seleccione. Para desemparejar del todo dos PC, seleccione **Quitar** en ambos.
- Un PC emparejado con varios PC receptores envía al que se elija en **Enviar a**.
- El audio entre PC emparejados está cifrado. Un PC sin emparejar no puede enviar audio ni oír el micrófono.
- Mientras un PC tenga elegido **Reproducir el audio de otros PC**, los demás PC de la red local ven su nombre al buscar.

Algunas redes bloquean la búsqueda entre PC. Si el PC receptor no aparece en la lista, escriba su dirección IP o su nombre en **Dirección del PC receptor** y seleccione **Buscar** de nuevo. A partir de entonces, el PC emisor siempre se conecta a esa dirección.

Todos los PC usan el puerto 51210 si no cambia **Puerto**. Use el mismo puerto en todos.

**Reproducción.**

- En el PC receptor, el audio de los demás PC suena en la salida predeterminada de Windows y se mezcla con el de ese PC. Con el origen de salida habitual, los auriculares reproducen ambos.
- Para enviar el audio de un PC directamente a los auriculares, elija **Recibido de otro PC** como origen de salida del dispositivo en **Dispositivos de audio**. Entonces solo suena el primer PC que envíe audio.
- El PC emisor sigue sonando por sus propios altavoces, salvo que su salida predeterminada esté silenciada o sea un dispositivo virtual.
- El audio llega aproximadamente entre 50 y 100 ms más tarde que el sonido propio del PC emisor.
- El sonido envolvente se mezcla a estéreo en el PC emisor.

**Micrófono.** Las apps del PC emisor pueden usar el micrófono de los auriculares, por ejemplo para una llamada:

- En el PC emisor, active **Usar el micrófono de los auriculares en este PC**.
- En **Micrófono para las apps**, elija un cable virtual. La lista usa los mismos nombres de cable que sus apps. En la app, elija el mismo cable como micrófono.
- Con un cable virtual, el PC emisor usa el micrófono solo mientras una app de ese PC graba desde el cable. Con **Salida predeterminada**, lo usa mientras **Usar el micrófono de los auriculares en este PC** esté activado.
- Si el micrófono de los auriculares está en **Auto** en **Dispositivos de audio** del PC receptor, los auriculares pasan a calidad de llamada mientras un PC emisor usa el micrófono. Entretanto, la música suena peor.
- Los ajustes del micrófono del PC receptor (ganancia, supresión de ruido) no se aplican al audio enviado a otros PC.

## Prueba de velocidad de bits {#rate-test}

Encuentra la tasa de bits más alta que su adaptador y sus auriculares transmiten sin pérdidas. Inicie primero una transmisión. Después, abra **Herramientas > Elegir herramientas**, active **Prueba de velocidad de bits** y elija **Iniciar** en **Herramientas > Prueba de velocidad de bits**.

- **Pasos**: las tasas de bits que se prueban, en kbps. Deje el campo vacío para usar los pasos sugeridos. En los códecs basados en tramas, estos quedan a ambos lados de cada punto en que cambia el número de tramas por paquete, según el tamaño de paquete de la transmisión.
- **Tiempo por paso**: cuánto dura cada paso. Las pérdidas de los primeros 5 segundos tras cada cambio cuentan como **Pérdidas al inicio**, y las siguientes como **Pérdidas después del inicio**.
- **Prueba larga de los dos mejores**: los dos pasos con menos pérdidas se repiten durante este tiempo.

Qué cambia en cada códec:

| Códec | Pasos |
|---|---|
| LHDC V5, AAC, Opus, Opus 05 | La tasa de bits del codificador, igual que en el campo correspondiente de los ajustes de desarrollador del códec |
| LDAC | Sus modos de calidad: 330, 660 y 990 kbps |
| SBC, SBC XQ | El bitpool, dentro del rango que aceptaron los auriculares |
| aptX, aptX HD, aptX LL, aptX Adaptive, FastStream, SSC | Nada: su tasa de bits no se puede ajustar |

Cada paso solo cambia el codificador. La conexión se mantiene y el sonido continúa, con un breve corte en cada cambio. ABR está desactivado durante la prueba. Cuando la prueba termina o se detiene, o cuando acaba la transmisión, vuelven los ajustes de la transmisión. La prueba no guarda nada.

Las pérdidas son los contadores del propio KikuLink: paquetes descartados de la cola de envío, paquetes que el adaptador descartó sin entregar y errores de envío. No miden lo que llegó a sus oídos. **Copiar resultados** copia la tabla como texto para un informe de problemas. El registro contiene la misma tabla.

Desde la línea de comandos, `--rate-test <paso>[:<larga>[:<pasos>]]` inicia la prueba a los 2 segundos de transmisión, por ejemplo `--rate-test 20:180:400,530,540`.

## Servicios y claves de emparejamiento {#shared-pairing}

Con **Desarrollador > Depuración > Mostrar servicios** activado, un dispositivo guardado tiene una etiqueta **Servicios** en **Dispositivos de audio**.

- En una entrada LE Audio, la etiqueta muestra los servicios GATT que tenía el dispositivo en su última conexión, sin claves.
- En un dispositivo clásico, la etiqueta abre las claves de emparejamiento (con **Mostrar claves de emparejamiento** activado) y la lista de servicios.

### Claves de emparejamiento {#pairing-keys}

Con **Desarrollador > Depuración > Mostrar claves de emparejamiento** activado, la sección **Claves de emparejamiento** aparece primero, plegada hasta que haga clic en ella. Es una tabla de **Nombre** / **Valor** como la de los servicios:

| Nombre | Valor |
|:-------|:------|
| **Link Key** | La clave de enlace que KikuLink guarda para el dispositivo, y su tipo |
| **Long Term Key (LTK)** | La clave LE del dispositivo, con su tamaño (p. ej. *Tamaño de clave 16*) |
| **Identity Resolving Key (IRK)** | La otra clave LE del dispositivo |

De dónde vienen las claves LE:

- Las claves LE se obtienen a partir de la clave de enlace. KikuLink se las pide al dispositivo justo después de emparejarlo, o en la siguiente conexión si se emparejó antes (una vez por dispositivo cada vez que se inicia Bluetooth).
- Ambos lados derivan la Long Term Key de la clave de enlace (derivación de claves entre transportes), y el dispositivo envía su Identity Resolving Key.
- Solo los dispositivos compatibles proporcionan las claves LE, y solo en una conexión que dirige KikuLink (normalmente una que abrió él). No hace falta que LE Audio esté activado.
- Una clave que KikuLink no tiene aparece como **No disponible**, nunca con un valor inventado.
- Si faltan las claves LE, una línea debajo de las claves explica el motivo: aún no se han pedido (KikuLink solo las pide en una conexión que abre él) o la respuesta del dispositivo (no puede proporcionarlas, las rechazó, no respondió).

Copiar claves:

- Las claves se muestran en el orden de bytes en que las envía Bluetooth (primero el byte menos significativo).
- Windows no guarda el tipo de las claves, así que una clave importada de Windows recibe el tipo 4.
- El botón de copiar junto a una clave la copia. Por ejemplo, así puede dar a otro sistema del mismo PC el mismo emparejamiento con el mismo adaptador.

{: .warning }
Cualquiera que tenga estas claves puede hacerse pasar por el dispositivo. No las comparta.

### Servicios {#services}

- Debajo de las claves (o sin ellas, con **Mostrar claves de emparejamiento** desactivado), la etiqueta muestra los servicios que ofrece el dispositivo, en una tabla de **Nombre** / **GUID**.
- **Nombre** es el nombre Bluetooth o, si no lo hay, el del propio dispositivo o, si no, el nombre conocido de un fabricante, como Qualcomm GAIA o Google Fast Pair. Si no hay ninguno, aparece **Servicio desconocido**.
- KikuLink consulta la lista mientras el dispositivo está conectado. Si no lo está, la etiqueta muestra la lista de su última conexión.

## Codificador aptX Adaptive {#aptx-adaptive-encoder}

- El codificador es el codificador aptX Adaptive escrito íntegramente en Rust de [AKS-Logic/aptx-adaptive-linux](https://github.com/AKS-Logic/aptx-adaptive-linux) (MIT).
- El proyecto original lo describe como una reimplementación en sala limpia cuyas tablas numéricas se reconstruyeron a partir de binarios de Qualcomm distribuidos y obtenidos legalmente, y de capturas por aire. No incluye código, SDK ni binarios de Qualcomm (consulte [Licencias](licenses)).
- aptX Adaptive supera las pruebas unitarias, el conjunto de pruebas bit a bit del proyecto original y la prueba de extremo a extremo con el receptor Bluetooth virtual (`tools/kikulink-emu-test`).
- La prueba de extremo a extremo comprueba el encabezado RTP, el tamaño de los paquetes y los tipos de trama. El audio no se decodifica, porque no existe ningún decodificador abierto.
- Según el proyecto original, funciona en Linux / PipeWire con Bose QuietComfort Ultra (1.ª generación) y B&W Px7 S2e a 48 kHz, en Alta y en Baja latencia.

## Notas sobre la implementación de los códecs {#codec-implementation}

- **aptX HD y aptX Low Latency** siguen las implementaciones de Android / PipeWire. Ambos funcionan en un dispositivo real (consulte [Hardware verificado](hardware)).
- **LHDC V5**: KikuLink usa un port en C del codificador LHDC V5 que Google añadió a Android 17 (AOSP, Apache-2.0). El port produce exactamente los mismos bits que el codificador en Rust de AOSP, y la señalización A2DP sigue `a2dp_vendor_lhdcv5` de Android. LHDC V2/V3 y el modo sin pérdida «LHDC-RAW» no tienen codificador de código abierto.
- **aptX Adaptive**: consulte [Codificador aptX Adaptive](#aptx-adaptive-encoder). Baja latencia usa 270 kbps con receptores R2. 96 kHz necesita un receptor R2 que anuncie 96 kHz. Baja latencia nunca usa 96 kHz, y Automático transmite a 48 kHz. En la línea de comandos, elija aptX Adaptive con `-c aptxad`.
- **Opus**: el códec de fabricante Opus A2DP de Android (Android 13+, ID de fabricante 0x000000E0 Google), tramas de 20 ms, libopus 1.6.1. 256 kbps estéreo, tal como lo solicita Android (Estándar 192, Móvil 128 kbps). Supera la prueba de extremo a extremo con un receptor virtual.
- **SBC XQ** usa canal dual, bitpool 43 a 48 kHz (552 kbps), y necesita un receptor cuyo SBC permita el canal dual con un bitpool de 29 o más.
- **FastStream** supera la prueba de extremo a extremo con un receptor virtual.

## Compatibilidad de plataformas {#platform-support}

| Componente | Windows 10 (x64 / ARM64) | Windows 11 (x64 / ARM64) | Linux (Ubuntu) |
|:----------|:----------------:|:----------------:|:--------------:|
| **KikuLink** (ventana, bandeja) | ✅ (aún no probado en hardware real) | ✅ | Experimental, aún sin versión publicada (consulte [Linux](usage#linux)) |
| `kikulink-core --cli` (línea de comandos) | ✅ (aún no probado en hardware real) | ✅ | Experimental, aún sin versión publicada (consulte [Linux](setup#linux)) |
| [Compilación desde el código fuente](building) | ✅ (Rust, Visual Studio 2022+) | ✅ (Rust, Visual Studio 2022+) | ✅ (consulte [Compilar en Linux](building#linux)) |
| `kikulink_decode` (comprobador del flujo) | ✅ | ✅ | ✅ |
| Prueba de extremo a extremo `tools/kikulink-emu-test` | ✅ | ✅ | ✅ (algunos casos necesitan Windows) |
| Adaptador virtual `kikulink-emu --controller vhci` | ❌ | ❌ | ✅ |
| [Receptor de medición](#receiver) `tools/kikulink-sink` | ❌ | ❌ | ✅ |

- `setup.sh` instala Rust y las bibliotecas de decodificación del receptor de medición. El script es compatible con Ubuntu y Debian. En otras distribuciones, instale los paquetes por su cuenta.
- Aún no hay una versión publicada para macOS. Puede compilar la aplicación desde el código fuente (consulte [Compilación](building#macos)).

## Detalles de los adaptadores {#adapter-details}

- **Intel AX211**: cargar el firmware desde el bootloader tarda 1,5–1,7 s. `ibt-0180-0041` es la variante 0x1B, e `ibt-1040-0041`, la variante 0x19.
- **Intel 7260 / 3160 / 7265 / 3165 / 3168**: KikuLink aplica el parche `ibt-hw-*.bseq` correspondiente de linux-firmware `intel/` si está presente.
- **Broadcom**: KikuLink también detecta los adaptadores que indican la clase de fabricante `FF/01/01` en lugar de la clase Bluetooth `E0/01/01` (adaptadores OEM BCM20702).
- **Actions ATS2851**: el adaptador anuncia comandos que no admite. KikuLink los oculta.
- **Llave «Realtek Bluetooth 6.0» (0BDA:A760)**: indica la subversión LMP 0x8761.
- **Firmware de Realtek**: si linux-firmware no tiene archivo config para un chip, **Descargar firmware** guarda un `_config.bin` vacío, y el chip usa su propia configuración. KikuLink comprueba cada archivo con su hash SHA-256 esperado.
- **LE Audio en el MediaTek MT7925** solo reprodujo audio en algunas pruebas.

## Equipo de prueba {#test-equipment}

| Qué | Configuración | Códecs | Resultado |
|:--|:--|:--|:--|
| Receptor de medición [`tools/kikulink-sink`](#receiver) (versión anterior en Python) | TP-Link UB500 → Ubuntu 26.04 (Intel AX201) por el aire | SBC, AAC, aptX, aptX HD, aptX LL, LDAC | ✅ Recibido sin pérdidas |
| Enlace virtual `tools/kikulink-emu` | Sin radio | Todos los códecs, y LE Audio | ✅ Supera la prueba de extremo a extremo |

## Todas las opciones {#all-options}

Las opciones principales de `kikulink-core.exe --cli` (uso básico: [Modo CLI](usage#cli-mode)). `-h` muestra todas las opciones.

| Opción | Descripción |
|:-------|:------------|
| `-d <addr>` | Dirección Bluetooth de los auriculares / del receptor (`AA:BB:CC:DD:EE:FF`; predeterminado: el primer dispositivo de audio emparejado con Windows o Linux) |
| `--device-name <name>` | El nombre del dispositivo, con `-d`, como en un dispositivo guardado |
| `--noise-control <mode>` | Auriculares con control de ruido: cambia a este modo de control de ruido (`off`, `anc`, `transparency`, `adaptive`) en cuanto los auriculares lo admitan |
| `-l` | Mostrar los dispositivos Bluetooth emparejados con Windows o Linux y salir |
| `-u <adapter>` | El adaptador USB que se usa cuando varios tienen WinUSB: ID de instancia, ruta de dispositivo o `VID:PID` (p. ej. `0bda:8771`). En Linux también puede usar el nombre del adaptador en el sistema, como `hci0` |
| `-c <codec>` | `ldac`, `aptxhd`, `aptxll`, `aptx`, `aptxad`, `aac`, `sbcxq`, `sbc`, `lhdcv5`, `opus`, `opus05`, `ssc`, `faststream`, `auto` (predeterminado: `auto`) |
| `-q <mode>` | Calidad: `hq` (Alta, predeterminado); LDAC y LHDC V5 también `sq` (Media) y `mq` (Baja); LHDC V5 también `mhq` (Media-alta); aptX Adaptive también `ll` (Baja latencia). Los demás códecs funcionan como `hq` con cualquier nivel |
| `-a` | ABR (LDAC, LHDC V5 y aptX Adaptive; SBC / SBC XQ: bitpool adaptativo) |
| `--fallback` | Si los auriculares no ofrecen el códec de `-c`, pasar al mejor que ofrezcan, como hace la aplicación, en lugar de detenerse con un error |
| `-m <mode>` | Modo de captura: `loopback` (predeterminado), `virtual`, `app`, `bluetooth` (con `--a2dp-sink`), `pc_link` (consulte [Enlace de audio entre PC](#pc-audio-link)) |
| `--audio-device <id>` | Dispositivo de reproducción para `-m virtual` |
| `--app <exe>` | Archivo del programa para `-m app`, como `spotify.exe` en Windows, `firefox` en Linux o `Music` en macOS |
| `--headset-mic` | Micrófono de los auriculares (consulte [Origen de entrada](usage#input-source)): reproduce el micrófono de los auriculares en `--mic-output`; mientras tanto, un dispositivo clásico suena con calidad de llamada. Con `--le-audio`, usa la configuración de LE Audio que también transporta el micrófono |
| `--mic-output <name>` | El dispositivo de salida en el que se reproduce el micrófono, indicado por parte de su nombre (p. ej. `"CABLE Input"`; predeterminado: la salida predeterminada de Windows), o un archivo `.wav` en el que escribir. En Linux, el valor predeterminado es un dispositivo de entrada llamado [KikuLink Microphone](setup#linux-microphone) |
| `--voice-codec <cvsd\|msbc\|lc3_swb>` | Con `--headset-mic` y un dispositivo clásico: el mejor códec de llamada que se usará (el siguiente inferior si los auriculares no lo admiten; predeterminado: el mejor que admiten ambos lados) |
| `--mic-rate <Hz>` | Con `--headset-mic --le-audio`: la frecuencia de muestreo del micrófono (p. ej. `16000`; si los auriculares no la admiten, se usa la primera que admitan) |
| `--mic-gain <dB>` | Con `--headset-mic`: la ganancia del micrófono (de -12 a 24; predeterminado 0) |
| `--mic-noise-suppression` | Con `--headset-mic`: suprime el ruido del micrófono |
| `--rate <hz>` | Frecuencia de muestreo de captura (predeterminado: 48 kHz, u otra frecuencia que anuncie el dispositivo si no tiene 48 kHz) |
| `--bits <16\|24>` | Profundidad de bits (predeterminado: 24 si el códec la transporta) |
| `--max-packet <bytes>` | Tamaño máximo del paquete multimedia, 679-1679, predeterminado 1005 (consulte [Tamaño máximo del paquete multimedia](#max-packet)) |
| `--sbc-blocks <n>`, `--sbc-subbands <n>`, `--sbc-alloc <method>`, `--sbc-bitpool <n>` | Estructura de las tramas de SBC / SBC XQ: bloques 4/8/12/16 (predeterminado 16), subbandas 4/8 (predeterminado 8), asignación `loudness` (predeterminado) o `snr`, bitpool (predeterminado: según la calidad; por encima de 53 requiere `--unlisted-options`) |
| `--sbc-mode <mode>` | Modo de canal de SBC: `joint_stereo` (predeterminado), `stereo`, `mono` (el canal dual es `-c sbcxq`) |
| `--afh <auto\|off\|6,11>` | Clasificación de canales AFH del host (consulte [Calidad del enlace y AFH](usage#link-quality)) |
| `--remote-sink <host[:port]\|auto>` | Mostrar lo que recibe el receptor par; sin `-d`, transmitir a ese receptor (consulte [Prueba con receptor par](#receiver)) |
| `--scan [seconds]` | Mostrar los dispositivos cercanos y salir (predeterminado: 10 segundos) |
| `--probe` | Guardar en `logs\probe\` las respuestas del adaptador a comandos de lectura y salir, para adaptadores que KikuLink aún no puede usar (consulte [Añadir compatibilidad con chips](chip-support)) |
| `--script <file>`, `--allow-writes` | Ejecutar un script de chip en el adaptador, guardar su informe y salir; `--allow-writes` permite ejecutar las líneas que pueden cambiar el chip (consulte [Añadir compatibilidad con chips](chip-support#chip-scripts)) |
| `-h` | Mostrar la ayuda |
| `--services` | Mostrar los servicios que el dispositivo anuncia por SDP una vez iniciada la transmisión |

### Opciones de LE Audio {#le-audio-cli}

`kikulink-core.exe --cli -h` muestra todas las opciones de LE (consulte [LE Audio](usage#le-audio)):

| Opción | Descripción |
|:-------|:------------|
| `--le-audio -d <dirección>` | Transmitir a un dispositivo LE Audio |
| `--le-device <dirección>` | Añadir otro dispositivo del grupo (el segundo auricular) |
| `--le-scan` | Mostrar los dispositivos LE Audio cercanos |
| `--le-low-latency` / `--le-preset <nombre>` | Elegir la configuración |

### Opciones para desarrollo y pruebas {#cli-dev-options}

Consulte [Compilación](building#emu).

| Opción | Descripción |
|:-------|:------------|
| `--hci-tcp <host:port>` | Un controlador virtual por TCP en lugar del adaptador WinUSB |
| `--adapter-way <way>` | Linux: cómo usar el adaptador: `auto` (predeterminado), `direct` o `system`. Consulte [Instalación](setup#linux-choose-adapter) |
| `--hci-socket <hciN>` | Linux: usar este adaptador, por ejemplo `hci0`, mediante el controlador del sistema, sean cuales sean las demás opciones |
| `--test-tone` | 1 kHz a la izquierda / 1,5 kHz a la derecha en lugar del audio capturado |
| `--duration <s>` | Detenerse tras ese número de segundos |
| `--sessions <n>` | Transmitir n veces seguidas, como Desconectar / Conectar en la aplicación |
| `--restart` | Con `--sessions`: reiniciar Bluetooth entre sesiones |
| `--listen-idle` | Antes de la primera sesión, iniciar Bluetooth y esperar a que los auriculares se conecten por sí solos al PC |
| `--restart-on-link` | Reiniciar la sesión en cuanto su enlace está activo, como ocurre al cambiar un ajuste durante la conexión |
| `--wait-off` | Apagar los auriculares no termina la ejecución |
| `--eq <Hz>:<dB>[:<Q>[:<type>]],...` | El ecualizador activado con estos puntos; tipo `peak`, `lowshelf`, `highshelf`, `highpass` o `lowpass` |
| `--hci-capture <file.pklg>` | Captura HCI de toda la ejecución |
| `--hci-capture-keep <what>` | Lo que conserva la captura: `audio`, `private` (direcciones, nombres, claves, entradas) o `all` |

### Ejecutar sin --cli {#without-cli}

- Sin `--cli`, `kikulink-core.exe` se ejecuta como programa residente y también inicia la ventana.
- `--background` inicia solo el icono de la bandeja. **Iniciar con Windows** lo usa cuando **Iniciar en la bandeja** está activado.
- `--tray` (Linux) inicia solo el icono de la bandeja. Si el icono no aparece en 20 segundos, se abre la ventana. En Linux, **Iniciar en la bandeja** usa `--tray` en lugar de `--background`.
- `kikulink-core.exe --quit` pide a un KikuLink en ejecución que detenga la transmisión y se cierre. Lo usa el instalador.
- `kikulink-core.exe --resync` reinicia el flujo de un KikuLink en ejecución, igual que **Restablecer el retraso del audio**.

## Archivos de configuración {#settings-files}

- KikuLink guarda una entrada por dispositivo en `profiles.json`: el códec del dispositivo, los ajustes de cada códec y su orden de códecs. En ese archivo, la entrada se llama «*dispositivo* | *códec*». La ventana y el menú de la bandeja muestran solo el nombre del dispositivo.
- `settings.json` contiene los ajustes de la aplicación, por ejemplo **Evitar canales Wi-Fi** como `"afh"`.
- **Iniciar con Windows** es el valor `KikuLink` en `HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run`. Sus datos son `"<folder>\kikulink-core.exe"`, seguidos de `--background` si **Iniciar en la bandeja** está activado. Para desactivar el ajuste manualmente, elimine ese valor.
