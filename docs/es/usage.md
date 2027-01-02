---
title: Uso
layout: default
parent: Inicio
nav_order: 2
---

# Uso
{: .no_toc }

## Contenido
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## La ventana

Inicie **BlueCaster** desde el menú Inicio o ejecute `bluecaster.exe`.

Esta página describe BlueCaster en Windows. Algunas cosas funcionan de otra manera en [Linux](#linux) y [macOS](#macos).

El modo de desarrollador añade más pantallas (consulte [Opciones avanzadas y modo de desarrollador](advanced)).

{: .note }
De forma predeterminada, al cerrar la ventana, BlueCaster sigue en la bandeja y la transmisión continúa (consulte [Minimizar y cerrar](#tray-minimize)). La ventana es solo una vista de `bluecaster-core.exe`.

### Inicio {#home}

Inicio muestra una tarjeta por cada dispositivo de audio guardado, con su estado y su batería.

- **Conectar** / **Desconectar**: solo puede haber un dispositivo conectado a la vez. **Conectar** en otro dispositivo cambia a ese dispositivo.
- **Volumen**: el volumen de los auriculares (consulte [Volumen](#volume)). Haga clic en el altavoz para silenciar o quitar el silencio.
- **Códec**: cambie de códec rápidamente, por ejemplo entre uno para juegos y otro para música. El dispositivo se reconecta con el nuevo códec.
  - Al elegir un códec se desactiva la selección automática. Puede volver a activarla en Códecs.
  - Si se usa un códec distinto del que eligió, la línea del códec indica brevemente el motivo, p. ej. **aptX Adaptive (Opus no compatible)**. Después queda una marca de advertencia. Pase el puntero por encima de la marca para ver el motivo.
- **Configuración de los auriculares** (experimental; solo en el modo de desarrollador hasta probarlo con auriculares reales): la configuración de su modelo aparece unos segundos después de que empiece la transmisión.
  - La batería de cada auricular y del estuche.
  - Botones bajo el icono de los auriculares (también en la barra lateral y en el panel desplegable de la bandeja):
    - **Control de ruido**: cada clic pasa al siguiente modo que admite su modelo (**Desactivado**, **Cancelación de ruido**, **Modo Ambiente**, **Adaptativo**), igual que el botón de los auriculares.
    - **Conexión multipunto** (conectar a dos dispositivos a la vez): activa o desactiva la opción. Algunos auriculares se reinician cuando cambia esta opción. Después, la transmisión se vuelve a conectar automáticamente. El mismo interruptor está en **Otros ajustes**, en Dispositivos de audio.
  - El ecualizador propio de los auriculares está en el cuadro de diálogo [Ecualizador](#equalizer).
  - Fabricantes compatibles: Apple (AirPods, Beats), Sony, Samsung, Google (Pixel Buds), Bose, Sennheiser, Nothing, Soundcore, Jabra, 1MORE, Edifier, Audio-Technica, UGREEN, EarFun, SoundPEATS, Moondrop, realme, TOZO, JBL, Bowers & Wilkins, Huawei, Technics, Baseus, Haylou, QCY, Shokz, vivo, Xiaomi (Redmi, POCO) y los modelos más recientes de OnePlus y OPPO. Los datos que se muestran dependen de lo que informe cada modelo.
  - BlueCaster puede reconocer los auriculares de SoundPEATS, EarFun, UGREEN, 1MORE, Moondrop, Technics, Shokz, Baseus y Haylou por su forma de responder. Si el control de ruido no aparece, elija **Siempre** para el fabricante en [Fabricantes](advanced#developer-vendors) y vuelva a conectar los auriculares.
  - BlueCaster encuentra los auriculares QCY mediante Bluetooth LE, así que LE Audio o los audífonos deben estar activados.
  - Cuando otra aplicación de este PC controla los auriculares a través de BlueCaster, esta configuración muestra los valores elegidos en esa aplicación. Para cambiarlos, use esa aplicación. BlueCaster vuelve a tomar el control cuando se cierra esa aplicación.

### Códecs {#codecs}

Los valores predeterminados ofrecen el mejor sonido: a la mayoría de los dispositivos les basta con **Automático**.

#### Tarjetas de códec {#codec-cards}

- Cada dispositivo de audio guardado tiene su propia sección de tarjetas de códec, de mayor a menor calidad de sonido, salvo que cambie el orden.
- **Mostrar solo los códecs compatibles** (activado de forma predeterminada) oculta los códecs que el dispositivo no ofreció en su última conexión. Desactive el interruptor para ver también las tarjetas marcadas como **No compatible**.
- Un dispositivo que nunca se ha conectado (por ejemplo, uno importado de Windows) muestra solo **SBC**, que tienen todos los dispositivos de audio Bluetooth, más el códec que haya elegido para él.
- Los auriculares Huawei y Honor conservan su tarjeta **LDAC**, marcada como **Sin confirmar**, hasta que anuncian LDAC. Puede que estos auriculares solo anuncien LDAC una vez elegido.
- El modo de baja latencia de aptX Adaptive tiene su propia tarjeta, **aptX Adaptive LL**. La selección automática nunca la elige.
- Un dispositivo LE Audio tiene dos tarjetas, **LC3** y **LC3 LL** (consulte [LE Audio](#le-audio)).

#### Selección automática {#auto-select}

**Seleccionar automáticamente el códec compatible de mayor calidad**, en la parte superior de la página, está activado de forma predeterminada y se aplica a todos los dispositivos.

- Cada dispositivo usa el códec de mayor calidad que admite, en este orden: LHDC V5 > LDAC > aptX Adaptive > Opus > aptX HD > aptX > aptX LL > AAC > SBC XQ > SBC.
- La selección automática usa los ajustes predeterminados: calidad alta, 24 bits si el códec los admite y 48 kHz (u otra frecuencia que anuncie el dispositivo, primero 44,1 kHz).
- Mientras la selección automática está activada, BlueCaster conserva el códec elegido de cada dispositivo para más adelante.

#### Elegir un códec {#choosing-a-codec}

Con la selección automática desactivada, haga clic en una tarjeta para elegir el códec de ese dispositivo.

- Un dispositivo que está transmitiendo se reconecta con el nuevo códec. La siguiente elección espera a que el dispositivo termine de reconectarse.
- También puede elegir una tarjeta que el dispositivo no admite. Si el dispositivo rechaza el códec, la conexión se detiene con un error. Elija otra tarjeta o active la selección automática.
- Si el dispositivo deja de ofrecer más tarde un códec que eligió (por ejemplo, porque los auriculares cambiaron a otro códec), BlueCaster usa la primera tarjeta del orden del dispositivo que este admita (consulte [El códec seleccionado no está disponible](#codec-fallback)).

#### Orden de los códecs {#codec-order}

- Arrastre las tarjetas de un dispositivo para ordenar sus códecs a su gusto. Con la selección automática desactivada, también puede pulsar Alt y una tecla de flecha sobre una tarjeta.
- BlueCaster usa la primera tarjeta compatible para la selección automática, para un dispositivo sin códec elegido y en lugar de un códec elegido que el dispositivo no admite.
- BlueCaster solo usa FastStream y SSC si los elige, estén donde estén sus tarjetas.

#### Ajustes de cada códec {#codec-settings}

**...** en una tarjeta abre los ajustes de ese códec. La selección automática nunca los usa.

- Al cambiar un ajuste del códec en uso, el dispositivo se reconecta. Solo **Bitpool** cambia sin reconexión.
- Cada códec conserva sus propios ajustes. aptX Adaptive y aptX Adaptive LL también los conservan por separado.
- Solo se ofrece lo que admite el códec y lo que anunció el dispositivo. Desactive **Mostrar solo las opciones compatibles** para verlo todo, marcado *(no compatible)*. El dispositivo puede rechazar esas opciones adicionales. Al volver a activar el interruptor, todo lo que el dispositivo no anunció vuelve a Automático.
  - Con el interruptor desactivado, el bitpool de SBC y SBC XQ llega hasta 250 en lugar de 53. Así puede probar cómo responde el dispositivo a tasas de bits altas. Si una trama SBC no cabe en un paquete multimedia, BlueCaster reduce el bitpool hasta que quepa. Subir el bitpool por encima de 53 puede hacer que el dispositivo se reconecte.

| Ajuste | Códecs | Opciones |
|:-------|:-------|:---------|
| **Calidad** | LDAC | **Alta** / **Media** / **Baja** (990 / 660 / 330 kbps) |
| | LHDC V5 | **Alta** / **Media-alta** / **Media** / **Baja** (1000 / 900 / 500 / 400 kbps). Atenuada mientras ABR está activado: ABR se mantiene en 400 kbps o menos |
| | aptX Adaptive | **Alta**. **aptX Adaptive LL** usa 265 kbps, 48 kHz, sin ABR (consulte [aptX Adaptive](#aptx-adaptive)) |
| | AAC, Opus, SBC, SBC XQ | Solo **Alta**: la tasa de bits más alta que acepta el dispositivo. ABR o VBR la siguen variando |
| | SSC | Solo **Alta**: 192 kbps, o 584 kbps a 96 kHz (consulte [SSC](advanced#ssc)) |
| | aptX, aptX HD, aptX LL, FastStream | Fija, determinada por el códec |
| **ABR** | LDAC, LHDC V5, aptX Adaptive, SBC, SBC XQ, SSC | Baja la tasa de bits cuando el enlace es débil (consulte [ABR](#abr)). AAC tiene **VBR** en su lugar |
| **Baja latencia** | LHDC V5, en dispositivos que la anuncian | Véase más abajo |
| **Frecuencia de muestreo** | Todos | Solo las frecuencias que anuncia el dispositivo. Automático: 48 kHz o, si no, otra frecuencia anunciada (primero 44,1 kHz). Automático nunca elige 96 kHz, que añade latencia sin una mejora audible (Windows mezcla a 48 kHz) |
| **Profundidad de bits** | LDAC, LHDC V5, SSC | 16 o 24 bits, según lo que anuncie el dispositivo. Automático: 24 bits |
| | aptX HD, aptX Adaptive | 24 bits |
| | Los demás | 16 bits |
| **Bitpool** | SBC, SBC XQ | Un control deslizante con dos tiradores: el máximo es el bitpool en uso y el mínimo, el límite hasta el que puede bajar ABR. **Automático** restablece ambos. SBC XQ llega hasta 47 a 44,1 kHz y hasta 43 a 48 kHz |

Las tasas de bits de AAC y LHDC V5 no superan el máximo que anuncia el dispositivo.

**Baja latencia** de LHDC V5: con ABR desactivado, la tasa de bits empieza en 500 kbps y sube a 900 y después a 1000 kbps mientras la conexión da abasto. Si la conexión deja de dar abasto, la tasa de bits baja por niveles y vuelve a subir tras un tiempo sin problemas.

El modo de desarrollador añade más opciones de códec, como la estructura de las tramas de SBC (consulte [Opciones de códec](advanced#developer-codec-options)).

#### OPPO Hi-Res {#oppo-hi-res}

Los auriculares OPPO pueden transmitir LHDC V5 a una tasa de bits más alta una vez activado Hi-Res.

- Cuando se transmite con LHDC V5 a unos auriculares OPPO que anuncian una tasa de bits máxima, BlueCaster les pide una vez que activen Hi-Res. Esto no se aplica con la calidad **Baja** ni con ABR.
- Los auriculares se reconectan una vez, e Inicio le avisa cuando Hi-Res ha elevado su tasa de bits.
- Si Hi-Res no elevó la tasa de bits, BlueCaster vuelve a desactivarlo.

#### Códecs de llamada {#call-codecs}

Mientras el micrófono de un dispositivo clásico está abierto, las tarjetas muestran los códecs de llamada en lugar de los códecs de música: LC3 (32 kHz), mSBC (16 kHz) y CVSD (8 kHz).

- Con la **selección automática**, el enlace de llamada elige el mejor códec que admiten ambos lados.
- Con la selección automática desactivada, haga clic en una tarjeta para elegir el códec de llamada. Si los auriculares no lo admiten, BlueCaster usa el siguiente inferior.

Mientras el micrófono de un dispositivo LE Audio está abierto, aparece una tarjeta **Micrófono** (LC3, mono). Con la selección automática desactivada, su **...** define la frecuencia de muestreo del micrófono. Al cambiar la frecuencia, el dispositivo se reconecta.

### Dispositivos de audio {#audio-devices}

#### Añadir un dispositivo {#adding-a-device}

1. Ponga los auriculares en modo de emparejamiento.
2. En **Dispositivos de audio**, haga clic en **Añadir un dispositivo** y luego en **Buscar dispositivos**. BlueCaster busca dispositivos cercanos durante 30 segundos.
3. Haga clic en **Añadir** junto al dispositivo. BlueCaster guarda el dispositivo y lo conecta.

- Si la búsqueda no encuentra un dispositivo, escriba su dirección en **Manual:** y haga clic en **Añadir**.
- Los auriculares ven el adaptador con el nombre de su equipo seguido de BlueCaster, p. ej. *Taro-PC (BlueCaster)*.
- Si Windows ya emparejó el dispositivo, BlueCaster pregunta antes. Un emparejamiento hecho a través de este adaptador se puede importar (consulte [Importar emparejamientos de Windows](#import-pairings)).

{: .warning }
Al quitar un dispositivo se borran también sus ajustes y su emparejamiento. Tendrá que volver a emparejar el dispositivo para conectarlo.

#### Origen de salida {#output-source}

- Elija **Predeterminado de Windows**, un dispositivo de salida en **Dispositivos de sonido**, un dispositivo virtual o una aplicación (consulte [Modos de captura](#capture-modes)).
- El origen con el que empieza un dispositivo nuevo depende de los cables instalados (consulte [Cables para el micrófono](#microphone-cables)).
- Al lado de la lista se muestra el formato en que Windows mezcla el dispositivo capturado. El formato se vuelve ámbar cuando los auriculares transmiten en otro formato. La transmisión funciona igualmente, con conversión.

#### Origen de entrada {#input-source}

**Origen de entrada** envía el micrófono de los auriculares a Windows para llamadas y chat de voz.

- BlueCaster reproduce el micrófono en un cable de audio virtual como VB-CABLE.
- La lista nombra cada cable por el lado desde el que graban las aplicaciones (*CABLE Output* en VB-CABLE). Elija ese como micrófono en sus aplicaciones.
- Mientras el dispositivo está conectado, ese cable es el micrófono predeterminado de Windows. Cuando el dispositivo se desconecta, vuelve el micrófono predeterminado anterior.
- **Auto**: abre el micrófono solo mientras una aplicación graba desde él, así que el resto del tiempo la reproducción mantiene su calidad completa.

**Desactivado** y el botón de micrófono de Inicio y del panel desplegable son el mismo ajuste. El botón restaura el modo anterior.

#### Mientras el micrófono está abierto {#microphone-open}

- Un dispositivo clásico reproduce por su conexión de llamada: en mono y con calidad de llamada (CVSD, mSBC o LC3). Al cerrarse el micrófono, el dispositivo vuelve a su códec sin reconectarse.
- Un dispositivo LE Audio sigue reproduciendo LC3. La reproducción usa entonces la frecuencia de muestreo del micrófono, normalmente 32 kHz. El sonido se interrumpe un momento al abrirse o cerrarse el micrófono.
- Algunos auriculares pueden rechazar el micrófono o mostrar una llamada en curso sin que la haya.

En la barra lateral, en Inicio y en el panel desplegable, una línea **Micro:** bajo el códec muestra el códec y la frecuencia del micrófono (*Micro: mSBC 16 kHz*). Un punto rojo indica que el micrófono está abierto.

El botón de micrófono junto a la línea:

| Botón | Significado |
|:------|:------------|
| Borde discontinuo | Auto espera a una aplicación |
| Signo de advertencia | El micrófono no se pudo abrir. Pase el puntero por encima del botón para ver el motivo |

#### Ajustes del micrófono {#microphone-adjustments}

**Ajustes del micrófono**, al final, procesa el micrófono antes de que llegue a las aplicaciones.

| Control | Qué hace |
|:--------|:---------|
| **Ganancia** | De -12 a +24 dB. Un limitador evita que un micrófono amplificado sature |
| **Supresión de ruido** | Elimina el ruido de fondo constante, como un ventilador o un zumbido. Añade unos 20 ms de retardo |
| **Puerta de ruido** | Silencia el micrófono mientras se mantiene por debajo del nivel elegido |
| **Compresor** | Iguala el volumen de su voz: sube lo que suena bajo y atenúa lo que suena fuerte |

La prueba de **Micrófono** en **Diagnóstico** graba el micrófono tal como lo oyen las aplicaciones.

#### Cables para el micrófono {#microphone-cables}

Si hay un cable instalado, el micrófono de un dispositivo nuevo se reproduce en él: primero VB-CABLE y, si no, el Hi-Fi Cable, salvo que el Hi-Fi Cable sea el **Origen de salida** del dispositivo. El micrófono empieza en **Auto**.

| Cables instalados | El sonido viene de | El micrófono se reproduce en |
|:------------------|:-------------------|:-----------------------------|
| Ambos | El Hi-Fi Cable | VB-CABLE |
| Uno | El audio de un monitor o un televisor si lo hay y, si no, la salida predeterminada de Windows | Ese cable |
| Ninguno, con el audio de un monitor o televisor y una tarjeta de sonido | El monitor o televisor | La tarjeta de sonido, en **Desactivado** |
| Ninguno, en los demás casos | La salida predeterminada de Windows | – |

Un dispositivo que solo admite LE Audio empieza siempre con **Predeterminado de Windows**.

*CABLE Input* y *CABLE Output* son los dos extremos de un mismo cable. Por eso, un origen de salida virtual y el micrófono a la vez necesitan dos cables (consulte [Cables virtuales](#virtual-cables)):

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart LR
    apps["Aplicaciones"] --> hifi["Hi-Fi Cable"] --> bc1["BlueCaster"] --> hp["Auriculares"]
    mic["Micrófono de<br>los auriculares"] --> bc2["BlueCaster"] --> vb["VB-CABLE"] --> rec["Aplicaciones que<br>usan el micrófono"]
```

- Si instala un cable más tarde, BlueCaster vuelve a configurar los dispositivos que configuró automáticamente. Un origen de salida o un micrófono que haya elegido usted no se modifica.
- La lista **Origen de entrada** deja fuera el cable que captura BlueCaster, y la lista **Origen de salida** deja fuera el cable en el que se reproduce el micrófono.

Advertencias bajo **Origen de entrada**:

- Los lados de reproducción y de grabación del Hi-Fi Cable funcionan a frecuencias de muestreo distintas en la configuración de sonido de Windows. Si las aplicaciones no oyen nada, ponga ambos a la misma frecuencia.
- El cable del micrófono es la salida predeterminada de Windows. Las aplicaciones oirían la reproducción mezclada con el micrófono.

#### Ecualizador {#equalizer}

**Ecualizador** ajusta el sonido que se envía a un dispositivo con hasta 16 puntos. El ecualizador está desactivado de forma predeterminada. Un ecualizador nuevo empieza con diez puntos planos en las frecuencias estándar de 10 bandas.

| Acción | Cómo |
|:-------|:-----|
| Añadir un punto | Haga doble clic en el gráfico o haga clic en **Añadir punto** |
| Mover un punto | Arrástrelo: a izquierda o derecha cambia la frecuencia; arriba o abajo, la ganancia (±12 dB) |
| Cambiar su ancho (Q) | Gire la rueda del mouse sobre el punto |
| Cambiar su tipo o eliminarlo | Haga clic con el botón derecho en el punto: **Pico**, **Estante de graves**, **Estante de agudos**, **Corte de graves**, **Corte de agudos** |
| Escribir valores exactos | Haga clic en un punto y use los campos bajo el gráfico |
| Usar el teclado | Vaya a un punto con Tab. Las teclas de flecha lo mueven (Mayús: pasos más grandes), Re Pág / Av Pág cambian Q y Supr lo elimina |
| Guardar los puntos en un archivo | **Exportar**: formato Equalizer APO, que también usan AutoEq y muchas otras aplicaciones de ecualización |
| Cargar puntos desde un archivo | **Importar**: sustituye los puntos por un ecualizador paramétrico de Equalizer APO o AutoEq (.txt), con hasta 16 filtros. BlueCaster ajusta la preamplificación por su cuenta |
| Guardar los puntos como preajuste | Escriba un nombre en **Nombre del preajuste** y haga clic en **Guardar preajuste**. Si ya existe un preajuste con ese nombre, se reemplaza |
| Cambiar de preajuste | Elíjalo en **Preajuste**. Los preajustes son los mismos para todos los dispositivos |

- Los cambios se aplican mientras el dispositivo transmite, sin reconectar.
- Para que los realces no saturen, BlueCaster baja el nivel según el realce más alto de la curva. Por eso, al subir una banda se oye más bajo el resto, en lugar de más alta esa banda.

**Ecualizador de los auriculares**, en la parte inferior del cuadro de diálogo, controla el ecualizador propio de los auriculares, con los mismos ajustes preestablecidos y bandas que la aplicación del fabricante. Aparece mientras transmiten unos auriculares compatibles (los fabricantes figuran en [Inicio](#home)).

- La configuración se guarda en los auriculares, así que también se aplica cuando escucha en el teléfono.
- Elija **Personalizado** para mostrar un control deslizante para cada banda.
- El ecualizador de BlueCaster y el de los auriculares se suman. Para hacer ajustes finos en el PC, ponga el ecualizador de los auriculares en un ajuste preestablecido plano.

#### Todos los dispositivos de audio {#all-audio-devices}

**Todos los dispositivos de audio**, encima de la lista, reúne los interruptores que se aplican a todos los dispositivos:

- **Sincronizar volumen de Windows** (consulte [Volumen](#volume))
- **Límite de volumen** (consulte [Volumen](#volume))
- **Controlar la reproducción con los botones del dispositivo de audio** (consulte [Botones de los auriculares](#headphone-buttons))
- **Reconectar automáticamente** (consulte [Tiempos de espera de conexión](#connection-timeouts))
- **Conectar al último dispositivo usado al iniciar** (consulte [Reconexión](#reconnecting))

En el modo de desarrollador, **Todos los dispositivos de audio** también tiene una pestaña **Desarrollador**, donde puede definir cómo BlueCaster reconecta unos auriculares que quedaron fuera de alcance (consulte [Reconectar fuera de alcance](advanced#away-reconnect)).

### Diagnóstico

#### Pestañas y herramientas {#diagnostics-tabs}

| Pestaña o herramienta | Qué muestra |
|:----------------------|:------------|
| **Transmisión** | Durante la transmisión: tasa de bits, paquetes descartados, cola de envío y retardo informado (consulte [Calidad del enlace y AFH](#link-quality)). Con el micrófono de los auriculares abierto, también el enlace de llamada y una tarjeta **Micrófono** |
| **Radio** | Señal, tiempo de radio y canales AFH durante la transmisión. También muestra cuáles de los 79 canales Bluetooth usa el enlace, con los canales Wi-Fi y consejos para mejorar el enlace (consulte [La pestaña Radio](advanced#radio-tab)) |
| **Captura de audio** | Durante la transmisión: el **Origen de salida**, su formato y el audio descartado porque el PC no dio abasto |
| **Detalles del códec** | En el modo de desarrollador, durante la transmisión: la carga útil multimedia y las tramas del códec, y lo que anuncia el dispositivo junto a lo que está en uso |
| **Micrófono** | Prueba el micrófono de los auriculares de un dispositivo clásico: **Grabar** graba hasta 10 segundos y **Reproducir** reproduce la grabación en los auriculares. Aún no es compatible con LE Audio |
| **Flujo de conexión** | Las once etapas del último intento de conexión, cada una marcada como OK, Advertencia o Error |
| **Registro** | El registro en directo, filtrado por nivel, por texto o por el intento actual. **Abrir la carpeta de registros** abre los archivos de registro, que no ocultan nada |
| **Iniciar captura HCI** | Graba el tráfico Bluetooth (consulte [Verificar el flujo multimedia](advanced#verify-stream)) |
| **Copiar diagnóstico** | Un resumen para un informe de errores: versión, sistema operativo, adaptador, dispositivo de audio, flujo, advertencias y el registro reciente |

**Ocultar direcciones Bluetooth** (activado de forma predeterminada) sustituye las direcciones y los nombres de dispositivo por `<addr-1>`, `<device-1>`, etc. También se ocultan los números de serie USB, las rutas de archivo y su nombre de usuario. Los informes de fallos y los textos de error copiados se ocultan de la misma forma.

#### Informar de un problema {#report-a-problem}

1. En **Registro detallado**, elija **Detallado (debug)** o **Todo (trace, 1 hora)**.
2. Reproduzca el problema.
3. En **Paquete de diagnóstico**, haga clic en **Guardar…** y elija si desea incluir las capturas HCI. BlueCaster guarda un único `.zip` con los registros, los informes de fallos, información del sistema, la configuración (nunca las claves de enlace) y el registrador de vuelo HCI.
4. Haga clic en **Informar en GitHub** para abrir un nuevo informe de errores con la información de diagnóstico ya rellenada. Arrastre el paquete al informe.

- El nivel debug permanece activado 24 horas, también tras reiniciar, y después se desactiva automáticamente.
- Los paquetes se guardan en `logs\bundles\` de la carpeta de configuración. Se conservan los 3 más recientes.

{: .note }
Deje las capturas HCI desactivadas salvo que se las hayan pedido. Las capturas HCI del paquete no contienen audio, direcciones Bluetooth, nombres de dispositivos ni claves de emparejamiento. Si incluye las capturas HCI y ha usado **Leer datos del chip** en el modo de desarrollador, el paquete también contiene ese informe, con la dirección del adaptador.

#### Registro continuo {#always-recorded}

BlueCaster también registra algunos datos de forma continua, para que se pueda investigar incluso un problema que ocurrió una sola vez:

- **Registrador de vuelo HCI**: los últimos minutos de tráfico Bluetooth, sin las claves de emparejamiento. Se guardan en `logs\hci\` cuando falla una transmisión o se pierde una conexión. Se conservan los 10 archivos más recientes.
- **Informes de fallos**: un archivo de texto en `logs\crash\` y, en Windows, también un minivolcado. Se conservan los 5 más recientes de cada programa.
- **Registros**: el registro de un día normal ocupa bastante menos de 1 MB, y se conservan 7 días. Con el registro detallado, el archivo de un día contiene como máximo 100 MB de líneas debug.

### Adaptador

#### Lista de adaptadores {#adapter-list}

- **Controlador** es **Controlador original** (el que instaló Windows o el fabricante) o **WinUSB** (el que usa BlueCaster).
- La mayoría de los adaptadores muestran su dirección y su versión de Bluetooth cuando el Bluetooth de Windows o BlueCaster ya los ha usado. Los adaptadores Realtek muestran su dirección desde el principio.

#### Controlador y firmware {#adapter-driver-firmware}

- **Reemplazar por el controlador WinUSB** / **Restaurar el controlador original** (consulte [Instalación](setup#winusb)). Windows pide permiso de administrador cada vez.
- Al restaurar, BlueCaster pasa también a Windows sus emparejamientos más recientes de los dispositivos que Windows había emparejado a través de este adaptador. Así, esos dispositivos se conectan en Windows sin volver a emparejarlos.
- **Chip Bluetooth** tiene **Descargar firmware**, **Abrir página de descarga** y **Abrir carpeta de firmware** (consulte [Firmware](setup#firmware)). Los adaptadores de otros fabricantes muestran de dónde viene su firmware, como **Del controlador de MediaTek** o **No necesario**.
- Un adaptador Realtek cuyo firmware procede del controlador de Windows de Realtek muestra **Usar firmware personalizado**. **Usar el firmware del controlador** deshace el cambio.

{: .note }
**Limitación:** al restaurar no se pasan las claves LE a Windows. Un dispositivo que Windows usa por LE (LE Audio) tendrá que volver a emparejarse en Windows. El modo de desarrollador permite intentar copiar las claves LE (consulte [Depuración](advanced#developer-debug)).

#### Adaptadores que BlueCaster no puede usar {#unsupported-adapters}

Un adaptador que BlueCaster no puede usar (algunos modelos de MediaTek, Qualcomm y Realtek) conserva su controlador. Sus botones de WinUSB y de firmware aparecen desactivados. Con **Herramientas del chip y adaptadores no compatibles** activado en **Herramientas > Elegir herramientas**, puede asignarle WinUSB de todos modos y leer los datos del chip para un informe (consulte [Chip](advanced#developer-chip)).

#### Bluetooth y Wi-Fi {#adapter-bluetooth-wifi}

- **Evitar canales Wi-Fi**, en la pestaña **Radio**: Automático, Desactivado o Manual (consulte [Evitar canales Wi-Fi](#avoid-wifi)).
- **Pila Bluetooth**: el estado de Bluetooth, y **Reiniciar Bluetooth**.

#### Dos adaptadores {#two-adapters}

- Cuando dos adaptadores tienen WinUSB, cada tarjeta muestra **Usar este adaptador**. Bluetooth se reinicia entonces en ese adaptador, y una transmisión activa se vuelve a conectar.
- **Elegir automáticamente** vuelve al primer adaptador encontrado.
- Un adaptador elegido que aún no se usa, por ejemplo porque otro programa lo está usando, aparece como **Elegido**.

### Configuración

| Pestaña | Ajustes |
|:--------|:--------|
| General | Apariencia: Idioma, tema (Sistema / Claro / Oscuro), orden de los dispositivos (Por nombre / Según se añadieron)<br>Inicio: **Iniciar con Windows** e **Iniciar en la bandeja** (consulte [Iniciar con Windows](#autostart)), **Minimizar en la bandeja del sistema** y **Abrir la ventana de la bandeja desde** (consulte [Bandeja y panel desplegable](#tray))<br>Notificaciones: **Notificar cuando se conecta un dispositivo** (activado de forma predeterminada); **Avisar cuando la batería esté baja**: **Por debajo del 20%** (el valor predeterminado), **Por debajo del 10%**, **Por debajo del 5%** o **Nunca**, una vez por conexión<br>**Pedir un informe cuando un dispositivo funcione bien** (activado de forma predeterminada): Inicio pregunta tras 30 minutos de reproducción sin problemas en al menos dos días. El informe se abre en el navegador y no se envía nada hasta que usted lo envíe |
| Atajos | Atajos para **Conectar o desconectar**, **Desconectar**, **Cambiar al siguiente dispositivo**, **Subir el volumen**, **Bajar el volumen**, **Silenciar o activar el micrófono**, **Cambiar el modo del micrófono de los auriculares**, **Activar o desactivar el ecualizador**, **Abrir BlueCaster**, **Abrir o cerrar la ventana de la bandeja** y **Restablecer el retraso del audio** (consulte [Retardo que aumenta](#growing-delay)). |
| Actualizaciones | **Buscar actualizaciones**, **Buscar actualizaciones al iniciar**, **Incluir versiones preliminares al buscar actualizaciones**, **Actualizar ahora** (consulte [Actualizaciones](#updates)) |
| Avanzado | **Mayor prioridad de audio** (Windows, desactivada de forma predeterminada): puede reducir los cortes de audio cuando el PC está muy cargado<br>**Modo de desarrollador** (consulte [Opciones avanzadas y modo de desarrollador](advanced#developer-mode)), **Abrir la carpeta de configuración**, **Ejecutar la configuración inicial**, **Crear copia**, **Restaurar**, **Restablecer todos los ajustes** |

- Los atajos funcionan en todas las aplicaciones, también en los juegos.
- Para asignar un atajo, seleccione su botón y pulse las teclas: Ctrl, Alt, Mayús o Win junto con una letra, un número, F1 a F24, Espacio, una tecla de flecha, Insert, Supr, Inicio, Fin, Re Pág, Av Pág o una tecla del teclado numérico que no sea Entrar. Los números y la tecla decimal del teclado numérico solo funcionan con Bloq Num activado.
- En **Adaptador Bluetooth** hay un atajo para cada una de las dos [opciones del adaptador en el menú de la bandeja](#tray-adapter).
- En **Control de ruido** hay un atajo para cada modo de los auriculares con control de ruido, además de **Siguiente modo** y **Desactivado**. Pulse el atajo de un modo una vez para activar ese modo y otra vez para desactivar el control de ruido. **Siguiente modo** cambia al siguiente modo que admiten los auriculares. Estos atajos aparecen en el modo de desarrollador o cuando los auriculares conectados ofrecen control de ruido.

**Acerca de** muestra la versión, las licencias y el diálogo de los cables de audio virtuales.

### Configuración inicial

El **Asistente de configuración** se abre en el primer inicio, hasta que lo termine u omita una vez. **Configuración > Avanzado > Ejecutar la configuración inicial** lo vuelve a abrir. Consulte [Instalación](setup#first-run).

## Bandeja y panel desplegable {#tray}

- **Haga clic con el botón izquierdo** en el icono de la bandeja para abrir el panel desplegable.
- **Haga clic con el botón derecho** para abrir el menú: **Abrir BlueCaster**, sus dispositivos (haga clic en uno para conectarlo; si hay más de 10, los demás están en **Más dispositivos**), los modos de **Control de ruido** mientras transmite a unos auriculares con control de ruido, **Desconectar** y **Salir**.
- Mientras transmite, el menú también puede mostrar **Volumen** (si los auriculares informan de su volumen), **Micrófono de los auriculares** con sus modos (si **Micrófono para las apps** está configurado), **Ecualizador** (si el dispositivo tiene un [ecualizador](#equalizer) configurado) y **Restablecer el retraso del audio** (consulte [Retardo que aumenta](#growing-delay)).
- En el modo de desarrollador, active **Desarrollador > Funciones > Mostrar el nivel de batería en el icono de la bandeja** para mostrar como número el nivel de batería del dispositivo al que se transmite. Si el dispositivo no informa del nivel de batería, se mantiene el icono de BlueCaster.

### Cambiar el adaptador desde la bandeja {#tray-adapter}

El menú de la bandeja permite pasar el adaptador Bluetooth de BlueCaster a Windows y viceversa:

- **Devolver el adaptador a Windows** detiene la transmisión y permite que Windows vuelva a usar el adaptador.
- **Usar el adaptador con BlueCaster y conectar** recupera el adaptador y conecta el último dispositivo que usó. Esta opción aparece si BlueCaster ya ha usado el adaptador antes. Los dispositivos emparejados con Windows a través del adaptador dejan de funcionar hasta que lo devuelva.

Windows pide permiso de administrador cada vez. Si antes debe decidir algo, se abre en su lugar la pantalla **Adaptador**. Esto ocurre, por ejemplo, cuando hay que quitar un paquete de controladores o cuando un ratón dejaría de funcionar en Windows.

### Dónde se abre el panel desplegable {#flyout-position}

**Configuración > General > Abrir la ventana de la bandeja desde**:

| Opción | El icono de la bandeja abre | El panel desplegable |
|:-------|:----------------------------|:---------------------|
| **Icono de la bandeja** (predeterminado) | El panel desplegable | Se abre desde el icono de la bandeja |
| **Configuración rápida (botón de volumen)** (Windows 11) | La ventana principal | Se abre junto con la Configuración rápida, encima de sus paneles, y se cierra con ellos |
| **Ningún sitio** | La ventana principal | No se abre |

### Minimizar y cerrar {#tray-minimize}

- Con **Configuración > General > Minimizar en la bandeja del sistema** activado (el valor predeterminado), al minimizar o cerrar la ventana solo se oculta en la bandeja. La transmisión continúa.
- Con el ajuste desactivado, la ventana se minimiza en la barra de tareas, y al cerrarla se cierra BlueCaster.
- **Salir** en el menú de la bandeja, o **Configuración > Salir de BlueCaster**, detiene la transmisión, libera el adaptador y cierra BlueCaster por completo.

## Iniciar con Windows {#autostart}

Con **Configuración > General > Iniciar con Windows** activado, BlueCaster se inicia al iniciar sesión y abre la ventana principal. Si también está activado **Iniciar en la bandeja**, solo aparece el icono de la bandeja. Ambas opciones están desactivadas hasta que la [primera configuración](setup#first-run) las active.

## Linux (experimental) {#linux}

La ventana de BlueCaster aún no se ha probado en un escritorio Linux real ni con auriculares reales. Para instalar BlueCaster y preparar el adaptador, consulte [Instalación](setup#linux).

En Linux cambia lo siguiente con respecto a Windows:

- **Abrir la ventana:** Abra BlueCaster desde el menú de aplicaciones. Si no instaló los [paquetes Debian](setup#linux-package), ejecute `target/release/bluecaster` en la carpeta del código fuente. La ventana es compatible con Wayland y X11.
- **Bandeja del sistema:** Si su escritorio tiene una bandeja del sistema, BlueCaster muestra un icono en ella. En GNOME, los iconos de la bandeja necesitan una extensión. Haga clic en el icono para abrir la ventana. En Linux no hay panel desplegable.
- **Al cerrar la ventana:** El audio continúa. Para detener BlueCaster, elija **Configuración > Salir de BlueCaster** o ejecute `bluecaster-core --quit`. Si su escritorio tiene una bandeja del sistema, también puede desactivar **Configuración > General > Minimizar en la bandeja del sistema al cerrar**. Así, BlueCaster se cierra por completo al cerrar la ventana.
- **Inicio automático:** Active **Configuración > General > Abrir al iniciar sesión**. La ventana de BlueCaster se abre cada vez que inicia sesión. Si su escritorio tiene una bandeja del sistema, también puede activar **Iniciar en la bandeja** para que solo aparezca el icono.
- **Origen de salida:** Elija **Predeterminado del sistema**, un dispositivo de sonido, una aplicación o el dispositivo virtual **BlueCaster**. Con el dispositivo virtual, el sonido se oye solo en los auriculares. No necesita un cable virtual. Para capturar el sonido se necesita [PipeWire](setup#linux-sound).
- **Volumen:** **Sincronizar volumen de Windows** se llama **Sincronizar volumen del sistema**.
- **Botones de los auriculares:** Los botones controlan el reproductor que está sonando o el último que usó. El reproductor debe ser compatible con los controles multimedia de su escritorio.
- **Actualizaciones:** BlueCaster avisa cuando hay una versión nueva, pero no puede instalarla. Descargue los paquetes nuevos desde la página de versiones o, si no los hay para su sistema, compílelos. Después, [instale los paquetes](setup#linux-package).
- **Carpeta de configuración:** BlueCaster guarda su configuración en `~/.config/bluecaster`.
- **Controladores:** Linux no necesita ningún controlador, así que BlueCaster no muestra los botones del controlador ni puede importar emparejamientos de Windows.
- **Acceso al adaptador:** En **Adaptador**, elija si BlueCaster usa el adaptador directamente o a través del controlador del sistema. **Automático** muestra su elección entre paréntesis. En [Instalación](setup#linux) se comparan las dos opciones.
- **Micrófono:** Elija **BlueCaster Microphone** como micrófono en su aplicación. El micrófono de los auriculares solo se activa mientras una aplicación está grabando. BlueCaster necesita [acceso directo al adaptador](setup#linux-microphone).
- **Atajos de teclado:** El escritorio debe permitir que las aplicaciones registren atajos, como hacen las versiones actuales de GNOME y KDE Plasma. En otros escritorios, la **Configuración** no tiene la pestaña **Atajos**. Use Super en lugar de Win. Es posible que el escritorio le pida que confirme los atajos. También puede cambiarlos en la configuración del escritorio.

## macOS (experimental) {#macos}

BlueCaster para macOS aún no se ha probado con adaptadores Bluetooth ni auriculares reales. Para empezar, consulte [Instalación](setup#macos).

En un Mac cambia lo siguiente con respecto a Windows:

- **Barra de menús:** BlueCaster tiene un icono en la barra de menús en lugar del icono de la bandeja y el panel desplegable. El menú muestra el estado de la conexión y el nivel de batería. Desde el menú también puede conectar o desconectar un dispositivo, cambiar el volumen, cambiar el modo del micrófono de los auriculares, restablecer el retraso del audio, activar o desactivar el ecualizador, cambiar el control de ruido, abrir BlueCaster o salir de la aplicación.
- **Al cerrar la ventana:** El audio continúa y BlueCaster permanece en el Dock. Haga clic en el icono del Dock para volver a abrir la ventana. Para detener BlueCaster, elija **Salir de BlueCaster** o pulse Cmd+Q.
- **Inicio automático:** Active **Configuración > General > Abrir al iniciar sesión**. La ventana de BlueCaster se abre cada vez que inicia sesión en el Mac.
- **Ajustes:** También puede elegir **BlueCaster > Ajustes…** en la barra de menús o pulsar Cmd+, (coma).
- **Atajos de teclado:** Use Control, Opción y Comando en lugar de Ctrl, Alt y Win.
- **Notificaciones:** macOS le pide permiso cuando BlueCaster va a mostrar la primera notificación. Si no permite las notificaciones, las opciones de notificación no aparecen en **Configuración**. Puede cambiar su elección en **Ajustes del Sistema > Notificaciones**.
- **Origen de salida:** Elija **Predeterminado del sistema**, un dispositivo de sonido, un dispositivo virtual o una aplicación. Una aplicación aparece en la lista cuando ya ha reproducido sonido. Para Safari, elija **com.apple.WebKit.GPU** mientras una página web reproduce sonido. El envío del sonido de una aplicación, o de un dispositivo de salida que también tenga micrófono (como unos auriculares USB con micrófono), aún no se ha probado en un Mac.
- **Micrófono:** Para usar el micrófono de los auriculares en sus aplicaciones, necesita un dispositivo de audio virtual. Consulte [Usar el micrófono de los auriculares](setup#macos-microphone).
- **Volumen:** **Sincronizar volumen de Windows** se llama **Sincronizar volumen del sistema**.
- **Actualizaciones:** BlueCaster avisa cuando hay una versión nueva, pero no puede instalarla. Descargue la nueva versión desde la página de versiones o, si no la hay para macOS, [compílela](building#macos). Después, sustituya la aplicación anterior.
- **Carpeta de configuración:** BlueCaster guarda su configuración en `~/Library/Application Support/BlueCaster`.
- **Controladores:** macOS no necesita ningún controlador, así que BlueCaster no muestra los botones del controlador ni puede importar emparejamientos de Windows.
- **Botones de los auriculares:** Para controlar la reproducción con los botones de reproducción/pausa y de cambio de pista de los auriculares, active **Desarrollador > Funciones > Controlar la reproducción con los botones del dispositivo de audio** en el modo de desarrollador. Esta función aún no se ha probado en un Mac.

## Carpeta de configuración {#settings-folder}

BlueCaster guarda su configuración, los dispositivos guardados, los emparejamientos y los registros en `%AppData%\BlueCaster` (**Configuración > Avanzado > Abrir la carpeta de configuración**). Para usar otra carpeta, por ejemplo una que comparten varias instalaciones de Windows en el mismo equipo:

1. Salga de BlueCaster (**Configuración > Salir de BlueCaster**).
2. Para conservar su configuración actual, copie todo el contenido de `%AppData%\BlueCaster` en la nueva carpeta.
3. Abra **Editar las variables de entorno de esta cuenta** desde el menú Inicio. Agregue una variable llamada `BLUECASTER_CONFIG_DIR` y escriba la carpeta como valor, por ejemplo `D:\BlueCaster`.
4. Cierre la sesión, vuelva a iniciarla e inicie BlueCaster.

- En cada instalación, escriba la ruta tal como la ve esa instalación: las letras de unidad pueden variar.
- Las instalaciones que usan el mismo adaptador Bluetooth también comparten los emparejamientos.

{: .warning }
No ejecute BlueCaster en dos instalaciones con la misma carpeta a la vez.

## Copia de seguridad, restauración y restablecimiento {#backup}

**Configuración > Avanzado > Copia de seguridad** guarda sus ajustes, perfiles, dispositivos guardados y archivos de firmware en un solo archivo .zip.

- **Crear copia**: active **Incluir emparejamientos** para conservar también los emparejamientos de sus auriculares. Las claves de emparejamiento siguen cifradas, así que solo la misma cuenta de usuario puede restaurarlas.
- **Restaurar** reemplaza sus ajustes y dispositivos guardados actuales, y también los emparejamientos si la copia los incluye. Los emparejamientos que no están en la copia se conservan. No se puede restaurar una copia de una versión más reciente de BlueCaster.
- **Restablecer todos los ajustes** elimina sus ajustes, perfiles, dispositivos guardados y emparejamientos. Tendrá que volver a emparejar sus auriculares. Los archivos de firmware, los registros y el controlador del adaptador se conservan.

La transmisión se detiene durante una restauración o un restablecimiento, y BlueCaster se reinicia automáticamente. Los registros no forman parte de una copia de seguridad.

## Modo CLI {#cli-mode}

`bluecaster-core.exe --cli` transmite desde una consola con el mismo núcleo que la ventana.

- Cierre antes BlueCaster (bandeja > **Salir**), porque solo un programa a la vez puede usar el adaptador.
- La CLI no lee los ajustes de los dispositivos guardados. Todo se indica mediante opciones.
- Para ver todas las opciones, también las de pruebas, consulte [Todas las opciones](advanced#all-options).

### Básico

```bash
# Seleccionar automáticamente el mejor códec
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF
```

Ctrl+C detiene la transmisión.

### Selección de códec

```bash
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c ldac      # LDAC
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aptxhd    # aptX HD
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aptxll    # aptX Low Latency
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aptx      # aptX
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aac       # AAC
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c sbc       # SBC
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c lhdcv5    # LHDC V5
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c opus      # Opus (48 kHz, 256 kbps)
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c opus05    # Opus 05 de PipeWire (hacia receptores PipeWire)
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c ssc       # SSC, el códec de Samsung para los Galaxy Buds
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aptxad    # aptX Adaptive (48 kHz; --rate 96000 para 96 kHz)
```

`-c auto` (el valor predeterminado) usa el orden de la selección automática. Si los auriculares no ofrecen el códec solicitado, la CLI se detiene con un error. Añada `--fallback` para usar en su lugar el mejor códec que ofrezcan, como hace la aplicación.

### Calidad

```bash
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c ldac -q hq   # Alta, 990 kbps (predeterminado)
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c ldac -q sq   # Media, 660 kbps
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c ldac -q mq   # Baja, 330 kbps

# LHDC V5: hq 1000 / mhq 900 / sq 500 / mq 400 kbps
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c lhdcv5 -q sq   # Media, 500 kbps

# aptX Adaptive: hq 427 / ll 265 kbps
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aptxad -q ll   # Baja latencia
```

Los demás códecs no tienen ajuste de calidad. Un códec que no tiene el nivel elegido funciona como `hq`.

### ABR (tasa de bits adaptativa) {#abr}

ABR reduce la tasa de bits cuando la conexión Bluetooth es inestable y la vuelve a subir cuando las condiciones mejoran. En la ventana, ABR está en los ajustes de cada códec. En el modo CLI, añada `-a`.

| Códec | Qué hace ABR |
|:------|:-------------|
| LDAC | Cambia entre sus modos de calidad |
| LHDC V5 | Se mantiene entre 160 y 400 kbps. Pasa al nivel más bajo en cuanto la conexión tiene problemas y luego sube un nivel cada 5 s |
| aptX Adaptive | Cambia entre sus niveles dentro de Alta (consulte [aptX Adaptive](#aptx-adaptive)) |
| SSC | Baja de 192 a 128 y luego a 88 kbps (a 96 kHz, de 584 a 291 y luego a 152 kbps) |
| SBC, SBC XQ | Baja el bitpool en 2 y lo sube en 1 cada segundo |

Con SBC, SBC XQ, LHDC V5, aptX Adaptive y SSC, un dispositivo que funciona bien un paso más abajo se queda en ese paso. ABR vuelve a probar un paso desde el que tuvo que bajar al cabo de 10 s, y después tras el doble de tiempo cada vez, hasta 2 minutos.

### Detección de dispositivos

Ponga antes los auriculares en modo de emparejamiento.

```bash
# Dispositivos cercanos, encontrados con el adaptador USB (10 segundos; --scan 20 para más tiempo)
bluecaster-core.exe --cli --scan
```

## Modos de captura {#capture-modes}

El modo de captura decide qué audio llega a los auriculares. Se elige como **Origen de salida** en **Dispositivos de audio**:

| Modo | Qué graba |
|:-----|:----------|
| Predeterminado de Windows | Lo que reproduce el dispositivo de salida predeterminado de Windows: todas las aplicaciones mezcladas |
| Dispositivo virtual | Lo que las aplicaciones reproducen en el dispositivo seleccionado (p. ej., VB-CABLE) |
| Un dispositivo de sonido | Lo que reproduce un dispositivo de salida (altavoces, unos auriculares USB, un televisor, ...) |
| Aplicación | Solo lo que reproduce una aplicación. Requiere Windows 11 o Windows 10 versión 2004 (compilación 19041) o posterior |

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    apps["Aplicaciones"] --> out["Dispositivo de salida<br>(altavoces, televisor HDMI, ...)"]
    apps --> virt["Dispositivo virtual<br>(VB-CABLE, ...)"]
    out --> there["También suena allí"]
    out -.->|"Predeterminado<br>de Windows /<br>un dispositivo de sonido"| bc["BlueCaster"]
    virt -.->|"Dispositivo virtual"| bc
    apps -.->|"Aplicación:<br>una sola aplicación"| bc
    bc --> hp["Auriculares Bluetooth"]
```

{: .note }
Capturar **Predeterminado de Windows** copia el audio, así que el audio también suena en el dispositivo de salida predeterminado. Para oírlo solo en los auriculares Bluetooth, use un dispositivo virtual como VB-CABLE.

### Salida predeterminada de Windows mientras hay conexión {#default-output-while-connected}

Con un dispositivo virtual o un dispositivo de sonido, BlueCaster convierte el dispositivo seleccionado en la salida predeterminada de Windows durante la transmisión. Así, las aplicaciones reproducen en él sin cambiar la configuración de Windows.

- Al detenerse la transmisión, BlueCaster vuelve al dispositivo predeterminado anterior.
- Para mantener su propia salida predeterminada (por ejemplo, con Voicemeeter), desactive la casilla **Predeterminado** junto a la lista **Origen de salida**.
- El dispositivo de comunicación predeterminado (el que usan las aplicaciones de llamadas) no cambia. Para cambiarlo junto con la salida predeterminada, active **Dispositivos de audio > Cambiar el dispositivo de comunicación predeterminado junto con la salida predeterminada**. BlueCaster también lo restablece después, y el micrófono predeterminado sigue siendo el mismo.
- Algunas aplicaciones siguen reproduciendo en el dispositivo anterior hasta que se reinician.
- Si BlueCaster se cierra de forma inesperada, vuelva a cambiar el dispositivo predeterminado en la configuración de Sonido de Windows.

### Cables virtuales {#virtual-cables}

Se recomienda el **Hi-Fi Cable** de VB-Audio para el sonido, porque es el que menos retardo añade. Aparece como *HiFi-Cable & ASIO-Bridge* en [la página de VB-Audio](https://vb-audio.com/Cable/). Para el micrófono de los auriculares se recomienda **VB-CABLE**.

- Mientras falte alguno de los dos cables, **Dispositivos de audio** y la configuración inicial muestran un aviso. El enlace **Más información** del aviso muestra los dos cables.
- **Instalar**, en VB-CABLE, descarga de VB-Audio su paquete de VB-CABLE (1,3 MB) y lo instala sin modificarlo. Si el cable no aparece, reinicie Windows.
- **Descargar**, en el Hi-Fi Cable, abre la página de VB-Audio. El Hi-Fi Cable incluye ASIO Bridge.
- Si un cable sigue apareciendo después de desinstalarlo, reinicie Windows.

{: .note }
Ambos cables son donationware de VB-Audio ([vb-cable.com](https://vb-cable.com/)), y las donaciones van a VB-Audio. En una empresa u otra organización, VB-Audio pide una licencia por instalación ([licencias](https://vb-audio.com/Services/licensing.htm)).

### Dispositivos de sonido {#sound-devices}

Una salida que no usa, como el audio HDMI de un monitor, puede sustituir a un cable virtual.

Si el dispositivo no está disponible al conectar (desenchufado o deshabilitado), BlueCaster envía **Predeterminado de Windows** en su lugar, y el estado de la conexión lo indica.

{: .note }
Con la frecuencia de muestreo en Automático, BlueCaster pide a Windows 48 kHz (u otra frecuencia que anuncien los auriculares), y Windows remuestrea el audio. No hace falta cambiar el **Formato predeterminado** en la configuración de sonido de Windows. Para usar LDAC a 96 kHz, elija 96 kHz en los ajustes del códec.

### Modo exclusivo {#exclusive-mode}

Una aplicación que reproduce en modo exclusivo («WASAPI Exclusive») no pasa por el mezclador de Windows, así que BlueCaster no puede grabar ese audio desde el dispositivo.

- Con un cable virtual, BlueCaster graba en su lugar el lado de grabación del cable (*CABLE Output*), y vuelve a grabar del cable cuando la aplicación lo libera.
- La mayoría de los dispositivos de sonido no tienen lado de grabación. Mientras la aplicación ocupa el dispositivo, los auriculares no reciben audio, e Inicio lo indica.

Para evitarlo, cambie la aplicación al modo compartido, o bien:

1. Abra **Panel de control > Sonido**.
2. En la pestaña **Reproducción**, seleccione el dispositivo y haga clic en **Propiedades**.
3. En la pestaña **Opciones avanzadas**, desactive **Permitir que las aplicaciones tomen el control exclusivo de este dispositivo**.

### Modo Aplicación {#application-mode}

El modo Aplicación envía el audio de una sola aplicación, por ejemplo un reproductor de música, un navegador o una aplicación de efectos.

1. En **Dispositivos de audio**, abra la lista **Origen de salida**. En Aplicación, la lista muestra las aplicaciones que están reproduciendo audio en ese momento.
2. Si su aplicación no aparece, inicie la reproducción en ella y haga clic en **Actualizar**.
3. Elija la aplicación.

- Se incluyen los procesos secundarios de la aplicación, así que también funcionan los navegadores.
- No es necesario que la aplicación esté en ejecución. BlueCaster empieza a enviar audio en cuanto se inicia la aplicación, y la vuelve a capturar cuando se reinicia.
- La aplicación también sigue sonando en su propio dispositivo de salida. Para oírla solo en los auriculares, silencie ese dispositivo de salida. Esto no afecta a lo que captura BlueCaster.
- El control deslizante de la aplicación en el Mezclador de volumen de Windows cambia el nivel que se envía a los auriculares. El volumen general y las teclas de volumen no lo cambian (con **Sincronizar volumen de Windows**, cambian en su lugar el volumen de los auriculares).

{: .warning }
No silencie la aplicación en el Mezclador de volumen de Windows, porque los auriculares también recibirían silencio.

### Volumen {#volume}

Durante la transmisión, el control deslizante **Volumen** de Inicio y del panel desplegable de la bandeja ajusta el volumen en los propios auriculares. Así, el audio conserva toda su resolución.

- El control deslizante necesita el volumen absoluto de AVRCP en los auriculares. Si no, aparece desactivado.
- Con el volumen a 0, BlueCaster envía silencio, porque muchos auriculares siguen sonando débilmente a su volumen más bajo.
- Gire la rueda del mouse sobre el control deslizante para cambiar el volumen en pasos del 2 %.
- El volumen de cada dispositivo se guarda y se restaura cuando el dispositivo se conecta.
- El **Límite de volumen** (en **Dispositivos de audio**) fija el volumen máximo al que pueden sonar los auriculares y altavoces. Con el 100 %, el valor predeterminado, no hay límite. Si el volumen supera el límite, BlueCaster lo baja. Al subir el límite, el volumen no cambia.

#### Sincronizar volumen de Windows {#windows-volume-sync}

**Sincronizar volumen de Windows** (en **Dispositivos de audio**; activado de forma predeterminada) vincula un volumen de Windows con el volumen de los auriculares durante la transmisión:

| Origen de salida | Volumen sincronizado |
|:-----------------|:---------------------|
| **Predeterminado de Windows**, una aplicación | El dispositivo de salida predeterminado |
| Un dispositivo virtual, un dispositivo de sonido | El dispositivo seleccionado |

- Los botones de los auriculares, el control deslizante **Volumen** y el volumen de Windows sincronizado cambian a la vez.
- El audio se reduce una sola vez, en los auriculares.
- Si el volumen sincronizado también cambia el audio capturado, el volumen se aplica dos veces. En ese caso, desactive la sincronización (consulte [Aplicaciones de efectos para todo el sistema](#effects-apps)).
- El silencio no se sincroniza: silenciar el dispositivo de salida deja el PC en silencio, pero no silencia los auriculares.
- Para ver el nuevo volumen en pantalla cuando lo cambia en los auriculares, active **Mostrar el indicador de volumen de Windows al cambiar el volumen en el dispositivo de audio**. BlueCaster envía entonces a Windows la tecla de volumen correspondiente (subir o bajar). El indicador solo aparece cuando el dispositivo sincronizado es el dispositivo de salida predeterminado de Windows. Otros programas que reaccionan a las teclas de volumen también reciben estas teclas.

### Botones de los auriculares {#headphone-buttons}

Los botones de reproducir/pausar, pista siguiente, pista anterior y detener de los auriculares controlan la reproducción en el PC durante la transmisión. BlueCaster los pasa a Windows como teclas multimedia, que llegan a la aplicación que aparece en los controles multimedia de Windows.

- Reproducir y pausar actúan como la tecla Reproducir/Pausar de Windows.
- El avance y el retroceso rápidos no tienen tecla multimedia en Windows. Solo funcionan con auriculares LE Audio, en las aplicaciones que los admiten.
- Para desactivar los botones, por ejemplo si otro programa también responde a las teclas multimedia, use **Dispositivos de audio > Controlar la reproducción con los botones del dispositivo de audio**.
- Los botones necesitan AVRCP, que tienen casi todos los auriculares.

### Aplicaciones de efectos para todo el sistema {#effects-apps}

Una aplicación de efectos para todo el sistema (un ecualizador, un potenciador de sonido, una aplicación de sonido envolvente virtual, ...) suele instalar su propio dispositivo de salida virtual. El origen de salida decide si los auriculares reciben los efectos:

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    apps["Aplicaciones"] --> own["Dispositivo virtual propio<br>de la aplicación de efectos"]
    own --> fx["Aplicación de efectos"]
    fx --> out["Dispositivo de salida<br>de la aplicación de efectos"]
    own -.->|"Dispositivo virtual:<br>antes de los efectos"| bc["BlueCaster"]
    fx -.->|"Aplicación:<br>después de los efectos<br>(recomendado)"| bc
    out -.->|"Dispositivo virtual:<br>después de los efectos"| bc
    bc --> hp["Auriculares Bluetooth"]
```

En versiones de Windows sin modo Aplicación, elija el dispositivo de salida de la aplicación de efectos, p. ej., VB-CABLE configurado como su salida.

- En el modo Aplicación, el dispositivo de salida de la aplicación de efectos solo sirve de destino. Para que el PC no suene, elija una salida que nadie escuche (p. ej., el audio HDMI de un monitor) o silencie ese dispositivo. El dispositivo debe estar habilitado y conectado.
- Si el dispositivo virtual de la aplicación de efectos es la salida predeterminada de Windows, su volumen también reduce lo que recibe la aplicación de efectos. Desactive **Sincronizar volumen de Windows** y use en su lugar el volumen de los auriculares.

#### Por qué BlueCaster no tiene su propio dispositivo de salida virtual {#no-virtual-device}

Para que los auriculares Bluetooth aparezcan como dispositivo de salida de Windows, haría falta un controlador de audio en modo kernel. Un error en un controlador así puede bloquear Windows. Además, Windows solo carga controladores firmados por Microsoft, y esa firma requiere una cuenta de empresa y un certificado caro. El modo Aplicación, o un dispositivo virtual gratuito como VB-CABLE, cubre el mismo caso.

## Comparación de códecs

| Códec | Ideal para | Inconveniente |
|:------|:-----------|:--------------|
| LHDC V5 | La tasa de bits y la frecuencia de muestreo más altas (hasta 1000 kbps, 192 kHz) | Pocos dispositivos; necesita una conexión estable |
| LDAC (HQ) | Máxima calidad de audio en muchos dispositivos Sony y orientados a Android | Mayor latencia; necesita una conexión estable |
| LDAC (ABR) | Calidad + estabilidad | La tasa de bits varía con la conexión |
| aptX Adaptive | Alta calidad con un modo de baja latencia, en dispositivos con chip Qualcomm | La tasa de bits varía con el enlace |
| Opus | Eficiente, buena calidad a 256 kbps | Pocos receptores (Opus A2DP de Android, PipeWire) |
| aptX HD | Alta calidad, compatible con más dispositivos | 529/576 kbps fijos |
| aptX | La mayor compatibilidad entre dispositivos aptX | 16 bits, 352/384 kbps |
| aptX LL | Juegos, vídeo (baja latencia) | Menor calidad de audio (16 bits) |
| AAC | Dispositivos Apple, buena eficiencia | Calidad moderada |
| SSC | Samsung Galaxy Buds | La selección automática nunca lo elige |
| LC3 | Auriculares LE Audio | Necesita un adaptador compatible con LE Audio |
| LC3 LL | Juegos con auriculares LE Audio (baja latencia) | Los cortes son más probables con una conexión débil |
| SBC XQ | Mucho mejor que SBC en cualquier dispositivo cuyo SBC lo permita | Necesita canal dual y bitpool ≥ 29; ~385-552 kbps |
| SBC | Máxima compatibilidad | La menor calidad de audio |

## Familia aptX y aptX Adaptive {#aptx-compatibility}

BlueCaster codifica tres códecs aptX con [libopenaptx](https://github.com/pali/libopenaptx). Para aptX Adaptive, BlueCaster usa el codificador de [AKS-Logic/aptx-adaptive-linux](https://github.com/AKS-Logic/aptx-adaptive-linux) (consulte [Codificador aptX Adaptive](advanced#aptx-adaptive-encoder)).

{: .note }
**¿Solo necesita aptX clásico?** Windows 10 ya admite aptX clásico en su pila Bluetooth integrada, así que para ese códec no necesita BlueCaster.

| Códec | Vendor ID / Codec ID | Encabezado RTP | Estado |
|:------|:---------------------|:---------------|:-------|
| aptX Adaptive | 0x000000D7 / 0x00AD | Sí | Compatible (265-646 kbps, 48 / 96 kHz, 24 bits) |
| aptX HD | 0x000000D7 / 0x0024 | Sí | Compatible (529/576 kbps, entrada de 24 bits) |
| aptX | 0x0000004F / 0x0001 | No | Compatible (352/384 kbps a 44,1/48 kHz) |
| aptX Low Latency | 0x0000000A o 0x000000D7 / 0x0002 | No | Compatible (352/384 kbps) |

### aptX Adaptive {#aptx-adaptive}

{: .note }
aptX Adaptive está confirmado con auriculares reales a 48 kHz y a 96 kHz ([#86](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/86)). [Se agradecen los informes](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/11).

- **Formato**: 48 kHz estéreo, 24 bits. Automático transmite a 48 kHz.
- **96 kHz**: solo en Alta, si lo elige en los ajustes del códec (CLI `--rate 96000`). Los ajustes solo ofrecen 96 kHz para auriculares que lo anuncian (aptX Adaptive R2).
- **Auriculares**: receptores R1 (p. ej. B&W Px7 S2e) y receptores R2.
- **Sin sonido**: si los auriculares se conectan pero no suenan, active **Temporizado por la fuente** en los ajustes del códec (consulte [Temporizado por la fuente](advanced#aptx-adaptive-source-timed)).

| Calidad (**...** / `-q`) | Receptores R1 | Receptores R2 | Paquetes |
|:-------------------------|:--------------|:--------------|:---------|
| Alta (`hq`) | 427 kbps | 427 kbps (96 kHz: 646 kbps) | 12 ms (96 kHz: 8 ms), 656 bytes |
| Baja latencia (`ll`) | 265 kbps | 270 kbps | 10 ms, 348 bytes |

**ABR** baja un nivel (a Estándar y después a Móvil: R1 364 / 318 kbps, R2 270 / 204 kbps) mientras 3 o más paquetes esperan en la cola de envío, y vuelve a subir tras ~3 s sin acumulación. Baja latencia no tiene ABR.

### No hay «recurso» de aptX Adaptive a aptX

Los auriculares anuncian cada códec por separado, así que aptX Adaptive no puede recurrir a aptX clásico dentro del propio códec.

- **Los auriculares también ofrecen aptX clásico**: Automático elige aptX Adaptive, que está por encima. aptX clásico se usa si usted lo elige.
- **Los auriculares solo ofrecen aptX Adaptive**: si elige aptX, BlueCaster pasa al mejor códec que ofrezcan, normalmente el propio aptX Adaptive.

### El códec seleccionado no está disponible {#codec-fallback}

| Dónde | Comportamiento |
|:------|:---------------|
| Aplicación (**Códecs**, selección automática desactivada) | Se conecta con el primer códec del orden del dispositivo que ofrezcan los auriculares. La insignia del códec indica brevemente qué códec se usa en su lugar y por qué |
| CLI (`-c <codec>`) | Se detiene con un error («El dispositivo no admite ...»). Añada `--fallback` para recurrir a otro códec como hace la aplicación, o use `-c auto` |

Por ejemplo, si eligió Opus y los auriculares ofrecen aptX Adaptive, aptX, AAC y SBC, BlueCaster usa aptX Adaptive, no aptX.

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    q{"¿Ofrecen los auriculares<br>el códec elegido?"}
    q -->|"Sí"| use["Se conecta con él"]
    q -->|"No"| how{"¿Cómo se eligió?"}
    how -->|"Aplicación: tarjeta<br>elegida cuando<br>se ofrecía"| fb["Primer códec ofrecido<br>en el orden del dispositivo,<br>como Automático; la insignia<br>del códec indica el motivo"]
    how -->|"Aplicación: tarjeta<br>elegida cuando<br>no se ofrecía"| force["Se pide igualmente;<br>error si se rechaza"]
    how -->|"CLI: -c"| cli["Error<br>(--fallback: como la aplicación)"]
```

### Falta un códec mientras los auriculares están conectados a otro dispositivo {#sep-in-use}

Puede faltar un códec porque los auriculares también están conectados a un teléfono o a otro PC. Un códec con el que se está transmitiendo allí no está disponible hasta que esa transmisión se detenga. Algunos auriculares solo ofrecen códecs de alta resolución mientras hay un único dispositivo conectado. El error indica entonces que hay extremos en uso por otro dispositivo.

1. Desconecte los auriculares del teléfono o del PC, o desactive la conexión doble en la aplicación de los auriculares.
2. Vuelva a conectarlos.

- Un PC cuyo Bluetooth integrado siga emparejado con los auriculares también cuenta como otro dispositivo.
- Los auriculares Sony como los WH-1000XM4 no ofrecen LDAC mientras **Conectar a 2 dispositivos simultáneamente** está activado. Desactívelo en la aplicación Sony Sound Connect. Algunos modelos, como los WH-1000XM6, admiten LDAC junto con multipunto.
- Los auriculares de algunos fabricantes solo ofrecen un códec después de activarlo en la aplicación del fabricante, o solo mientras están conectados a un único dispositivo. Con auriculares de Sony, Soundcore, Nothing, EarFun, Xiaomi, Technics, Audio-Technica, Edifier, Cambridge Audio, UGREEN, Baseus, realme y FiiO, **Inicio** muestra encima de las tarjetas de dispositivos qué aplicación conviene revisar.
- La aplicación de los auriculares necesita su propio enlace, desde el teléfono o desde el Bluetooth integrado de este PC. Mientras ese enlace está activo, los cambios de códec pueden tardar más o fallar. [EncoDeck](works-with) usa en su lugar el propio enlace de BlueCaster.

### Frecuencia de muestreo

aptX, aptX HD y aptX LL solo admiten 44,1 kHz y 48 kHz.

### Comprobar qué ofrecen sus auriculares

Conecte los auriculares, abra **Diagnóstico** y escriba `remote` en el filtro del registro:

```
capability discovery complete (LDAC=false aptX HD=false aptX LL=false aptX=true aptX Adaptive=true SBC=true SBC XQ=true AAC=true LHDC V5=false Opus=false Opus 05=false SSC=false FastStream=false)
```

- `aptX=true`: aptX clásico está disponible, aunque también aparezca `aptX Adaptive=true`.
- `aptX Adaptive=true [not usable]`: los auriculares ofrecen aptX Adaptive sin 48 kHz estéreo, que BlueCaster necesita.
- `remote vendor codec ... - unsupported`: un códec de fabricante que BlueCaster no implementa.

{: .note }
Los archivos de registro de la carpeta de configuración no ocultan nada. Revíselos antes de adjuntar uno a un informe.

## Calidad del enlace y AFH {#link-quality}

**Diagnóstico > Transmisión** muestra lo que envía BlueCaster durante la transmisión. La señal y AFH están en la pestaña **Radio**, y el audio que descartó el PC, en la pestaña **Captura de audio**. Inicio y el panel desplegable de la bandeja resumen la calidad como Buena, Aceptable o Mala, o como PC ocupado cuando el enlace está bien pero el PC ha perdido audio.

| Valor | Significado |
|:------|:------------|
| Paquetes descartados antes del envío | El enlace de radio no daba abasto |
| Audio perdido en la captura | El PC se quedó atrás |
| **Señal respecto al ideal** | El RSSI respecto al rango óptimo del controlador: 0 = bien, negativo = demasiado débil |
| AFH | En cuántos de los 79 canales Bluetooth salta el enlace |

**Copiar diagnóstico** cuenta además los huecos en los que Windows se saltó audio antes de que lo recibiera BlueCaster. Un corte contado ahí no es culpa del enlace.

### Evitar canales Wi-Fi {#avoid-wifi}

Bluetooth evita automáticamente los canales ocupados (AFH), pero solo detecta el Wi-Fi a través de los errores. Por eso BlueCaster indica además al adaptador qué canales debe evitar. Configúrelo en **Adaptador > Radio > Evitar canales Wi-Fi** o con `--afh` en el modo CLI:

| Ajuste | Canales evitados |
|:-------|:-----------------|
| Automático (predeterminado) | Solo el canal Wi-Fi de 2,4 GHz al que está conectado este PC, que se vuelve a comprobar cada 30 segundos. Ninguno en 5 GHz o por cable |
| Desactivado | Ninguno: decide el AFH propio del adaptador |
| Manual, p. ej. `6,11` | Estos canales Wi-Fi (1 a 14) |

- Para las redes que el PC solo detecta, Automático se basa en el AFH propio del adaptador. Evitar el canal de un vecino resta 22 MHz a los saltos de frecuencia y puede empeorar el enlace. Si aun así quiere evitar un canal así, use Manual.
- En Linux, Automático necesita NetworkManager, que usa la mayoría de los escritorios.
- Siempre quedan en uso al menos 20 canales Bluetooth.
- Si evitar canales ayuda o no depende de su entorno. Para medirlo, use la [prueba con receptor par](advanced#receiver).

## Latencia {#latency}

El sonido que oye va por detrás del PC según la suma de varios retardos. La mayor parte está en el dispositivo de audio.

| Dónde | Retardo |
|:------|:--------|
| PC: motor de audio | Período de 10 ms |
| PC: codificador | Rondas de 10 ms |
| PC: tramas del códec | Las tramas de AAC son de 21 ms; los paquetes de LDAC, de unos 5 ms |
| PC: cola de envío | Se mantiene casi vacía con un buen enlace |
| Dispositivo de audio | Almacena el flujo en un búfer para superar los cortes de radio, más con las tasas de bits de LDAC y LHDC V5. Igual que con un teléfono |

### Retardo informado y sincronización labial {#lip-sync}

- **Diagnóstico > Transmisión** muestra el retardo que informa un dispositivo como **Retardo del dispositivo (informado)**. Un dispositivo sin Delay Reporting muestra un guion.
- Android y el Bluetooth propio de Windows retrasan el vídeo en esa cantidad. Con BlueCaster, las aplicaciones reproducen en un cable u otro dispositivo de salida que no conoce el retardo de los auriculares. Por eso, un reproductor de vídeo muestra la imagen adelantada respecto al sonido.
- En un reproductor de vídeo, ajuste el retardo o el desfase de audio al retardo informado, o pruebe valores hasta que la sincronización labial sea correcta.
- Con los juegos no se puede corregir así. Una tasa de bits más baja permite que algunos dispositivos almacenen menos: LDAC Media o Baja, aptX Adaptive LL, aptX LL.

### Retardo que aumenta {#growing-delay}

Algunos auriculares conservan un retardo adicional tras una conexión débil, hasta que se vuelven a conectar.

- BlueCaster descarta el audio que no pudo llegar a los auriculares en 100 ms. Así, el audio que llega tarde provoca un corte breve en vez de un retardo duradero.
- Si una conexión débil pierde gran parte del audio, BlueCaster reinicia el flujo automáticamente en cuanto la conexión se recupera. El sonido se detiene un momento y después los auriculares siguen con su retardo normal.
- El retardo también puede aumentar con una buena conexión al PC, por ejemplo cuando un auricular está lejos del otro. Para eliminar ese retardo, pulse el método abreviado elegido en **Configuración > Atajos > Restablecer el retraso del audio**.

### Límite de la cola de envío {#send-queue-limit}

El modo de desarrollador permite cambiar cuánto tiempo puede esperar un paquete antes de descartarse (consulte [Límite de la cola de envío](advanced#send-queue-limit)).

## Importar emparejamientos de Windows {#import-pairings}

**Importar emparejamientos de Windows**, en el paso de dispositivos de la configuración inicial, toma los emparejamientos que Windows guardó para un adaptador antes de pasarlo a WinUSB. Así, los auriculares emparejados con Windows a través de ese adaptador se conectan a BlueCaster sin volver a emparejarlos.

- El botón aparece cuando Windows emparejó a través del adaptador un dispositivo que BlueCaster no ha guardado.
- Windows pide permiso de administrador, porque solo el sistema puede leer esas claves.
- Los auriculares importados se guardan con los nombres que conoce Windows, listos para conectarse. También se importan sus claves LE, para LE Audio.
- Un dispositivo para el que BlueCaster ya tiene clave conserva la suya.
- Un dispositivo que emparejó Windows no suele estar en modo de emparejamiento, así que la búsqueda no lo muestra. La importación funciona sin el modo de emparejamiento.
- Los emparejamientos que Windows hizo con otro adaptador, como el Bluetooth integrado del PC, no sirven, porque cada emparejamiento pertenece al adaptador.

Las claves de emparejamiento y los servicios que ofrece un dispositivo están en su etiqueta **Servicios** (consulte [Servicios y claves de emparejamiento](advanced#shared-pairing)).

## LE Audio {#le-audio}

BlueCaster también puede transmitir a auriculares LE Audio (LC3), con el volumen de los auriculares, los botones multimedia, los dos auriculares de un par y un modo de baja latencia para auriculares gaming.

{: .warning }
LE Audio funciona con algunos adaptadores, como los que llevan el chip Realtek RTL8761C, Realtek RTL8922A o MediaTek MT7922, pero todavía no es fiable con el MediaTek MT7925 (consulte [Hardware verificado](hardware#bluetooth-adapters)). Para el uso diario, use el audio Bluetooth clásico.

Qué se necesita:

- Un adaptador Bluetooth USB con **Bluetooth 5.2 o posterior que admita canales isócronos (ISO)**, con WinUSB. Un adaptador sin ISO muestra «adapter does not support LE Audio (no ISO buffers)».
- Auriculares compatibles con LE Audio. Algunos necesitan que se active antes LE Audio en su propia aplicación.
- Auriculares vivo: BlueCaster activa una vez el modo de juego para buscar LE Audio. Si no aparece LE Audio, BlueCaster restablece el ajuste anterior del modo de juego.

Cómo usarlo:

1. Busque dispositivos en **Dispositivos de audio**. Los dispositivos LE Audio llevan la etiqueta **LE Audio**, y un par de auriculares aparece como **Conjunto LE Audio**: elija cualquiera de los dos. Los auriculares que también admiten audio clásico aparecen una sola vez.
2. En **Códecs**, elija **LC3** (la predeterminada) o **LC3 LL**: tramas más cortas, para auriculares gaming. Solo se pueden capturar dispositivos de sonido y dispositivos virtuales.
3. **Origen de entrada** envía también el micrófono de los auriculares al PC.
4. En **Dispositivos de audio**, **Intercambiar I/D** intercambia los canales. Con un par de auriculares, **Un solo auricular** establece lo que reproduce un auricular mientras el otro está en su estuche: ambos canales mezclados (el valor predeterminado), el canal izquierdo o el derecho, o su propio lado.

En los auriculares que también admiten audio clásico, el encabezado del dispositivo en **Códecs** establece cómo se conectan:

- **Ambos** (predeterminado): la primera tarjeta decide si el dispositivo se conecta primero por Bluetooth clásico o por LE Audio. Si falla, BlueCaster prueba con la otra opción.
- **Clásico** o **LE Audio**: el dispositivo solo se conecta de esa forma. Códecs muestra solo las tarjetas de esa conexión.

Con un adaptador que no admite LE Audio, todos los dispositivos se conectan por Bluetooth clásico. Cuando BlueCaster ya lo ha detectado, los dispositivos se conectan por Bluetooth clásico de inmediato, sin probar antes LE Audio.

Para la línea de comandos, consulte [Opciones de LE Audio](advanced#le-audio-cli).

## Actualizaciones {#updates}

BlueCaster busca versiones nuevas en GitHub Releases, como máximo una vez al día (**Configuración > Actualizaciones > Buscar actualizaciones al iniciar**). **Incluir versiones preliminares al buscar actualizaciones** ofrece también versiones beta.

- **Más tarde** deja la actualización en Configuración hasta que salga la siguiente versión.
- **Actualizar ahora** descarga la actualización firmada. Si hay un dispositivo de audio conectado, BlueCaster espera a que el dispositivo se desconecte. Después, BlueCaster instala la nueva versión y se reinicia automáticamente.
- Una copia portable tiene en su lugar **Abrir la página de descarga**.
- En Linux y macOS, BlueCaster avisa cuando hay una versión nueva, pero no puede instalarla.

## Solución de problemas

Si el sonido se corta o se entrecorta, una conexión falla o la tasa de bits es menor de lo esperado, consulte **[Cortes y problemas de conexión](wireless)**.

### La ventana indica que el núcleo no se está ejecutando

| Mensaje | Solución |
|:--------|:---------|
| «BlueCaster no pudo iniciarse» | Falta el núcleo o no se pudo iniciar. Reinstale BlueCaster o vuelva a extraer el zip portable |
| «Versiones distintas» | La ventana y el núcleo proceden de versiones distintas. Instale la última versión |

### Falla la asignación o la restauración del controlador

- «Se rechazó la solicitud de administrador»: vuelva a hacer clic en el botón y acepte la solicitud.
- «Error al cambiar el controlador»: consulte **Diagnóstico > Registro** para ver los detalles.
- «Para devolver este adaptador a Windows, quita el paquete de controladores del otro programa»: el adaptador se configuró con Zadig y Windows volvió a elegir el controlador de Zadig. En **Adaptador**, haga clic en **Quitar paquete de controladores** en la tarjeta del adaptador.
- «El controlador se restauró, pero Windows usa un solo adaptador Bluetooth a la vez»: otro adaptador Bluetooth está en uso en Windows. Para usar este en su lugar:
  1. Deshabilite el otro adaptador en el Administrador de dispositivos.
  2. Desconecte y vuelva a conectar este.
- Un dispositivo no se conecta en Windows después de que el adaptador vuelva a su controlador: quite el dispositivo en la configuración de Windows y vuelva a emparejarlo.

### El adaptador Bluetooth no responde {#adapter-no-answer}

Si el adaptador sigue sin responder tras un segundo intento, BlueCaster muestra «El adaptador Bluetooth no responde».

1. Desconecte el adaptador y vuelva a conectarlo.
2. Inténtelo de nuevo o haga clic en **Reiniciar Bluetooth**. No hace falta reiniciar BlueCaster.

### Windows no puede leer el adaptador Bluetooth {#adapter-hung}

Si BlueCaster se detiene inesperadamente mientras el adaptador está en uso, el chip del adaptador puede bloquearse. El Administrador de dispositivos muestra entonces «Dispositivo USB desconocido (error de solicitud de descriptor de dispositivo)», y BlueCaster muestra «Windows no puede leer el adaptador Bluetooth». El chip solo se recupera cuando se queda sin alimentación:

- Un adaptador USB: desconéctelo y vuelva a conectarlo.
- Un adaptador integrado: mantenga pulsada **Mayús** mientras elige **Apagar** y vuelva a encender el PC. Al reiniciar, el chip sigue recibiendo alimentación.

### Problemas de emparejamiento tras actualizar

Si emparejó los auriculares con una compilación antigua de BlueCaster y ya no se conectan:

1. Elimine el emparejamiento de BlueCaster en los auriculares (consulte el manual de los auriculares).
2. Vuelva a emparejarlos.

### Tiempos de espera de conexión {#connection-timeouts}

- Si un intento de conexión agota el tiempo de espera, puede volver a intentarlo sin reiniciar BlueCaster.
- Asegúrese de que los auriculares estén encendidos, dentro del alcance y no conectados a otro dispositivo.

#### Reintentos automáticos {#connection-retries}

BlueCaster reintenta una conexión fallida hasta 3 veces. Si los auriculares ya no reconocen el emparejamiento, BlueCaster los vuelve a emparejar. El error indica entonces qué ha ocurrido:

| Mensaje | Significado |
|:--------|:------------|
| El dispositivo no respondió | Apagado, fuera de alcance o no disponible para conexión (si es nuevo: modo de emparejamiento) |
| La conexión se cortó enseguida | Condiciones de radio: vuelva a intentarlo o cambie de sitio el adaptador / el dispositivo |
| El dispositivo cerró la conexión | Ahora no acepta conexiones: se está apagando, se está cargando o está conectado a otro dispositivo |
| Error de autenticación, también tras volver a emparejar | Ponga el dispositivo en modo de emparejamiento, o elimine su entrada de la lista de emparejamientos, y vuelva a intentarlo |

#### La primera conexión {#first-connection}

La primera conexión necesita el modo de emparejamiento. Si aun así falla, puede que los auriculares sigan conectados a un teléfono u otro PC, quizá mediante LE Audio:

1. Desconecte allí los auriculares.
2. Desactive LE Audio en la aplicación de los auriculares, si tiene esa opción.
3. Ponga los auriculares en modo de emparejamiento y vuelva a conectarlos.

En el registro, `signaling connection failed (0x66)` significa que los auriculares conservan la clave de un emparejamiento anterior, por ejemplo con el Bluetooth de Windows. `(0x67)` significa que están ocupados con otro dispositivo.

#### Reconexión {#reconnecting}

- BlueCaster restablece automáticamente una conexión perdida, y también al reanudarse el PC tras la suspensión.
- Si los auriculares quedan fuera de alcance, BlueCaster lo sigue intentando durante unos 9 minutos. Después, los auriculares se vuelven a conectar cuando ellos mismos se conectan al PC.
- BlueCaster vuelve a conectar los auriculares al iniciar sesión en Windows si seguían conectados al apagar o reiniciar el PC. Esto no ocurre después de **Desconectar** o **Salir**.
- Para que BlueCaster conecte los últimos auriculares usados cada vez que se inicia, incluso después de **Desconectar** o **Salir**, active **Dispositivos de audio > Conectar al último dispositivo usado al iniciar**.
- Los auriculares guardados que encienda mientras no se reproduce nada se conectan automáticamente. Los auriculares LE Audio también se conectan en cuanto solicitan la conexión al PC. Los auriculares que se están usando con un teléfono se quedan con el teléfono.
- Desactive **Dispositivos de audio > Reconectar automáticamente** si cambia los auriculares entre el PC y un teléfono apagándolos y encendiéndolos. BlueCaster libera entonces el adaptador tras una conexión perdida. Vuelva a conectar los auriculares con **Conectar** en Inicio.
- Para que BlueCaster no conecte automáticamente un dispositivo concreto, desactive **Conectar automáticamente** para ese dispositivo en **Dispositivos de audio**. BlueCaster solo lo conectará cuando haga clic en **Conectar**, y no al iniciarse, tras la suspensión, tras una conexión perdida ni al encender el dispositivo. Los demás dispositivos se seguirán conectando automáticamente.
