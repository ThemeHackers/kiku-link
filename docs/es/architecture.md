---
title: Arquitectura
layout: default
parent: Inicio
nav_order: 4
---

# Arquitectura
{: .no_toc }

## Contenido
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Descripción general {#overview}

BlueCaster lleva los códecs Bluetooth de alta calidad a Windows. De forma predeterminada, BlueCaster usa el controlador WinUSB que incluye Windows, así que no hace falta instalar un controlador de kernel aparte.

- **Códecs**: LHDC V5, LDAC, aptX Adaptive, aptX HD, aptX Low Latency, aptX, Opus, AAC, SBC XQ y SBC, y LC3 sobre LE Audio.
- **La pila Bluetooth propia de Windows**: solo admite SBC, aptX clásico y AAC (solo en Windows 11) para A2DP. BlueCaster añade los demás.
- **Transporte**: **BTstack + WinUSB** de forma predeterminada. En ese caso, todo el código de BlueCaster se ejecuta en modo de usuario, así que no hace falta firmar controladores.
  - Un controlador de kernel propio de BlueCaster para el adaptador está en desarrollo como opción experimental del modo de desarrollador. Este controlador sustituye a WinUSB. Consulte la [nota para desarrolladores](../driver-method-dev).
- **Lenguaje**: BlueCaster está escrito en Rust desde la versión 2.0.
  - Las bibliotecas en C que no se pueden sustituir (BTstack y los codificadores de los códecs) se compilan desde el código fuente y se llaman a través de pequeños crates FFI.
  - Todo lo demás es Rust, incluido el codificador SBC.

## Procesos {#processes}

BlueCaster se ejecuta como hasta tres programas:

| Programa | Se ejecuta | Función |
|:--------|:-----|:-----|
| `bluecaster-core.exe` | Mientras BlueCaster está en ejecución (lo inician la ventana, el menú Inicio o **Iniciar con Windows**) | Bluetooth, captura y codificación del audio, perfiles y configuración, el icono de la bandeja y su menú, el servidor IPC. `--cli` ejecuta el mismo núcleo desde una consola |
| `bluecaster.exe` | Solo mientras hay una ventana abierta (se cierra 3 minutos después de cerrar la última) | La ventana principal y el panel desplegable de la bandeja (Rust, GPUI). No guarda ningún estado propio |
| `bluecaster-driver.exe` | Brevemente, con derechos de administrador (UAC), para un cambio de controlador o una importación de claves | Asigna WinUSB (o el controlador propio de BlueCaster, experimental) a un adaptador, restaura el controlador anterior del adaptador o lee las claves de enlace que el Bluetooth de Windows guarda para un adaptador (`windows-keys`), y se cierra. También administra los cables del controlador de audio virtual propio de BlueCaster ([`audio-cable`](../virtual-audio-driver-dev#commands-of-bluecasters-helper), experimental) |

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
    ui["bluecaster.exe:<br>ventana y panel desplegable<br>de la bandeja<br>(GPUI)"]
    src["Audio de Windows:<br>loopback del sistema /<br>dispositivo virtual /<br>una aplicación"]
    subgraph core["bluecaster-core.exe"]
        ctl["Menú de la bandeja /<br>servidor IPC / CLI (--cli)"] --> svc["Servicio del núcleo:<br>máquina de estados de la conexión,<br>selección de códec, perfiles,<br>reconexión"]
        svc --> cap["Captura WASAPI"]
        cap -- PCM --> enc["Canal de codificación"]
        enc --> bt["BTstack"]
    end
    ui <-->|"canalización con nombre<br>por usuario"| ctl
    src --> cap
    bt -->|"WinUSB (nusb)"| usb["Adaptador Bluetooth USB<br>(controlador WinUSB)"]
    usb -. Bluetooth .-> hp["Auriculares / altavoces"]
    svc -->|UAC| drv["bluecaster-driver.exe (elevado):<br>asignar / restaurar el controlador del adaptador,<br>leer las claves de enlace de Windows"]
    drv -->|SetupAPI| usb
```

- **El núcleo no es un servicio de Windows.**
  - El núcleo es un proceso normal del usuario que ha iniciado sesión, porque el loopback de WASAPI captura el audio de la sesión de ese usuario.
  - Un mutex por sesión permite una sola instancia. Si se vuelve a iniciar el núcleo, se abre la ventana.
  - La excepción es el [servicio de BlueCaster](integration#the-service-pipe), un prototipo del modo de desarrollador para usar teclados y ratones Bluetooth en la pantalla de inicio de sesión. El servicio ejecuta el núcleo, y un agente en la sesión del usuario captura y reproduce el audio.
- **La bandeja pertenece al núcleo.**
  - El menú contextual del icono de la bandeja (abrir, dispositivos, acciones de la transmisión y del adaptador, salir) se abre al instante, sin iniciar la ventana.
  - Un clic izquierdo abre el panel desplegable o la ventana principal, según la Configuración.
- **La ventana solo muestra el estado.**
  - La ventana recibe una instantánea del estado del núcleo y después cada cambio.
  - Cerrar la ventana, o que la ventana se bloquee, no detiene el audio.
  - Cerrar la ventana solo la oculta, así que volver a abrirla desde la bandeja es instantáneo.
- **Linux y macOS se diferencian de Windows.**
  - En Linux, el núcleo muestra su icono solo si el escritorio tiene una bandeja del sistema. Al hacer clic en el icono se abre la ventana. Ni el icono ni la ventana se han probado aún en un escritorio Linux real.
  - En Wayland, el escritorio decide si una ventana puede pasar al primer plano. Al hacer clic en el icono, el núcleo pasa a la ventana el permiso del escritorio (un token de activación). Si el escritorio no proporciona ningún token, la ventana puede quedar detrás de otras.
  - En macOS, la ventana tiene un icono en la barra de menús en lugar del icono de la bandeja. En ese sistema, al salir de BlueCaster también se detiene el núcleo.
  - En macOS, el proceso de la ventana muestra las notificaciones del núcleo y registra los atajos de teclado, porque macOS reserva ambas funciones a las aplicaciones. La apertura al iniciar sesión, las notificaciones y los atajos de teclado aún no se han probado en un Mac.
  - `bluecaster-core` sin `--cli` sigue en ejecución, y otros programas controlan el núcleo a través de su socket.
  - Solo un núcleo puede usar el socket. Si se inicia un segundo núcleo, este indica que BlueCaster ya está en ejecución.
  - `bluecaster-core --quit`, Ctrl+C y `SIGTERM` detienen la transmisión, liberan el adaptador y eliminan el socket.
- **La línea de comandos usa el mismo núcleo.** `bluecaster-core.exe --cli` ejecuta el núcleo sin bandeja ni IPC. La prueba con el emulador usa este modo.

## Transporte: BTstack + WinUSB {#transport-btstack--winusb}

BlueCaster prescinde por completo de la pila Bluetooth de Windows y se comunica directamente con un adaptador Bluetooth USB.

- **WinUSB**: el controlador USB genérico firmado por Microsoft.
- **BTstack**: una pila Bluetooth de código disponible (licencia no comercial). BTstack implementa HCI, L2CAP, AVDTP y A2DP en modo de usuario.

**Ventajas**:
- Sin coste de firma de controladores
- No requiere el modo de firma de prueba
- No hay que desactivar el Arranque seguro
- Todo el código se ejecuta en modo de usuario (depuración más sencilla)

**Inconvenientes**:
- Requiere un adaptador Bluetooth USB dedicado (aparte del Bluetooth integrado de Windows)
- Mientras el adaptador usa WinUSB, el Bluetooth propio de Windows no puede usarlo, salvo mediante el [uso compartido con Windows](../shared-radio-dev) (experimental, modo de desarrollador)
- El adaptador USB encuentra los dispositivos con una búsqueda (GAP inquiry), o el usuario escribe a mano la dirección de un dispositivo

**Cómo funciona**:
1. El usuario asigna WinUSB a un adaptador Bluetooth USB, desde la aplicación (**Adaptador > Reemplazar por el controlador WinUSB**, consulte [Asignación del controlador](#driver-assignment)) o con Zadig
2. El crate `hci-transport` abre el adaptador a través de WinUSB con `nusb` y lo conecta a BTstack como su transporte HCI

```mermaid
sequenceDiagram
    participant App as BlueCaster (BTstack)
    participant Ad as Adaptador USB
    participant Sink as Auriculares
    App->>Ad: Apertura mediante WinUSB,<br>reinicio / inicialización HCI
    opt El adaptador necesita firmware
        App->>Ad: Carga del firmware
    end
    App->>Sink: Conexión ACL
    Note over App,Sink: SSP Just Works en la primera conexión<br>(se guarda la clave de enlace)
    App->>Sink: Canal L2CAP, PSM 0x0019<br>(señalización AVDTP)
    App->>Sink: AVDTP DISCOVER / GET_CAPABILITIES
    Sink-->>App: Extremos de transmisión y códecs
    App->>Sink: SET_CONFIGURATION<br>(códec seleccionado), OPEN, START
    loop Durante la transmisión
        App->>Sink: Paquetes multimedia<br>AVDTP sobre L2CAP
    end
```

### Pasos de recuperación de USB {#usb-recovery-steps}

El transporte USB conserva los pasos de recuperación que necesitaron los adaptadores reales en la v1, de modo que la siguiente sesión encuentra un controlador inactivo:

- Restablece las canalizaciones de eventos y ACL al abrir el adaptador
- Reintenta una lectura de eventos fallida
- Aplica un tiempo de espera a los comandos HCI
- Envía HCI Reset al cerrar el adaptador, salvo a un controlador que sigue en su bootloader

### La pila propia de BlueCaster sobre USB {#bluecasters-own-stack-on-usb}

La pila propia de BlueCaster (`bt-stack-host`) usa el mismo transporte USB. Es la única pila fuera de Windows. En Windows, la variable de entorno `BLUECASTER_STACK=rust` selecciona esta pila para el desarrollo.

- **Linux**: El transporte toma el adaptador del controlador Bluetooth del kernel a través de usbfs y, al cerrar, lo devuelve a ese controlador. El micrófono de los auriculares usa transferencias isócronas. La copia de `nusb` incluida en BlueCaster añade compatibilidad con ellas.
- **macOS**: El transporte accede al adaptador a través de IOKit. El micrófono de los auriculares usa transferencias isócronas, como en Linux. El micrófono todavía no se ha probado con un adaptador.
- **Firmware**: `bt-stack` ejecuta los cargadores de chips de `bt-chips` antes de configurar el controlador HCI. `realtek_common` cubre la mayoría de los chips Realtek (RTL8761B y otros). `bt-stack` rechaza los chips Realtek que no tienen cargador.
- **Orden de los paquetes**: Los eventos y los datos ACL llegan por endpoints USB distintos, así que pueden llegar desordenados. `bt-engine` retiene los datos de un enlace nuevo hasta que llega el evento que anuncia ese enlace.
- **LE Audio**: `bt-stack-host` también reproduce LE Audio, transmisiones Auracast y audio para audífonos (ASHA). También incluye la herramienta Receptor LE Audio. Por ahora, esta parte solo se ha ejecutado con el emulador. `bt-engine` usa el identificador (handle) de la transmisión para reconocer los datos ISO que llegan por la canalización bulk.

### La pila propia de BlueCaster sobre el controlador Bluetooth del kernel (Linux) {#bluecasters-own-stack-over-the-kernels-bluetooth-driver-linux}

En esta ruta, el controlador Bluetooth del kernel conserva el adaptador y carga su firmware. BlueCaster intercambia paquetes HCI con el controlador HCI a través de un socket HCI sin procesar en modo de canal de usuario, que da a un solo programa el uso exclusivo del controlador HCI.

- **Programa auxiliar**: Abrir el canal requiere `CAP_NET_ADMIN`. Solo `bluecaster-hci-open` tiene esta capacidad. El núcleo inicia el programa auxiliar con un extremo de un par de sockets como entrada estándar. El programa auxiliar apaga el controlador HCI, abre el canal, renuncia a la capacidad, pasa el socket al núcleo y termina. `hci-open-proto` define los argumentos del programa auxiliar y sus respuestas al núcleo.
- **Firmware**: `bt-stack` omite los cargadores de chips, así que los chips Realtek también funcionan.
- **Paquetes**: Cada lectura y cada escritura lleva un paquete completo. El socket rechaza los paquetes ACL con más de 1023 bytes de datos, así que `bt-engine` mantiene los paquetes dentro de ese límite.
- **No compatible**: Los enlaces de voz. El kernel acepta los paquetes, pero no los envía al adaptador.
- **Devolución**: Cuando el socket se cierra, incluso tras un fallo, el kernel devuelve el controlador HCI al sistema, apagado. En una salida normal, BlueCaster restablece antes el controlador HCI. Tras un fallo, los auriculares conectados siguen conectados hasta que el controlador HCI se vuelve a encender.

El grupo de pruebas `hci-socket` de `bluecaster-emu-test` comprueba esta ruta con un adaptador USB virtual en el kernel. El grupo `usb` usa el mismo adaptador virtual para probar los enlaces de voz sobre usbfs.

### Elección entre las dos rutas (Linux) {#choosing-between-the-two-paths-linux}

`adapter_way`, en `bluecaster-core`, incluye cada adaptador físico una sola vez en la lista y decide cómo abrirlo. Para ello, relaciona cada controlador HCI del kernel con su dispositivo USB mediante el ID de instancia. Un controlador HCI integrado que no está conectado por USB solo puede usar el controlador del kernel.

- **Automática**: BlueCaster abre el adaptador directamente si tiene acceso al dispositivo USB y el chip no necesita firmware. Si el chip necesita firmware, BlueCaster usa el controlador del kernel, que ya lo ha cargado. Los cargadores propios de BlueCaster aún no se han probado en hardware real. Si solo funciona una ruta, BlueCaster usa esa.
- **Forzada**: El ajuste `adapter_way` (`direct` o `system`) o la opción `--adapter-way` seleccionan una ruta. `--hci-socket hci0` omite esta elección y abre ese controlador HCI a través del controlador del kernel.
- **Ninguna ruta funciona**: La lista de adaptadores muestra el motivo, y la transmisión falla al iniciarse con el mismo mensaje.
- **Reconexión del adaptador**: BlueCaster vuelve a elegir cada vez que se inicia la pila. BlueCaster recuerda el adaptador por su ID de instancia, porque el kernel puede asignar otro número al controlador HCI.
- **Descarga de firmware fallida**: BlueCaster comprueba que existan los archivos de firmware antes de elegir una ruta. Si después falla la descarga al chip, BlueCaster no cambia a la otra ruta.

## Estructura de crates {#crate-structure}

El código es un único workspace de Cargo (`Cargo.toml` en la raíz del repositorio).

- **Bibliotecas**: `crates/<layer>/<crate>`, una carpeta por capa.
- **Programas**: `app/src/core`, `app/src/ui`, `app/src/driver` y `app/src/hci-open`.
- El crate `aptx-adaptive`, incluido en el repositorio, es una dependencia por ruta de `codec-aptx-adaptive` y queda fuera del workspace.
- Solo los crates `*-sys` (incluido `win-sys`) y los crates de terceros de `crates/vendored` pueden contener código `unsafe`. La CI comprueba esta regla.

El audio pasa por las capas en este orden: audio → codecs → processing → profiles → stack → transport. Hoy `cargo tree` confirma estas reglas:

- Los crates de transport no dependen de la pila (`btstack-sys`, `bt-host`).
- Los crates de processing tampoco dependen de la pila.
- `vendor-control` tampoco depende de la pila. Solo se comunica con un dispositivo conectado a través de los traits de `link-api`, que implementan ambas pilas.
- `bluecaster-core` también llama a la pila en ejecución solo a través de `bt-api`. `bt-config` contiene la configuración con la que se inicia una pila. Solo `stack.rs` nombra una pila: `bt-host` en Windows, o `bt-stack-host`, la pila propia de BlueCaster. Los archivos de claves están en `bt-store` y la captura HCI, en `bt-hci`.
- La pila no depende de los codificadores ni conoce ningún códec. Una pila recibe sus extremos de transmisión y cada configuración a través de `bt-api` como información de códec sin procesar, y entrega las capacidades de un dispositivo de la misma forma.
- La pila no depende de ningún crate que llame al sistema operativo, ni siquiera de forma indirecta. Al iniciarse, el núcleo entrega a la pila su transporte como el trait `TransportSource` de `bt-hci`.

Las flechas continuas van de un crate a los crates que usa.

```mermaid
flowchart LR
    core["bluecaster-core"] --> api["bt-api / link-api<br>(traits)"]
    vendor["vendor-control"] --> api
    host["bt-host<br>(BTstack)"] -.->|"implementa"| api
    own["bt-stack-host<br>(pila propia)"] -.->|"implementa"| api
    own --> run["bt-stack"]
    run --> eng["bt-engine"] --> proto["bt-proto"]
    host --> mq["media-queue"]
    run --> mq
    pipe["pipeline"] --> mq
    host --> hci["bt-hci<br>(TransportSource)"]
    run --> hci
    usb["hci-transport"] -.->|"implementa"| hci
```

Otras dependencias todavía no siguen este orden. Por ejemplo, `auracast` usa `bt-api`, de `stack`.

El código que llama al sistema operativo se queda en la capa a la que pertenece:

- la capa platform
- los crates de dispositivos de la capa audio (`audio-capture`, `audio-render`, `audio-devices`)
- `pcm-link`, la memoria que dos procesos comparten para el audio
- `hci-transport`, la conexión con el adaptador
- `input-helper`, que pasa a Windows la entrada del teclado y del ratón
- los programas de `app/src` y `ui-host`, que forma parte del programa de la ventana

Los demás crates obtienen lo que necesitan del sistema operativo mediante un hook o un trait. Lo implementa un crate al que pertenece esa parte del sistema. Al iniciarse, `bluecaster-core.exe` entrega al núcleo una implementación de `os-api`, con la que el núcleo configura la mayoría de los hooks (`os_hooks`).

`python tools/check_layers.py` comprueba estas reglas, también en la CI. El script enumera cada excepción con su motivo.

| Carpeta | Crate | Función |
|:--|:--|:--|
| `crates/audio` | `audio-capture` | Captura WASAPI (crate `wasapi`): loopback del sistema, dispositivo virtual, una aplicación (loopback de proceso), el cable virtual propio de BlueCaster; en Linux, captura PipeWire (crate `pipewire`): dispositivo de salida predeterminado, dispositivo de salida propio de BlueCaster, una aplicación; en macOS, captura Core Audio (crate `cpal`): un dispositivo de salida o de entrada, una aplicación; lista de aplicaciones, tono de prueba, reapertura de una fuente que se detuvo (`supervise`) |
| `crates/audio` | `audio-render` | Reproducción: el micrófono del auricular y la música de la herramienta de receptor A2DP en un dispositivo de salida (WASAPI, Core Audio o PipeWire), el dispositivo de micrófono propio de BlueCaster en Linux, archivos WAV, señales de prueba en una segunda salida |
| `crates/audio` | `audio-devices` | Los dispositivos de audio del sistema: listas de dispositivos, dispositivo predeterminado, volumen de salida, volumen por aplicación (Mezclador de volumen, solo en Windows y Linux) |
| `crates/audio` | `audio-driver-proto` | Los mensajes entre la aplicación y el controlador de audio virtual propio de BlueCaster |
| `crates/audio` | `pcm-link` | PCM entre dos procesos: un búfer circular sin bloqueos en memoria compartida y un evento de activación |
| `crates/audio` | `resample` | Convierte la frecuencia de muestreo del audio en transmisión en los sistemas cuya API de audio no lo hace. De banda limitada y apto para ejecutarse en un callback de audio |
| `crates/audio` | `test-signal` | Señales de prueba para mediciones (tono, barrido, ruido, clics) y sus archivos WAV |
| `crates/codecs` | `ldac-sys`, `openaptx-sys`, `fdkaac-sys`, `lhdcv5-sys`, `opus-sys`, `ssc-sys`, `lc3-sys` | Compilan los codificadores en C y los exponen; un crate por biblioteca, para que cada licencia quede separada |
| `crates/codecs` | `ldacdec-sys`, `lhdcv5-dec-sys` | Compilan los decodificadores LDAC y LHDC V5 de la herramienta de receptor A2DP y los exponen |
| `crates/codecs` | `sbc-voice-sys` | Compila los códecs que incluye BTstack, aparte de la pila: el decodificador SBC, el codificador y decodificador mSBC, la ocultación de paquetes perdidos de CVSD |
| `crates/codecs` | `a2dp-caps` | Las identidades de los códecs A2DP y los tipos de la negociación, sin codificadores: la tabla de códecs (`CodecKind`), el formato de Codec Information de SBC y AAC, el trait `Negotiate` con la `Offer` que lee, la configuración, los ajustes del modo de desarrollador |
| `crates/codecs` | `codec-api` | El contrato de los codificadores: el trait `Encoder` con sus tipos de configuración y de error, y el trait `Codec`, que describe un códec; nada propio de un solo códec |
| `crates/codecs` | `codec-sbc`, `codec-aac`, `codec-aptx`, `codec-aptx-adaptive`, `codec-ldac`, `codec-lhdcv5`, `codec-opus`, `codec-ssc`, `codec-lc3`, `codec-g722` | Un crate por familia de códecs: su codificador y, en una familia A2DP, también el código que lee su Codec Information (siempre incluido) y los descriptores de sus códecs (`Codec`). El codificador SBC es un port en Rust del de Bluedroid, también para SBC XQ y FastStream; G.722 está en Rust; los demás codificadores son envoltorios seguros |
| `crates/codecs` | `codec` | El registro: entrega la negociación y el descriptor de cada códec (`codec::negotiation`, `codec::descriptor`), crea su codificador, guarda lo que ofrece un dispositivo (`codec::caps::RemoteCaps`) y elige el códec. Cada familia de códecs tiene una feature que incluye su codificador. Con la feature desactivada, BlueCaster sigue reconociendo el códec en lo que ofrece un dispositivo, pero nunca lo usa |
| `crates/codecs` | `aptx-adaptive` | El codificador aptX Adaptive en Rust (incluido en el repositorio desde AKS-Logic/aptx-adaptive-linux, MIT) |
| `crates/codecs` | `le-game-codec` | Modo juego: el códec de juego de los adaptadores LE Audio para juegos, con codificador y decodificador |
| `crates/codecs` | `a2dp-sink` | La parte receptora de la herramienta de receptor A2DP: desempaqueta y decodifica lo que envía una fuente |
| `crates/processing` | `pipeline` | Búferes circulares de PCM, conversión de formato, mezcla descendente, codificación, cargas útiles multimedia, ritmo de envío, ABR |
| `crates/processing` | `media-queue` | Lleva el audio codificado de los hilos de codificación a la pila: el búfer circular de paquetes multimedia, las colas de SDU de LE Audio, las estadísticas del enlace |
| `crates/processing` | `le-stream` | Lo que comparten los hilos de codificación y el código de LE Audio: la configuración de un flujo (canales, códec y tiempos) y la cola de audio codificado entre ambos |
| `crates/processing` | `multi-output` | Envía una captura a varias salidas: los retardos que las mantienen sincronizadas, un par con una salida para cada oído, el reparto de la tasa de bits |
| `crates/processing` | `chain-api` | El contrato de los módulos de procesamiento de audio: un trait para el procesamiento espacial antes de repartir el audio entre las salidas, otro para el procesamiento de una sola salida y una forma de cambiar los ajustes durante la reproducción |
| `crates/processing` | `spatial-matrix` | El mezclador de matriz (modo de desarrollador), el primer módulo espacial: mezcla los canales de la fuente para cada salida y aplica su retardo, polaridad, ecualizador y filtro de cruce |
| `crates/processing` | `dsp`, `speaker-layout` | Ecualizador, puerta de ruido y limitador; el altavoz de cada canal y la mezcla a estéreo |
| `crates/profiles` | `le-audio` | LE Audio: la lógica sin BTstack ni Windows (números asignados, LTV, PDU de PACS / ASCS, preajustes, los modelos CSIP / VCP / MCP / CCP) |
| `crates/profiles` | `auracast` | Transmisiones Auracast: la configuración y el volumen de una transmisión, 5.1 desde dos adaptadores, el asistente que indica a los receptores que reproduzcan la transmisión |
| `crates/profiles` | `voice-link` | El audio del micrófono del auricular: la captura mezclada a mono para el sentido de subida y los códecs de voz CVSD / mSBC / LC3-SWB sobre cargas SCO. `audio-render` reproduce el micrófono en el dispositivo de salida elegido o, en Linux, lo ofrece a las aplicaciones como dispositivo de entrada |
| `crates/profiles` | `lan-audio` | Enlace de audio entre PC: PCM de un PC a otro por la red local, emparejado y cifrado |
| `crates/profiles` | `hid-types`, `hid-input`, `hid-bridge`, `input-helper` | Teclados y ratones: decodifica los informes HID en eventos de teclas y de ratón. Un proceso auxiliar en la sesión del usuario los pasa a Windows. `hid-types` contiene los tipos de entrada que usa `bt-api`. `hid-bridge` muestra a Windows los mandos y paneles táctiles como dispositivos USB. |
| `crates/profiles` | `link-api` | Cómo se comunica con un dispositivo conectado el código que está por encima de la pila: un trait para cada uno de RFCOMM, L2CAP, GATT y SDP, y sus tipos de datos. `bt-api` también lo incluye todo |
| `crates/profiles` | `vendor-control` | Los protocolos de control propios de los fabricantes de auriculares (control de ruido, ecualizador, multipunto, batería, ajustes de códec) sobre RFCOMM, L2CAP clásico y GATT |
| `crates/stack` | `btstack-sys` | Compila BTstack con `cc` (MSVC), declaraciones FFI escritas a mano y envoltorios seguros, `btstack_config.h`. BTstack solo puede llamarse en el hilo de su bucle de ejecución, algo que garantiza el token `!Send` `Stack` |
| `crates/stack` | `bt-host` | Ejecuta BTstack en su propio hilo, controlado mediante comandos y eventos tipados: GAP, A2DP Source, AVRCP, SDP, canales RFCOMM para el paso directo (`rfcomm.*`), los servicios SDP de un dispositivo, AFH, la ejecución de los cargadores de chips, la lectura de datos del chip y los scripts de chip de `bt-chips`, LE Audio (`le/`) |
| `crates/stack` | `bt-config` | Lo necesario para iniciar una pila, sin la pila: `HostConfig`, el nombre del adaptador, la política de canales AFH, el tiempo de espera de descarte de los paquetes multimedia |
| `crates/stack` | `bt-api` | La API independiente de la pila para el código que está por encima de ella: un trait por función (la transmisión A2DP, el volumen y los botones, el enlace de voz, LE Audio, las difusiones, los audífonos, los teclados y ratones, el emparejamiento, la búsqueda de dispositivos, RFCOMM, L2CAP, GATT, SDP), sus tipos de datos y los extremos de transmisión A2DP como información de códec sin procesar. `bt-host` (`BtHost`) y `bt-stack-host` (`StackHost`) implementan los traits |
| `crates/stack` | `bt-store` | Los archivos de emparejamiento: claves de enlace, vínculos LE, claves LE tomadas de Windows, conjuntos coordinados, la caché GATT y los descriptores HID. La pila los usa mientras está en ejecución, y el núcleo los modifica mientras la pila está detenida |
| `crates/stack` | `bt-stack-host` | La pila propia de BlueCaster detrás de `bt-api`: la política de conexión, las claves de enlace, los eventos y las líneas del registro |
| `crates/stack` | `bt-stack` | Ejecuta `bt-engine` en su propio hilo, con el transporte, la captura HCI, los temporizadores y la cola multimedia. Antes ejecuta los cargadores de chips de `bt-chips`. También ejecuta el sondeo del chip y los scripts de chip |
| `crates/stack` | `bt-engine` | Las máquinas de estados de la pila propia de BlueCaster, sin E/S, hilos ni reloj: HCI, enlaces ACL, L2CAP, SDP, fuente y receptor AVDTP, AVRCP, RFCOMM, HFP, host HID y LE con un cliente GATT, emparejamiento y transmisiones ISO |
| `crates/stack` | `bt-proto` | Codifica y analiza los paquetes Bluetooth para `bt-engine`: HCI, L2CAP, SDP, AVDTP, AVRCP, RFCOMM, HFP, ATT, SMP, RTP. No guarda ningún estado |
| `crates/transport` | `bt-hci` | El contrato entre la pila y sus transportes HCI: paquetes, solicitudes de control USB, el camino de vuelta a la pila; la captura HCI (`.pklg`) |
| `crates/transport` | `hci-transport` | HCI sobre USB («H2») con `nusb` (WinUSB, IOKit en macOS, usbfs en Linux) o a través del controlador de Windows propio de BlueCaster, H4 sobre TCP hacia un controlador virtual (`tools/bluecaster-emu`) y, en Linux, HCI sobre el socket sin procesar que abre `bluecaster-hci-open`. También comparte un adaptador con la pila Bluetooth propia del sistema (`shared`, experimental) |
| `crates/transport` | `bt-chips` | La puesta en marcha del controlador antes de iniciar HCI: los cargadores de chips (`bringup`), la búsqueda del firmware, la lectura de datos del chip y los scripts de chip, la detección de chips |
| `crates/transport` | `hci-socket-sys` | Las llamadas al sistema de Linux que toman un controlador HCI del controlador Bluetooth del kernel: abrir el socket, apagar el controlador HCI, enlazar. Lo usan `bluecaster-hci-open` y el receptor de pruebas `bluecaster-sink` |
| `crates/transport` | `hci-open-proto` | Los argumentos que el núcleo pasa a `bluecaster-hci-open` y las respuestas del programa auxiliar |
| `crates/transport` | `driver-proto` | Los mensajes entre la aplicación y el controlador USB propio de BlueCaster |
| `crates/transport` | `driver-logic` | Lo que el controlador USB propio de BlueCaster decide sin llamar a Windows, para poder probarlo sin el kit de controladores. Solo lo usa ese controlador |
| `crates/transport` | `driver-info` | Lo que Windows sabe de un adaptador USB y de su controlador, como datos simples: el dispositivo con sus identificadores y su estado, los INF de los paquetes de controladores, los paquetes generados por herramientas como Zadig y el controlador instalado. `win-sys` lee los datos; `bt-chips` y el núcleo los utilizan |
| `crates/platform` | `win-sys` | API de Win32 sin biblioteca de Rust: MMCSS, el dispositivo de audio predeterminado (IPolicyConfig), la API WLAN (AFH), las notificaciones de energía, la clave Run, las teclas multimedia, la DACL de la canalización, la elevación, la asignación del controlador WinUSB (SetupAPI) y el Bluetooth propio de Windows (sus radios, dispositivos emparejados y claves de enlace) |
| `crates/platform` | `mac-sys` | API de macOS sin una biblioteca segura de Rust: la planificación de los hilos de audio, el tipo de conexión de un dispositivo de audio, su volumen, el dispositivo predeterminado, los avisos cuando cambian los dispositivos, el reloj compartido, la suspensión y la reactivación, la fuente de alimentación, la versión de macOS, el tiempo de CPU y los hilos del proceso, la desactivación de App Nap para el proceso, los canales Wi-Fi, el icono de la barra de menús, el color de énfasis, las aplicaciones que están grabando, los taps que graban lo que reproduce una aplicación o un dispositivo, las notificaciones de la aplicación, los atajos de teclado que funcionan en todas las aplicaciones y la pulsación de teclas multimedia. Vacío en los demás sistemas |
| `crates/platform` | `linux-sys` | Servicios de Linux sin una biblioteca segura de Rust: aumenta la prioridad de los hilos de audio (con RealtimeKit a través de D-Bus o llamando directamente al kernel) y usa D-Bus para la suspensión y la reactivación, los dispositivos emparejados con el sistema, los reproductores multimedia, las notificaciones del escritorio, el icono de la bandeja y las frecuencias de la Wi-Fi (desde NetworkManager). Vacío en los demás sistemas |
| `crates/platform` | `os-api` | Lo que el núcleo necesita del sistema operativo, con un trait por función (archivos cifrados, adaptadores USB, el Bluetooth propio de Windows, Wi-Fi, energía, información del sistema, el proceso, entrada y nombres), y sus tipos de datos |
| `crates/platform` | `os-host` | Implementa los traits de `os-api`: con `win-sys` en Windows, con `mac-sys` en macOS, y con `linux-sys`, el kernel y D-Bus en Linux |
| `crates/platform` | `ipc` | Los tipos del protocolo compartidos por el núcleo y la ventana (serde; tipos de TypeScript generados con `ts-rs`), la delimitación de los mensajes en tramas y el socket de dominio Unix para Linux y macOS |
| `crates/platform` | `service-trust` | Consulta a Windows sobre el servicio de BlueCaster y comprueba que una canalización pertenece realmente al servicio |
| `crates/platform` | `session-host` | Ejecuta el trabajo ligado a la sesión (listas de dispositivos, captura, reproducción) tras una sola fachada, `SessionHost`, ya sea en el proceso del núcleo o en el agente de sesión (`--session-agent`) a través de una canalización con nombre |
| `crates/platform` | `extern-version` | Comprueba al compilar que cada biblioteca de `extern/` está en el commit indicado en `extern/versions.txt` |
| `crates/app` | `bluecaster-core` (directorio `core`) | La máquina de estados, las reconexiones, suspensión / reanudación, los perfiles, la configuración y la migración desde la v1, la sincronización de volumen, el silencio de la salida, la búsqueda de actualizaciones, la descarga del firmware de Realtek, el cliente de la prueba con receptor, las estadísticas |
| `crates/app` | `ui-model` | La lógica de la ventana sin la ventana: el estado del núcleo tal como lo ve la ventana, las traducciones, el formato y las reglas de las pantallas; un simple `cargo test` lo cubre todo |
| `crates/app` | `ui-host` | El trabajo del proceso de la ventana que no es interfaz: la conexión con el núcleo, las actualizaciones desde la aplicación (firmas comprobadas con `minisign-verify`), el complemento de servicio, el control de instancia única y el registro. Fuera de Windows no hay complemento de servicio, y las actualizaciones se anuncian pero no se instalan |
| `crates/vendored` | `nusb`, `gpui-pre-windows`, `accesskit-windows` | Crates de terceros con cambios de BlueCaster, que sustituyen a sus versiones de crates.io |
| `app/src` | `bluecaster-core-exe` (`app/src/core`) | `bluecaster-core.exe`: núcleo, bandeja (`tray-icon` sobre un bucle de eventos `tao`; D-Bus en Linux), servidor IPC, `--cli` |
| `app/src` | `bluecaster-ui` (`app/src/ui`) | `bluecaster.exe`: las pantallas, los controles y el tema, creados sobre GPUI (`gpui-kit`), y la ventana del panel desplegable de la bandeja. En macOS, la ventana tiene un icono en la barra de menús (`os/macos`) y no hay panel desplegable; `os/windows` y `os/portable` contienen el código que difiere |
| `app/src` | `bluecaster-driver` (`app/src/driver`) | `bluecaster-driver.exe`: el auxiliar elevado. Sus comandos `audio-cable` usan el crate `audio-cables` del espacio de trabajo del controlador de audio (`drivers/bluecaster-audio/cables`) |
| `app/src` | `bluecaster-hci-open` (`app/src/hci-open`) | El programa auxiliar de Linux que toma un controlador HCI del controlador Bluetooth del kernel para el núcleo. Con un adaptador compartido, también abre el nodo de dispositivo del kernel para controladores HCI virtuales |

## Ruta del audio e hilos {#audio-path-and-threads}

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    out["Salida de audio del sistema<br>(loopback / dispositivo virtual / una aplicación)"]
    out --> cap["hilo capture:<br>WASAPI, controlado por eventos<br>(normalmente float32, 44.1–96 kHz)"]
    cap -->|"búfer circular<br>sin bloqueos (PCM)"| enc["hilo encode:<br>conversión, mezcla descendente, codificador,<br>carga útil multimedia + encabezado RTP, ABR"]
    enc -->|"búfer circular sin<br>bloqueos (paquetes)"| stack["hilo bt-runloop: BTstack → AVDTP → L2CAP → HCI"]
    stack --> usb["hci-transport → WinUSB → adaptador Bluetooth USB → radio"]
    usb -.-> hp["Auriculares / altavoces"]
```

| Hilo | Prioridad | Trabajo |
|:-------|:---------|:-----|
| capture | MMCSS "Audio" | Lee WASAPI; rellena con silencio los tramos sin sonido |
| encode | MMCSS "Pro Audio" | Convierte el PCM al formato de entrada del codificador, codifica bloques completos del codificador (el resto espera a la siguiente ronda) y empaqueta las tramas en cargas útiles multimedia, en rondas de unos 10 ms para que los paquetes salgan de forma regular |
| bt-runloop | -- | El bucle de ejecución de BTstack; envía un paquete en cola cada vez que L2CAP puede enviar. Cada vez que se pone un paquete en cola, la cola de envío (64 paquetes) descarta los paquetes que llevan 100 ms (350 ms si el adaptador no descarta paquetes) esperando, empezando por el más antiguo. Solo los paquetes del canal multimedia son descartables (flushable): el adaptador descarta el que no pudo entregar en 100 ms |
| USB | -- | Transferencias WinUSB: tres lecturas en curso en cada canalización IN (eventos, datos ACL), un escritor para los comandos y otro para los datos ACL (hasta 8 transferencias en curso) |
| core | Normal | Máquina de estados, IPC (tokio; las colas del paso directo RFCOMM, por conexión), configuración, estadísticas (4 Hz), búsqueda de actualizaciones |

- **Sin asignaciones ni bloqueos**: una vez que la transmisión está en marcha, la ruta del audio no asigna memoria ni toma ningún bloqueo.
- **Estadísticas**: contadores atómicos que el núcleo lee cuatro veces por segundo.
- **Acceso a BTstack**: BTstack no es seguro entre hilos, así que los demás hilos le envían comandos que se ejecutan en el hilo bt-runloop.

### Prioridad de los hilos en Linux {#thread-priority-on-linux}

La tabla anterior muestra las prioridades en Windows. En Linux, cada hilo de audio solicita una prioridad más alta al iniciarse. `linux-sys` prueba estos métodos en orden y usa el primero que funciona:

1. Una prioridad de tiempo real de RealtimeKit, un servicio del sistema que incluyen la mayoría de los escritorios. RealtimeKit solo funciona para los usuarios que han iniciado sesión en el propio equipo, no a través de SSH.
2. Una prioridad de tiempo real establecida directamente. Funciona para root y para los usuarios cuyo límite (`ulimit -r`) lo permite.
3. Un valor nice de -11 de RealtimeKit.
4. El mismo valor nice establecido directamente, si el límite del usuario (`ulimit -e`) lo permite.

Si todos los métodos fallan, el hilo conserva su prioridad normal. El registro muestra cada resultado una sola vez.

| Hilos | Prioridad de tiempo real |
|:--------|:-------------------|
| Encode, pila Bluetooth, transferencias USB, socket HCI | 20 |
| Capture (solo rellena los tramos sin sonido), tono de prueba, sonido recibido de otro PC | 15 |
| Hilos de red del enlace de audio entre PC | Ninguna, solo un valor nice |

- **El sonido capturado** llega en un hilo de PipeWire. PipeWire establece la prioridad de ese hilo.
- **Hilos descontrolados**: si un hilo de tiempo real usa la CPU durante 150 ms sin pausa, `linux-sys` devuelve todos los hilos de audio de BlueCaster a la prioridad normal. El sonido continúa y el resto del sistema sigue respondiendo.

## Núcleo e IPC {#core-and-ipc}

La ventana se comunica con el núcleo a través de la canalización con nombre del usuario `\\.\pipe\bluecaster-<user SID>`. La DACL de la canalización solo admite a ese usuario. Los mensajes son tramas JSON precedidas de su longitud.

En Linux y macOS, el núcleo intercambia los mismos mensajes a través de un socket de dominio Unix que solo el usuario puede abrir. Consulte la ruta en [Integración (IPC)](integration#socket).

### Secuencia de conexión {#connection-sequence}

La ventana se conecta como cualquier otro cliente. Consulte [Integración (IPC)](integration#handshake) para la negociación inicial, los eventos y las solicitudes.

- Si el núcleo responde `reject`, la ventana indica que los dos programas son de versiones distintas.
- Si a la ventana le falta una revisión, la ventana pide una instantánea nueva.

### Errores, suscripciones y otros clientes {#errors-subscriptions-and-other-clients}

- **Otros programas** usan la misma canalización o el mismo socket; consulte [Integración (IPC)](integration).
- **Los errores** son códigos con parámetros (por ejemplo `adapter.driver_missing`), no textos. La ventana los traduce y muestra la solución junto al mensaje.
- **Los datos de alta frecuencia** (calidad del enlace, el registro) solo se envían mientras una pantalla está suscrita a ellos.

### Máquina de estados de la conexión {#connection-state-machine}

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Connecting: Iniciar
    Connecting --> Streaming: transmisión iniciada
    Connecting --> Idle: detenido
    Connecting --> Error: fallo de inicialización /<br>conexión / códec
    Streaming --> Reconnecting: conexión perdida
    Reconnecting --> Streaming: reconectado
    Reconnecting --> Error: fallo de reconexión
    Reconnecting --> Idle: Detener
    Streaming --> Idle: Detener
    Error --> Connecting: Iniciar de nuevo
```

| Situación | Intentos |
|:----------|:---------|
| Conexión fallida | Hasta 3 |
| Enlace perdido: auriculares fuera de alcance | 3 inmediatos y después 10 más durante unos 9 minutos. Un ajuste del modo de desarrollador cambia los intentos posteriores |
| Enlace perdido: auriculares que se apagaron y se volvieron a conectar | Hasta 3 |
| Enlace perdido tras reiniciar la pila (después de la suspensión, o después de que un adaptador dejara de funcionar) | Hasta 10 |

BlueCaster no intenta conectar con unos auriculares que se apagaron o se cambiaron a otro dispositivo, porque podría quitárselos a un teléfono. En su lugar, BlueCaster espera a que los auriculares se vuelvan a conectar.

Cuando el PC entra en suspensión, el núcleo detiene BTstack sin contar el enlace perdido como un fallo. El núcleo vuelve a conectar cuando el PC se reanuda.

## Asignación del controlador {#driver-assignment}

Windows 8 y posteriores incluyen el controlador WinUSB firmado por Microsoft (`winusb.inf`). `bluecaster-driver.exe` hace lo mismo que «Actualizar controlador > Elegir en una lista > WinUsb Device» del Administrador de dispositivos, mediante SetupAPI:

1. Abre el adaptador por su ID de instancia de dispositivo.
2. Escribe un valor `DeviceInterfaceGUIDs` en sus `Device Parameters`, para que WinUSB registre una interfaz de dispositivo para él.
3. Selecciona el modelo «WinUsb Device» de `%SystemRoot%\INF\winusb.inf` y lo instala con `DiInstallDevice`.
   - El controlador incluido en Windows está firmado, así que no se instala ningún certificado.
   - Zadig / libwdi, en cambio, firman un INF generado con un certificado propio.
4. **Restaurar**: quita el dispositivo (`DiUninstallDevice`) y lo vuelve a enumerar.
   - Windows elige entonces de nuevo su controlador mejor clasificado (normalmente `BthUSB` o el del fabricante).
   - El controlador que tenía antes el adaptador se registra en la carpeta de configuración (`adapters\driver\`) y se compara con el resultado tras la restauración.
   - `restore --records <folder>` restaura todos los adaptadores registrados en una sola ejecución elevada. El desinstalador lo usa después de preguntar al usuario.

**Elevación**:
- El núcleo nunca se ejecuta como administrador.
- Para una asignación o una restauración, el núcleo inicia el auxiliar con una solicitud de UAC (`ShellExecuteEx` "runas") y lee el resultado JSON del auxiliar.
- Enumerar los adaptadores y sus controladores no requiere elevación.

**Controlador propio de BlueCaster** (experimental, modo de desarrollador):
- `assign --method driver` instala en el adaptador el controlador propio de BlueCaster en lugar de WinUSB. Sin `--method`, el auxiliar asigna WinUSB.
- El paquete del controlador debe estar en la carpeta `driver`, junto a `bluecaster-driver.exe`. Ninguna versión incluye todavía el paquete, así que la asignación falla con `driver_package_missing`.
- La **restauración** funciona igual con ambos controladores.
- La [nota para desarrolladores](../driver-method-dev) describe el controlador y su estado actual.

```mermaid
sequenceDiagram
    participant Core as bluecaster-core
    participant Drv as bluecaster-driver (elevado)
    participant Win as Windows (SetupAPI)
    Core->>Drv: inicio con un aviso de UAC
    alt Asignar
        Drv->>Win: DeviceInterfaceGUIDs<br>en Device Parameters
        Drv->>Win: instalar winusb.inf<br>(WinUsb Device)
    else Restaurar
        Drv->>Win: quitar el dispositivo<br>y volver a enumerarlo
        Win->>Win: vuelve a elegir su<br>mejor controlador
    end
    Drv-->>Core: resultado (JSON)
```

## Módulos clave {#key-modules}

### Elección del códec (`codec::caps`) {#codec-choice-codeccaps}

`codec::caps` lee lo que ofrece el dispositivo remoto y decide qué códec, frecuencia de muestreo y calidad se transmiten.

```mermaid
flowchart TD
    mode{"Códec del perfil"} -->|"Automático"| pick["Transmitir con el códec<br>que elige Automático"]
    mode -->|"Un códec concreto"| offers{"¿Ofrece el dispositivo<br>ese códec?"}
    offers -->|"Sí"| use["Transmitir con<br>el códec elegido"]
    offers -->|"No"| forced{"¿Elegido en su tarjeta<br>de todos modos?<br>(codec_forced)"}
    forced -->|"Sí"| use
    forced -->|"No (perfil o --fallback)"| pick
    forced -->|"No (línea de comandos)"| err["Indicar un error"]
```

- **Capacidades del remoto**: analiza los elementos estándar de SBC y AAC y los códecs de fabricante.
  - aptX LL se reconoce con ambos Vendor ID.
  - aptX Adaptive se reconoce en receptores R1 y R2, y solo es utilizable con 48 kHz estéreo.
- **Elección del códec**: Automático toma el códec de mayor calidad de sonido que ofrece el remoto.
  - Un códec elegido en su tarjeta aunque el remoto no lo ofrezca (el `codec_forced` del perfil) se pide igualmente, sin alternativa (`RemoteCaps::forcing`).
  - Un códec cuya tarjeta ofrece más de lo que anuncia el remoto (`unlisted_options`) se configura a partir de `RemoteCaps::unlisted`.
- **Ajuste de selección automática** (`auto_codec`, Códecs > Seleccionar automáticamente el códec compatible de mayor calidad): mientras el ajuste está activado, cada perfil A2DP transmite como Automático, con los ajustes predeterminados de Automático.
  - Un único ajuste para todos los dispositivos desde el esquema 5.
  - El perfil del dispositivo conserva su códec elegido para cuando el ajuste esté desactivado.
- **Orden de códecs**: sigue el orden que el usuario fijó arrastrando las tarjetas del dispositivo (el `codec_order` del perfil; `codec::AutoOrder`, vacío para mayor calidad de sonido primero).
  - El orden se aplica a la elección de Automático y a la alternativa de un códec elegido, también con la selección automática.
  - FastStream, Opus 05 y SSC nunca son la elección de Automático ni una alternativa.
- **Frecuencia de muestreo de la familia aptX**: 44.1 o 48 kHz, entre las que anuncia el remoto. WASAPI remuestrea la captura.
  - aptX Adaptive usa 48 kHz. Usa 96 kHz cuando se eligen 96 kHz, la calidad es Alta y el receptor es R2 y anuncia 96 kHz.
- **Frecuencia de muestreo en Automático** (también con la selección automática): pide 48 kHz. Si el receptor no anuncia 48 kHz, el selector de cada códec toma la mejor frecuencia que anuncia el receptor (issue #86: no la frecuencia más alta que anuncia ni la frecuencia de mezcla de Windows).
- **Calidad**: la calidad del perfil se asigna a los niveles que ofrece el códec (`Quality::for_codec`, issue #86):

  | Códec | Calidades |
  |:------|:----------|
  | LDAC | Alta / Media (`sq`) / Baja (`mq`) |
  | LHDC V5 | Alta / Media-alta (`mhq`) / Media (`sq`) / Baja (`mq`) |
  | aptX Adaptive | Alta / Baja latencia |
  | Todos los demás códecs | Alta (la tasa de bits más alta que acepta el dispositivo) |

  Una calidad que el códec ya no tiene (Estándar / Móvil de aptX Adaptive, los niveles inferiores de AAC) funciona como Alta.
- **Capacidades registradas**: para cada códec que ofreció el dispositivo, `codec::caps` registra lo que anuncia el dispositivo (`KnownCodecs.caps`: frecuencias de muestreo, profundidades de bits, tasa de bits máxima; `RemoteCaps::listed_*`). Los ajustes del códec solo ofrecen entonces esos valores. El rango de bitpool de SBC ya se registraba.

<details markdown="1">
<summary>Actualizar desde las betas de 2.0.2</summary>

Las betas de 2.0.2 tenían un solo orden de códecs para todos los dispositivos, el `auto_order` de settings.json. Ese ajuste ahora se ignora.

</details>

### Host Bluetooth (`bt-host`) {#bluetooth-host-bt-host}

**Responsabilidades**:

- **Pila**
  - Ejecutar BTstack con el transporte HCI USB (o TCP) en su propio hilo
  - Registrar los extremos de transmisión: códecs de fabricante (LDAC, aptX HD, aptX, aptX LL, LHDC V5, FastStream, Opus, Opus 05, aptX Adaptive, SSC) además de SBC (que también usa SBC XQ) y AAC: 12 en total. El límite de BTstack (`MAX_NR_AVDTP_STREAM_ENDPOINTS`) es mayor, para la herramienta de receptor A2DP y para usar más auriculares a la vez
  - Registrar los registros SDP: A2DP Source, AVRCP Controller, AVRCP Target y HFP Audio Gateway (solo para el nivel de batería, mientras ese ajuste está activado)
- **Conexiones**
  - Gestionar el emparejamiento SSP (Just Works, General Bonding; claves de enlace persistentes)
  - Cerrar una conexión semiabierta tras un tiempo de espera de conexión, para que los reintentos funcionen
  - Reintentar una conexión fallida (hasta 3 intentos) y distinguir las causas: sin respuesta, enlace sin datos, el remoto cerró el enlace, autenticación
  - Descartar una clave de enlace que el dispositivo ya no reconoce y volver a emparejar
  - GAP inquiry para la búsqueda de dispositivos
- **Control del audio y calidad del enlace**
  - Volumen absoluto AVRCP y los botones de los auriculares
  - Clasificación de canales AFH del host y lecturas de RSSI / AFH para la vista de calidad del enlace
- **Carga de firmware**
  - Los controladores de chipset de BTstack cargan la mayoría de los chips Realtek, y un archivo `.hcd` de Broadcom desde la carpeta de firmware
  - Los cargadores de `bt-chips` cubren Intel, MediaTek, Qualcomm (incluidos los AR30xx), el parche del controlador de Windows de Broadcom y los chips Realtek cuyo firmware solo está en el controlador de Windows de Realtek (`realtek_btnic`). `bt-host` los ejecuta en su propio hilo
  - La pantalla Adaptador muestra el progreso de la carga mientras se inicia el adaptador
- **Modo de desarrollador**
  - La lectura de datos del chip: lo que un adaptador responde a comandos de lectura estándar, como informe JSON en `logs\probe\`
  - Los scripts de chip: solicitudes escritas como texto, ejecutadas en un adaptador con WinUSB
  - Los servicios SDP que anuncia un dispositivo conectado
- **Captura HCI** (`.pklg`), incluido el establecimiento de la conexión cuando la captura empieza con la conexión ya en curso

**API clave de BTstack utilizadas**:
- `a2dp_source_create_stream_endpoint()` — Registrar los extremos de códec
- `a2dp_source_establish_stream()` — Conectar con el receptor A2DP
- `a2dp_source_set_config_other()` — Configurar un códec específico del fabricante
- `a2dp_source_stream_send_media_payload_rtp()` — Enviar audio codificado con encabezado RTP (LDAC, aptX HD, AAC, SBC, SBC XQ, LHDC V5, Opus)
- `a2dp_source_stream_send_media_packet()` — Enviar paquetes multimedia sin procesar, sin encabezado RTP (aptX, aptX LL, FastStream), o con el encabezado RTP propio de BlueCaster (aptX Adaptive)

### Captura de audio (`audio-capture`) {#audio-capture-audio-capture}

En Windows, `audio-capture` usa Windows Audio Session API:

- **Orígenes**: loopback del sistema del dispositivo de salida predeterminado, loopback de un dispositivo (virtual) elegido, o loopback de proceso de una aplicación y sus procesos secundarios (Windows 10 compilación 19041 o posterior)
- **Formato**: entrega el formato de mezcla del modo compartido del dispositivo (normalmente float32). El pipeline lo convierte para el codificador.
- **Modo Aplicación**: espera a que se inicie la aplicación y vuelve a capturarla tras un reinicio
- **En macOS** (`src/macos/`), captura a través de Core Audio (crate `cpal`). Capturar un dispositivo de salida o una aplicación requiere macOS 14.6 o posterior.
  - El modo Aplicación graba el sonido de los procesos de la aplicación mediante un tap de Core Audio y se adapta cuando se inician o terminan. Los programas auxiliares incluidos en el paquete de la aplicación forman parte de ella.
  - Un dispositivo de salida que también tiene entrada se graba mediante un tap de `mac-sys`, porque `cpal` grabaría el micrófono en su lugar.
  - Ninguno de los dos tipos de tap se ha probado aún en un Mac.
- **En Linux** (`src/linux/`), captura a través de PipeWire (crate `pipewire`).
  - El modo de aplicación conecta todos los flujos de PipeWire de la aplicación a la captura. La aplicación sigue sonando en su propio dispositivo de salida.
  - El loopback del sistema graba el dispositivo de salida predeterminado y sigue al nuevo dispositivo cuando el predeterminado cambia.
  - El dispositivo virtual es el dispositivo de audio virtual propio de BlueCaster (solo altavoz). El dispositivo es el propio flujo de captura, así que solo existe durante una captura y no necesita controlador. El [controlador de Windows](../virtual-audio-driver-dev) con el mismo fin está en desarrollo.
  - PipeWire convierte el sonido a la frecuencia solicitada y entrega float32 en su hilo de tiempo real.
- **Volumen de la aplicación** (`audio-devices`): ajusta el volumen y el silencio de una aplicación en la salida predeterminada, como hace el mezclador de volumen de Windows. En Linux, ajusta el volumen de los flujos de PipeWire de la aplicación en todas las salidas.
  - El volumen de una sesión se aplica a la captura loopback.
  - Esto se mantiene incluso mientras el núcleo silencia esa salida durante una transmisión con Loopback del sistema (`bluecaster-core::mute_output`).

### Reproducción de audio (`audio-render`) {#audio-playback-audio-render}

- **En Windows**, reproduce a través de WASAPI en modo compartido. Windows convierte la frecuencia de muestreo.
- **En macOS** (`src/macos/`), reproduce a través de Core Audio (crate `cpal`) a la frecuencia actual del dispositivo. BlueCaster convierte la frecuencia de muestreo.
- **En Linux** (`src/linux/`), reproduce a través de PipeWire (crate `pipewire`), que convierte la frecuencia de muestreo.
  - Si no se elige un dispositivo, la reproducción sigue al dispositivo de salida predeterminado.
  - El micrófono del auricular tiene su propio dispositivo de entrada, **BlueCaster Microphone**. El dispositivo es el propio flujo de reproducción, así que solo existe mientras el micrófono está activado y no necesita controlador.
  - Mientras ninguna aplicación graba de ese dispositivo, BlueCaster sigue leyendo el sonido del micrófono y lo descarta. Así, una aplicación que empieza a grabar recibe el sonido actual.
  - La reproducción solo se ha probado en una sesión de PipeWire con dispositivos silenciosos, todavía no en un escritorio con tarjeta de sonido.

### Protocolos de fabricante (`vendor-control`) {#vendor-protocols-bluecaster-corevendor}

Algunos auriculares solo ofrecen un códec o una tasa de bits después de que la app del fabricante active un modo a través del servicio RFCOMM propio de los auriculares. El módulo de cada fabricante hace lo mismo a través del enlace de BlueCaster.

Los módulos están en el crate `vendor-control`, que `bluecaster-core` reexporta como `vendor`. El crate también tiene módulos que no cambian ningún códec. Estos módulos se ocupan del control de ruido, el ecualizador, la conexión multipunto o el nivel de batería de AirPods, Samsung, Bose, Sennheiser, Pixel Buds, realme, Xiaomi, 1MORE, TOZO, Jabra, Jieli, Baseus, Haylou, Shokz, JBL y Bowers & Wilkins.

Cómo reconoce un módulo sus auriculares:

- **Registro Device ID**: decide el ID de fabricante que figura en el registro.
- **Sin registro**: los auriculares se consideran del fabricante si anuncian un servicio que solo ofrecen los auriculares de ese fabricante.
- **ID del fabricante del chip en el registro**: con vivo, Sony, Nothing, Soundcore, Edifier, Sennheiser, realme y Xiaomi, el servicio propio de la marca basta, sea cual sea el fabricante que indique el Device ID (`Vendor::service_over_device_id`, `Vendor::claim`). Con OPPO, decide el Device ID siempre que lo haya.
- **Sin ID conocido**: en SoundPEATS, QCY y Moondrop, el cambio de códec solo se activa con **Siempre** en Desarrollador > Transmisión > Fabricantes. Sus módulos comprueban entonces las respuestas del propio dispositivo antes de escribir nada.
- **Sondeo**: si ni el Device ID ni ningún servicio indican un fabricante, el control de ruido prueba por turno los módulos de algunos fabricantes (`probe.rs`). Cada módulo envía una sola lectura que no cambia nada, y solo continúa si la respuesta tiene el formato de su fabricante.
- **Nunca por el nombre del dispositivo**, porque el usuario puede cambiarlo.

El núcleo anota en el registro el Device ID en cada conexión (`vendor::device_id_text`, que señala el ID de un fabricante de chips), junto con los fabricantes cuyos servicios propios anuncia el dispositivo (`vendor::makers_by_service`). El modo de desarrollador muestra el Device ID en la tarjeta del dispositivo de la pestaña Radio (`RemoteChip.device_id`), para que los usuarios puedan comunicar los ID que aún no se conocen.

Todos los módulos de la tabla a partir de Sony:

- se ejecutan solo en el modo de desarrollador y no se han probado con auriculares reales
- usan el cambio de códec genérico que se describe debajo de la tabla

Estos módulos y el de Huawei solo se ejecutan para un códec elegido en el perfil, nunca con Automático.

| Fabricante | Se ejecuta cuando | Qué hace el módulo |
|:-------|:----------|:---------------------|
| **Huawei / Honor** | Un perfil pide LDAC y los auriculares no lo anuncian | Activa el modo «prioridad a la calidad de sonido» de los auriculares y vuelve a conectar. Si LDAC sigue sin aparecer, el módulo vuelve a desactivar el modo en los auriculares que lo tenían desactivado |
| **OPPO** | LHDC V5 transmite (elegido o por Automático) | Pide Hi-Res a los auriculares una vez y se reconecta una vez para leer lo que anuncian entonces. El resultado se registra con los códecs del dispositivo (`device_codecs.json`) hasta que `device.forget_codecs` lo borra. Si Hi-Res no aporta nada, el módulo lo vuelve a desactivar en los auriculares que lo tenían desactivado |
| **vivo / iQOO** | Antes de la [comprobación de LE Audio](#le-audio-check), cuando el adaptador puede transmitir LE Audio. El servicio propio de vivo basta aunque el Device ID indique otro fabricante (el de los TWS 5 Pro indica el del chip, Bestechnic) | Activa el modo juego, porque los auriculares solo ofrecen LE Audio con ese modo. Si la comprobación no encuentra LE Audio, el módulo vuelve a desactivar el modo juego en los auriculares que lo tenían desactivado. Si los auriculares usan LE Audio en BlueCaster, el módulo mantiene activado el modo juego |
| **Sony** | Un perfil pide LDAC y los auriculares no lo anuncian | Cambia el modo de conexión a «prioridad a la calidad de sonido» e intenta volver a conectar durante un máximo de 15 s, ya que los auriculares pueden reiniciarse con el cambio. Si LDAC sigue sin aparecer, el módulo restablece el modo anterior |
| **Nothing / CMF** | Un perfil pide LDAC o LHDC V5 y los auriculares no lo anuncian | Selecciona ese códec en el ajuste de códec de alta resolución e intenta volver a conectar durante un máximo de 15 s, ya que los auriculares pueden reiniciarse con el cambio. El módulo no toca los modelos que se sabe que no tienen el códec. Si el códec sigue sin aparecer, el módulo restablece el valor anterior |
| **Soundcore** | Un perfil pide LDAC y los auriculares no lo anuncian | Activa el ajuste LDAC de los auriculares y vuelve a conectar, como el módulo de Sony. Si LDAC sigue sin aparecer, el módulo vuelve a desactivar el ajuste. Los últimos dígitos del UUID del servicio varían según el modelo, así que el módulo solo compara el prefijo del UUID y abre el UUID que figura en los registros SDP de los auriculares |
| **EarFun** | Un perfil pide LDAC, aptX, aptX HD o aptX Adaptive y los auriculares no lo anuncian | Lee el ajuste de códec de los auriculares a través de su servicio de puerto serie y escribe el valor con el que ofrecen ese códec (LDAC o la familia aptX). Los auriculares se reinician con el cambio. Como con Sony, la transmisión se vuelve a conectar, y el módulo restablece el valor anterior si el códec sigue sin aparecer. Muchos dispositivos tienen un servicio de puerto serie, así que el módulo no escribe nada en un dispositivo que no responda a la lectura con el formato de EarFun |
| **Technics** | Un perfil pide LDAC y los auriculares no lo anuncian | Lee el modelo que indican los auriculares y solo continúa con modelos Technics conocidos. El servicio de control es del fabricante del chip, y los auriculares de otras marcas usan los mismos comandos para otras cosas. Después, el módulo selecciona un modo de conexión con LDAC. El ajuste multipunto solo se lee: si se permiten tres dispositivos, el módulo no escribe nada |
| **Edifier** | Un perfil pide LDAC y los auriculares no lo anuncian | Activa el ajuste LDAC a través del servicio propio de Edifier (o del servicio de puerto serie), en cualquiera de los dos formatos de paquete de Edifier. Es posible que los auriculares solo acepten LDAC a partir de entonces, así que el módulo vuelve a desactivar el ajuste si LDAC no aparece |
| **Audio-Technica** | Un perfil pide LDAC y los auriculares no lo anuncian | Selecciona LDAC como códec preferido en los modelos con chip Realtek. Si LDAC sigue sin aparecer, el módulo restablece la preferencia anterior. En los modelos con otros chips, el módulo solo lee |
| **UGREEN** | Un perfil pide LDAC y los auriculares no lo anuncian | Activa el ajuste Hi-Res a través del servicio de puerto serie, pero solo después de una lectura de estado con una suma de comprobación válida. Al restablecer el ajuste, el módulo vuelve a activar la conexión dual y el modo juego si los auriculares los desactivaron |
| **Cambridge Audio** | Un perfil pide LDAC y los auriculares no lo anuncian | Lee la lista de códecs activados de los auriculares y le añade LDAC, con el ID de fabricante GAIA propio de Cambridge Audio. Nunca quita un códec. En estos auriculares, activar LDAC desactiva la conexión multipunto; el módulo no escribe el ajuste multipunto. Si LDAC no aparece, el módulo vuelve a quitar solo LDAC |
| **FiiO** | Un perfil pide LDAC, aptX, aptX HD o AAC y el receptor no lo anuncia | FiiO Control desactiva todos los códecs sin marcar, así que el módulo añade el códec a la lista de códecs del receptor. Nunca quita un códec, y restablece la lista anterior si el códec sigue sin aparecer. El módulo solo modifica los receptores cuyo tipo de dispositivo conoce; los demás solo se leen |
| **SoundPEATS** | Un perfil pide LDAC y los auriculares no lo anuncian. Sin ID conocido: solo con **Siempre** | Activa el ajuste LDAC a través del servicio de puerto serie, pero solo si la cadena de firmware que indican los auriculares tiene la forma de las de SoundPEATS. Con la conexión multipunto activada, el módulo no escribe nada |
| **QCY** | Un perfil pide LDAC y los auriculares no lo anuncian. Sin ID conocido: solo con **Siempre**. Necesita la parte LE del adaptador (LE Audio o audífonos activados) | Encuentra los auriculares por su anuncio LE, que incluye su dirección clásica, y activa el ajuste LDAC a través de GATT |
| **Moondrop** | Un perfil pide LDAC y los auriculares no lo anuncian. Sin ID conocido: solo con **Siempre** | Activa LDAC con el ajuste de códec de la app, pero solo si la lista de funciones de los auriculares incluye la función de códec de Moondrop |

Desarrollador > Transmisión > Fabricantes fija cuándo se ejecuta cada módulo (Automático, Siempre, Nunca) y ofrece las opciones propias del fabricante.

Los módulos más recientes no tienen código propio en la transmisión, sino que usan un paso genérico: una entrada `Vendor` con un `CodecSwitch` (los códecs que aporta su ajuste, `ask`, `set_back`). La transmisión recurre al primer fabricante cuyo cambio cubre el códec elegido en el perfil. También registra los códecs que el ajuste no aportó o que ya tenía activados (`switch_asked` en `device_codecs.json`), para no repetir la petición a los auriculares en cada conexión. Un módulo marcado como `untested` solo se ejecuta en el modo de desarrollador.

#### Comprobación de LE Audio en dispositivos clásicos (`le_gatt_check`) {#le-audio-check}

Algunos auriculares son compatibles con LE Audio, pero no lo anuncian. Si el emparejamiento de un dispositivo clásico también proporcionó claves LE a BlueCaster, BlueCaster busca LE Audio antes de iniciar la primera transmisión:

- BlueCaster se conecta por LE y lee los servicios GATT. Un dispositivo que anuncia PACS y ASCS recibe una parte LE Audio, que se guarda junto con la clásica como un solo dispositivo.
- El resultado se registra en `device_codecs.json`, así que la comprobación solo se hace una vez por emparejamiento. Una comprobación fallida se repite en conexiones posteriores, hasta 3 veces en total.

A veces, el códec elegido se sustituye por otro y el Device ID o el servicio propio del fabricante indican una marca cuya app puede ocultar ese códec (`vendor::APP_HINTS`). En ese caso, Inicio muestra qué app conviene revisar mientras se reproduce esa transmisión. En las demás páginas, la marca de advertencia del códec nombra la app. El aviso no necesita ningún protocolo de fabricante y funciona para todos los usuarios.

### Emparejamientos (`link_keys`, `win-sys::bt_keys`) {#pairings-link_keys-win-sysbt_keys}

- **Las claves de enlace** se guardan en `link_keys.txt`.
- **Importar de Windows**: al añadir dispositivos, el núcleo puede importar las claves que el Bluetooth de Windows guardó para el adaptador que BlueCaster usa ahora.
  - `bluecaster-driver.exe windows-keys` las lee (una solicitud de UAC).
  - Las claves que BlueCaster ya tiene se conservan.
  - Los dispositivos de audio importados se guardan con sus nombres de Windows.
- **El modo de desarrollador** muestra la clave de enlace de un dispositivo y los servicios SDP que anuncia el dispositivo.

#### Cifrado de los archivos de claves {#key-file-encryption}

- Los archivos de claves de `pairing\` (claves de enlace, vínculos LE, conjuntos coordinados, claves LE tomadas de Windows, claves de Windows reemplazadas) se cifran con DPAPI para el usuario de Windows (`win-sys::dpapi`).
- Otros usuarios no pueden leerlos, ni tampoco otro PC al que se copien.
- Los archivos en texto plano de versiones anteriores se leen y se reescriben cifrados.
- En Linux y macOS, BlueCaster cifra estos archivos con una clave guardada en el depósito de claves del escritorio o en el llavero de macOS (`os-host::secret_store`). Si el sistema Linux no tiene depósito de claves, los archivos quedan en texto plano, pero solo el usuario puede leerlos.
- Un archivo que no se puede descifrar se conserva como `<name>.undecryptable`, y sus dispositivos se emparejan de nuevo.
- BlueCaster guarda por su cuenta el TLV LE de BTstack (el `TlvFile` de `bt-store`, con el contenido que escribía `btstack_tlv_windows`).
- `keys_for_windows.json`, que el auxiliar elevado lee durante una restauración, sigue en texto plano, porque el auxiliar puede ejecutarse como otro administrador. El archivo se borra cuando el auxiliar termina.

### Codificadores de audio {#audio-encoders}

| Codificador | Biblioteca | Tasa de bits | Características |
|---------|---------|---------|----------|
| LHDC V5 | lhdcv5-enc (port en C del codificador de AOSP) | 400/500/900/1000 kbps (Baja/Media/Media-alta/Alta), como máximo el máximo que anuncia el receptor, ABR 160–400 kbps | 16/24 bits, tramas de 5 ms, encabezado de carga útil multimedia de 2 bytes, encabezado RTP; baja latencia si el receptor la anuncia (codifica cada 10 ms en lugar de cada 20; con ABR desactivado, añade el control de la cola descrito abajo) |
| LDAC | libldac (AOSP) | 330/660/990 kbps | Modos Alta/Media/Baja (HQ/SQ/MQ), ABR |
| aptX Adaptive | aptx-adaptive (codificador en Rust puro de AKS-Logic/aptx-adaptive-linux, MIT) | 427 kbps en Alta, 265 kbps en Baja latencia (receptores R2: 270); ABR baja a 364/318 (R2: 270/204) | 48 kHz estéreo (96 kHz en Alta cuando se eligen, a un receptor R2 que los anuncia: 646/340/255 kbps), 24 bits; un paquete del códec por paquete multimedia tras el encabezado RTP propio de BlueCaster; ABR en Alta; Automático lo toma después de LHDC V5 y LDAC |
| Opus | libopus 1.6.1 | 256 kbps (estéreo; mono la mitad) | Opus A2DP de Android: 48 kHz, tramas de 20 ms (10 ms si el receptor solo admite eso), VBR restringida limitada a la carga útil multimedia, una trama por paquete, encabezado de carga útil multimedia de 1 byte, encabezado RTP |
| SSC | ssc-enc (codificador SSC de código abierto, basado en CELT de libopus 1.1) | 192 kbps (96 kHz: 584); ABR baja a 128/88 (96 kHz: 291/152); como máximo 128 con un receptor sin el indicador de tasa ilimitada | Samsung Scalable / Seamless Codec: 44.1/48 kHz a 16 bits, 48 kHz a 24 bits, 96 kHz a 24 bits, estéreo; tramas de 864 muestras con un encabezado de 4 bytes que indica la tasa de bits; una trama por paquete (dos a 291 y 152 kbps), sin encabezado de carga útil multimedia, encabezado RTP cuya marca de tiempo cuenta paquetes |
| aptX HD | libopenaptx | 529/576 kbps | Entrada de 24 bits, tasa fija, encabezado RTP |
| aptX | libopenaptx | 352/384 kbps (44.1/48 kHz) | Estéreo de 16 bits, sin encabezado RTP |
| aptX LL | libopenaptx | 352/384 kbps | Latencia de ~32 ms, sin encabezado RTP, paquetes ≤ ~7.5 ms |
| AAC | fdk-aac | hasta 256 kbps (como máximo la tasa de bits que anuncia el receptor) | AAC-LC, transporte LATM |
| SBC XQ | el mismo codificador SBC | ~385/505/552 kbps | Canal dual, bitpool 47 / 43 a 44.1 / 48 kHz (Alta); solo cuando el SBC del receptor admite canal dual y un bitpool de al menos 29 (el bitpool se limita entonces al máximo del receptor, como PipeWire); comparte con SBC el extremo de transmisión, el encabezado de carga útil multimedia y el encabezado RTP |
| SBC | Port en Rust del codificador de Bluedroid | hasta ~345 kbps | Base obligatoria de A2DP; idéntico bit a bit al codificador en C (probado en todas las configuraciones) |
| FastStream | el mismo codificador SBC | 198/216 kbps (44.1/48 kHz) | Códec de fabricante de CSR, solo en la dirección de música (sin canal de retorno de voz): SBC joint stereo con bitpool 29, tramas rellenadas hasta 72 bytes, 3 por paquete, sin encabezado de carga útil multimedia ni encabezado RTP (como PipeWire); Automático nunca lo elige |
| LC3 | liblc3 | 32–124 kbps por canal | LE Audio: 16/24/32/48 kHz, 16 bits, tramas de 7.5 o 10 ms, una trama por canal, enviadas por canales isócronos sin encabezado RTP |
| LC3 LL | el mismo codificador LC3 | 64–124 kbps por canal | Los preajustes de baja latencia a 32/48 kHz: los de GMAP si los auriculares admiten GMAP; si no, los de BAP |
| Modo juego | le-game-codec | 328 kbps en estéreo o 138 kbps por auricular | LE Audio, 48 kHz: tramas estéreo de 5 ms o tramas de 6.25 ms para cada auricular; solo en el modo de desarrollador, Automático nunca lo elige |

#### Control de la cola de LHDC V5 {#lhdc-v5-queue-guard}

Se aplica cuando la baja latencia está activada y ABR está desactivado.

- **Inicio**: el codificador empieza en 500 kbps y sube un nivel cada 10 segundos sin problemas, hasta la primera bajada.
- **Bajada**: mientras la cola de envío tiene de media 12 paquetes o más durante un segundo, el codificador baja un nivel (1000, 900 y después 500 kbps), con al menos 2 s entre cambios.
- **Subida**: tras una bajada, el codificador espera 20 segundos sin problemas y vuelve a subir un nivel.
- **Espera creciente**: si una subida no se mantiene 30 s, la espera se duplica, hasta un máximo de 10 minutos. Cuando una subida se mantiene, la espera vuelve a ser de 20 s.

#### ABR de LHDC V5 {#lhdc-v5-abr}

- **Niveles**: los niveles de Android, de 160 a 400 kbps (de 256 a 400 a 96 y 192 kHz).
- **Bajada**: igual que en Android. Cada 4 paquetes enviados, si la media de la cola de envío es mayor que 0, la tasa de bits baja al nivel más bajo.
- **Inicio de la transmisión**: en los 3 primeros segundos de una transmisión, la tasa de bits solo baja cuando la cola tiene de media 4 paquetes o más.
- **Subida**: propia de BlueCaster. Android espera 3000 paquetes por nivel (aproximadamente un minuto). BlueCaster sube un nivel por cada 5 s con la cola vacía.
- **Reintento**: un nivel en el que la cola se atascó se vuelve a probar tras la misma espera que en SBC: 10 s, que se duplican con cada nuevo atasco en ese nivel, hasta 2 minutos.

#### ABR ampliado {#extended-abr}

Modo de desarrollador, `abr_extended`.

- **LHDC V5**:
  - Recibe más niveles por encima de 400 kbps con las tasas del codificador (480 / 500, 900, 1000 kbps), limitados por el máximo del receptor y la MTU.
  - ABR sigue empezando en 400 kbps.
  - Por encima de 400 kbps, una cola con una media de 12 paquetes o más durante un segundo baja un nivel, y la siguiente bajada espera 1 s.
  - Por encima de 400 kbps, una subida tolera hasta 3 paquetes en cola.
  - A estas tasas, las ráfagas más cortas son normales y no cuentan como atasco.
  - A 400 kbps o menos, se sigue aplicando la bajada de Android al nivel más bajo.
- **LDAC**: conserva el ABR de libldac y añade su propia subida.
  - Un escalón hacia arriba (MQ, 396, 492 kbps, SQ, HQ) por cada segundo que la cola se mantiene vacía.
  - Recuerda los atascos igual que SBC.

#### Interfaz de los codificadores {#encoder-interface}

- Todos los codificadores implementan el trait `codec::Encoder`. Un codificador indica el formato PCM y cuántas tramas consume una llamada, y devuelve tramas del códec. Para añadir un códec, consulte la [nota para desarrolladores](../codec-dev).
- libopenaptx espera grupos de 4 muestras estéreo como PCM de 24 bits empaquetado little-endian.
  - Los envoltorios de aptX convierten las muestras de 16 o 32 bits a ese formato.
  - La entrada mono se duplica en ambos canales.

## Elementos de información de códecs de fabricante {#vendor-codec-information-elements}

Los códecs no estándar se registran como Vendor Specific en AVDTP:

| Códec | Vendor ID | Codec ID |
|-------|-----------|----------|
| LHDC V5 | Savitech (0x0000053A) | 0x4C35 |
| LDAC | Sony (0x0000012D) | 0x00AA |
| aptX Adaptive | Qualcomm (0x000000D7) | 0x00AD |
| Opus | Google (0x000000E0) | 0x0001 |
| aptX HD | Qualcomm (0x000000D7) | 0x0024 |
| aptX | APT (0x0000004F) | 0x0001 |
| aptX Low Latency | CSR (0x0000000A) o Qualcomm (0x000000D7) | 0x0002 |
| FastStream | CSR (0x0000000A) | 0x0001 |
| Opus 05 | The Linux Foundation (0x000005F1, PipeWire) | 0x1005 |
| SSC | Samsung (0x00000075) | 0x0103 |

AAC y SBC usan los Codec ID estándar de A2DP definidos en la especificación de A2DP.

### Tamaños y estructura de los elementos {#element-sizes-and-layout}

Tamaños de los elementos de información de códec (incluidos los 6 bytes de Vendor ID/Codec ID):

- **aptX**: 7 bytes (byte 6 = frecuencia de muestreo / modo de canal)
- **aptX HD**: 11 bytes (byte 6 como en aptX, más 4 bytes reservados); se requiere estéreo
- **aptX LL**: 8 bytes, o 17 bytes cuando el receptor activa el indicador extendido («new caps»).
  - BlueCaster registra un único extremo aptX LL y configura el flujo con el Vendor ID que usó el receptor.
- **LHDC V5**: 11 bytes (`a2dp_vendor_lhdcv5_constants.h` de Android). Solo estéreo.
  - Byte 6: frecuencias de muestreo (0x20 44.1k, 0x10 48k, 0x04 96k, 0x01 192k)
  - Byte 7: profundidad de bits (0x04 16 bits, 0x02 24 bits) y los límites mínimo/máximo de tasa de bits del receptor
  - Byte 8: subversión del códec (0x01 = V5 ver.1) y 0x10 = tramas de 5 ms
  - Bytes 9-10: funciones opcionales (baja latencia, sin pérdida, JAS, AR, META)
  - BlueCaster pide baja latencia (byte 9, 0x40) cuando la baja latencia está activada en los ajustes de LHDC V5 y el receptor la anuncia. BlueCaster no ofrece ninguna de las demás funciones.
  - Los límites de tasa de bits del receptor se devuelven en la configuración y se aplican al codificador, como hace Android.
  - Los paquetes multimedia llevan un encabezado de carga útil de 2 bytes: número de tramas << 2 (bits de latencia 0) y un número de secuencia.
- **FastStream**: 8 bytes (`a2dp_faststream_t` de PipeWire).
  - Byte 6: dirección (0x01 sink = música, 0x02 source = voz)
  - Byte 7: en el nibble bajo, las frecuencias del receptor (0x2 44.1k, 0x1 48k); en el nibble alto, la frecuencia de la fuente (0x2 16k)
  - BlueCaster ofrece y configura solo la dirección de música.
- **Opus**: 7 bytes (`a2dp_vendor_opus_constants.h` de Android).
  - Byte 6: bits 2..0 modo de canal (0x01 mono, 0x02 estéreo, 0x04 mono dual), bits 4..3 duración de trama (0x08 10 ms, 0x10 20 ms), bit 7 48 kHz
  - BlueCaster ofrece mono y estéreo, 10 y 20 ms, y configura estéreo a 20 ms (mono solo para una entrada mono hacia un receptor que lo admita).
  - Los paquetes multimedia llevan un paquete Opus tras un encabezado de carga útil de 1 byte (número de tramas 1 en los 4 bits bajos).
- **aptX Adaptive**: 40 bytes.
  - El evento de capacidades de BTstack recorta la información del códec del receptor a 30 bytes, que siguen conteniendo todo lo que usa BlueCaster.
  - SET_CONFIGURATION: 48 kHz con tipo de fuente 2 (codificador en el host: el receptor temporiza la reproducción por sí mismo), estéreo.
  - Un receptor R1 recibe de vuelta sus propios bytes de latencia objetivo, con LL0 elevada a al menos 80 ms y una latencia HQ de cero sustituida por 200 ms.
  - Un receptor R2 recibe el bloque R2 propio de la fuente.

### Encabezado RTP {#rtp-header}

**Con o sin RTP**:

| Encabezado RTP | Códecs |
|:-----------|:-------|
| Encabezado RTP de 12 bytes | LDAC, aptX HD, AAC, SBC, SBC XQ, LHDC V5, Opus |
| **Sin** encabezado RTP (como hacen Android y PipeWire), de modo que toda la MTU de L2CAP queda disponible para las tramas aptX | aptX, aptX LL, FastStream |
| El encabezado RTP de 12 bytes propio de BlueCaster (BTstack no añade ninguno) | aptX Adaptive |

**aptX Adaptive** envía un paquete del códec por paquete multimedia tras el encabezado RTP propio de BlueCaster:

- Tipo de carga útil 96
- Número de secuencia +1 por paquete
- Marca de tiempo = las muestras por canal del paquete (no un reloj)
- SSRC = el modo de latencia del receptor (0x000000A3 HQ, 0x000000A1 LL)
- La carga útil lleva los bytes intercambiados en palabras de 16 bits.
- Los paquetes HQ tienen 656 bytes (12 ms) y los LL, 348 bytes (10 ms).

## Configuración y archivos {#settings-and-files}

Todo se guarda en la carpeta de configuración: `%APPDATA%\BlueCaster` en Windows, `~/.config/bluecaster` en Linux (o `$XDG_CONFIG_HOME/bluecaster`) y `~/Library/Application Support/BlueCaster` en macOS. La variable de entorno `BLUECASTER_CONFIG_DIR` permite indicar otra carpeta.

| Ruta | Contenido |
|:-----|:---------|
| `settings.json` | Configuración de la aplicación, con un `schema_version`; las claves desconocidas se conservan |
| `ui-state.json` | Estado de la ventana que se conserva entre inicios: la actualización aplazada con **Más tarde**, la opción **Mostrar solo los códecs compatibles** y un aviso descartado |
| `profiles.json` | Perfiles |
| `eq_presets.json` | Preajustes guardados del ecualizador, comunes a todos los dispositivos |
| `devices\devices.txt` | Dispositivos conocidos |
| `devices\le_audio_devices.txt` | LE Audio: las entradas LE Audio de la lista de dispositivos |
| `devices\play_record.json` | Cuánto tiempo ha reproducido cada dispositivo sin problemas con cada códec y modelo de adaptador, para la pregunta sobre el informe del dispositivo; no sale del PC |
| `devices\le_audio_sets.txt` | LE Audio: los conjuntos coordinados de los dispositivos guardados (solo las direcciones de sus miembros; los dos auriculares de un par son un solo dispositivo) |
| `devices\device_codecs.json` | Lo que ofreció cada dispositivo clásico en su última conexión (y si se pidió Hi-Res a unos auriculares OPPO, si se comprobó LE Audio en el dispositivo y qué códecs no aparecieron tras cambiar el ajuste del fabricante) |
| `pairing\link_keys.txt` | Claves de enlace: los auriculares emparejados con la v1 o la 2.0.x se reconectan sin volver a emparejar |
| `pairing\le_audio_bonds.tlv`, `pairing\le_audio_csip.txt` | LE Audio: los vínculos LE (con los valores CCC persistentes del servidor GATT) y los conjuntos coordinados |
| `pairing\windows_le_keys.txt`, `pairing\replaced_windows_keys.json` | Claves LE tomadas de Windows hasta que una pila las añade; las claves de Windows que reemplazó **Restaurar el controlador original** |
| `adapters\adapter_caps.json` | Lo que la pila averiguó de cada adaptador (compatibilidad con LE Audio, dirección, versión HCI, el nombre que le da Windows y, en Linux y macOS, su número de serie USB) |
| `adapters\driver\<instance id>.json` | El controlador anterior de cada adaptador cuyo controlador cambió BlueCaster |
| `firmware\` | Archivos de firmware (`*.bin`, `*.hcd`, `ibt-*`; los de Intel también en `firmware\intel\`, como los organiza linux-firmware); los archivos que versiones anteriores dejaban sueltos en la carpeta de configuración se mueven aquí |
| `logs\<YYYY-MM-DD>\core.log`, `ui.log`, `driver.log` | Los registros del núcleo, de la ventana y del auxiliar del controlador, una carpeta por día (UTC); sin enmascarar |
| `hci_<date>_<time>.pklg` | Capturas HCI que inicia usted mismo (Diagnóstico). Los paquetes de diagnóstico solo incluyen capturas enmascaradas: sin audio, direcciones, nombres, claves ni entradas de teclado o ratón |
| `logs\hci\*.pklg` | Capturas HCI: las del registrador de vuelo, escritas cuando falla una transmisión o se pierde una conexión (las 10 más recientes) |
| `logs\probe\` | Informes de la lectura de datos del chip y de los scripts de chip (los 10 más recientes) |
| `logs\crash\` | Informes de bloqueo: un archivo de texto por bloqueo y, en Windows, también un minivolcado (`*.dmp`) (los 5 más recientes por programa) |
| `logs\bundles\*.zip` | Paquetes de diagnóstico (los 3 más recientes) |
| `backup\v1\` | Una copia de la configuración de la v1, creada una sola vez en el primer inicio de la v2 |
| `backup\v2\` | Una copia de la configuración y los emparejamientos de la 2.0.x, creada una sola vez en el primer inicio de la 3.0.0 |
| `backup\profiles-before-codecs.json` | `profiles.json` tal como estaba antes de que la pantalla Códecs integrara varios perfiles de un dispositivo en uno (se escribe una vez) |

### Otras carpetas {#other-folders}

- **Carpeta del programa**: `%LOCALAPPDATA%\BlueCaster\`. Contiene los tres programas, el desinstalador y `licenses\` (`licenses\README.txt`, `licenses\bluecaster\LICENSE...`, `licenses\third-party\...`).
- **Caché de descarga del firmware**: `%TEMP%\bluecaster-cache`.

### Actualizar desde versiones anteriores {#upgrading-from-earlier-versions}

- Los archivos de la v1 y la 2.0.x conservan sus formatos.
- La 2.0.x usaba `%APPDATA%\A2DPWB`. En su primer inicio, la 3.0.0 cambia el nombre de esa carpeta y ordena los archivos en las carpetas anteriores.

## Sistema de compilación {#build-system}

- **Cargo** compila los programas; no necesitan CMake.
  - Cada crate `-sys` compila su biblioteca en C desde el submódulo git de `extern/` con MSVC en `build.rs`.
  - Solo la herramienta para desarrolladores `tools/a2dp_decode` se compila con CMake.
- **Tipos de TypeScript** para herramientas de terceros: `cargo test -p ipc export_bindings` genera los tipos de TypeScript del protocolo IPC a partir de los tipos de Rust en `crates/platform/ipc/bindings`.
- **Archivos de idioma** (`app/lang/*.json`): los usan tanto la ventana como el menú de la bandeja del núcleo.
- **Versión publicada**: `installer/build-release.ps1` genera el instalador (Inno Setup, `installer/BlueCaster.iss`), el zip portable, el zip de símbolos y el manifiesto del actualizador. En macOS, `packaging/macos/build-bundle.sh` genera el paquete de la aplicación y el `.dmg`. En Linux, `packaging/linux/build-deb.sh` genera dos paquetes Debian: `bluecaster-core`, con el núcleo y su programa auxiliar, y `bluecaster`, con la ventana. Un equipo sin escritorio solo necesita `bluecaster-core`. Consulte [Compilación](building).

## Consideraciones importantes {#important-considerations}

- **Compatibilidad de adaptadores**: Realtek (los más probados), CSR, Intel, Broadcom, MediaTek y otros ([Hardware verificado](hardware)).
  - Los adaptadores Realtek, y los Intel en modo bootloader, necesitan cargar el firmware al iniciar.
  - El firmware de algunos adaptadores limita la tasa de bits alcanzable.
  - Por lo general, los adaptadores USB Bluetooth 5.0+ funcionan bien con LDAC.
- **Se recomienda un segundo adaptador**: mantenga el Bluetooth integrado para Windows y use un adaptador USB dedicado para BlueCaster.
- **Prioridad de la selección automática de códec** (por calidad de sonido, issue #86): LHDC V5 > LDAC > aptX Adaptive > Opus > aptX HD > aptX > aptX LL > AAC > SBC XQ > SBC.
  - FastStream, Opus 05 y SSC solo se usan si se eligen.
