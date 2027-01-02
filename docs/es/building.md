---
title: Compilación
layout: default
parent: Inicio
nav_order: 3
---

# Compilación desde el código fuente
{: .no_toc }

## Contenido
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Requisitos {#requirements}

- **Rust** mediante [rustup](https://rustup.rs/). La primera compilación instala la versión que usa el proyecto (definida en `rust-toolchain.toml`).
- **Visual Studio 2022 o posterior** (o sus Build Tools) con la carga de trabajo "Desarrollo para el escritorio con C++", porque MSVC compila las bibliotecas en C (BTstack, los códecs)
- **Git** (para los submódulos)
- **PowerShell 7** (`pwsh`) para `build.ps1` / `build.bat` (`winget install Microsoft.PowerShell`)
- **Python 3.11 o posterior** para las comprobaciones (`tools/check_lang.py`)
- **Para compilaciones ARM64**:
  - El componente de Visual Studio "MSVC v143 - VS 2022 C++ ARM64 build tools"
  - En un PC x64, también "C++ Clang Compiler for Windows". `ring`, de rustls, ensambla su código ARM64 con clang; `installer/build-release.ps1` encuentra automáticamente el clang de Visual Studio.

## Compilación rápida {#quick-build}

```bash
git clone --recursive https://github.com/SeiyaFunaokaJP/BlueCaster.git
cd BlueCaster
pwsh ./build.ps1
```

O haga doble clic en `build.bat` en el Explorador de archivos. `build.bat` ejecuta `build.ps1` y le pasa sus opciones (`build.bat -Test`). Sin opciones, la ventana de la consola permanece abierta hasta que pulse una tecla.

`build.ps1` compila los tres programas en `target/release/`:

| Programa | Función |
|:--------|:-----|
| `bluecaster-core.exe` | El núcleo residente: Bluetooth, audio, bandeja. `bluecaster-core.exe --cli` transmite sin la ventana |
| `bluecaster.exe` | La ventana |
| `bluecaster-driver.exe` | El auxiliar elevado que asigna el controlador de un adaptador y restaura el anterior: WinUSB de forma predeterminada, o el controlador propio de BlueCaster con `--method driver`. Sus [comandos `audio-cable`](../virtual-audio-driver-dev#commands-of-bluecasters-helper) administran los cables de audio virtuales propios de BlueCaster, que todavía son experimentales |

{: .note }
Mantenga los tres programas en la misma carpeta.

`bluecaster-driver.exe assign <instance-id> --method driver` necesita el paquete del controlador propio de BlueCaster en una carpeta `driver` junto al programa. `build.ps1` no compila este paquete. La [nota para desarrolladores](../driver-method-dev) describe el controlador, que todavía es experimental.

### Opciones {#switches}

| Opción | Efecto |
|:-------|:-------|
| `-Debug` | Perfil de desarrollo, `target/debug/` |
| `-Test` | Ejecuta también las comprobaciones de [Pruebas](#tests), excepto `check_layers.py` |
| `-Decoder` | Compila también la herramienta de decodificación |
| `-Emu` | Ejecuta también la [prueba con el emulador](#emu); `-Emu -Codecs sbc,ldac` prueba solo esos códecs |
| `-Release -Arch x64` o `-Release -Arch arm64` | Ejecuta solo el script de versión; consulte [Paquetes de versión](#release-packages) |

**Sin el script** (lo que ejecuta `build.ps1`):

```bash
cargo build --release -p bluecaster-core-exe -p bluecaster-driver -p bluecaster-ui
```

## Compilar en Linux {#linux}

En Linux puede compilar la ventana (`bluecaster`), el programa de línea de comandos (`bluecaster-core`) y su programa auxiliar (`bluecaster-hci-open`). La ventana aún no se ha probado en un escritorio Linux real. En Ubuntu 24.04 o Debian, instale los paquetes necesarios y después compile:

```bash
sudo apt install build-essential cmake pkg-config libpipewire-0.3-dev libclang-dev \
    libwayland-dev libxkbcommon-x11-dev libfontconfig-dev fonts-dejavu-core
cargo build --release -p bluecaster-ui -p bluecaster-core-exe -p bluecaster-hci-open
```

Las pruebas que capturan y reproducen sonido necesitan además los paquetes `pipewire`, `pipewire-bin` y `wireplumber`. Las pruebas se ejecutan en su propia sesión de PipeWire, separada de la del escritorio:

```bash
cargo build --release -p bluecaster-emu-test
target/release/bluecaster-emu-pipewire cargo test -p audio-capture -p audio-render --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p audio-devices --test pipewire -- --test-threads 1
target/release/bluecaster-emu-pipewire cargo test -p bluecaster-core --test pipewire_volume -- --test-threads 1
```

Abra la ventana con `target/release/bluecaster`. Al cerrar la ventana, el audio no se detiene. Para salir de BlueCaster, ejecute `target/release/bluecaster-core --quit`.

Si prefiere usar BlueCaster desde la línea de comandos, ejecute `target/release/bluecaster-core --cli`. La [guía de instalación](setup#linux) explica cómo preparar el acceso al adaptador y elegir qué enviar.

Para que BlueCaster aparezca en el menú de aplicaciones, cree e instale los [paquetes Debian](setup#linux-package).

## Compilar en macOS {#macos}

La aplicación requiere macOS 14.6 o posterior. Instale las herramientas de línea de comandos de Xcode (`xcode-select --install`) y Rust, y después compile:

```bash
export MACOSX_DEPLOYMENT_TARGET=14.6
cargo build --release -p bluecaster-core-exe -p bluecaster-ui
```

Para empaquetar `BlueCaster.app` en un archivo `.dmg`, instale cargo-about y ejecute el script de empaquetado:

```bash
cargo install cargo-about --locked
sh packaging/macos/build-bundle.sh
```

El archivo `.dmg` se guarda en `target/dist`. `installer/README.md` explica la firma y lo que ven los usuarios al abrir la aplicación por primera vez.

## Si ya clonó sin `--recursive` {#if-you-already-cloned-without---recursive}

```bash
git submodule update --init --recursive
```

- Vuelva a ejecutar el comando después de un pull que actualice una biblioteca.
- La compilación se detiene si una biblioteca de `extern/` no está en el commit indicado en `extern/versions.txt`. El mensaje de error explica cómo compilar otra versión de todos modos.

## Estructura del proyecto {#project-structure}

```
BlueCaster/
├── app/
│   ├── src/
│   │   ├── core/           bluecaster-core.exe: núcleo residente, bandeja, servidor IPC, --cli
│   │   ├── ui/             bluecaster.exe: la ventana y el panel desplegable de la bandeja (GPUI)
│   │   ├── driver/         bluecaster-driver.exe: asignar / restaurar el controlador del adaptador, cables de audio virtuales (elevado)
│   │   └── hci-open/       bluecaster-hci-open: toma un controlador HCI del kernel (Linux)
│   ├── lang/               Localización (en.json es el original; tools/check_lang.py comprueba los demás)
│   └── resources/          Icono y manifiesto
├── crates/                 Bibliotecas, una carpeta por capa
│   ├── audio/              audio-capture, audio-render, audio-devices, audio-driver-proto, pcm-link, resample, test-signal
│   ├── codecs/             codec, codec-api, codec-sbc … codec-g722, a2dp-caps, a2dp-sink, aptx-adaptive (codificador aptX Adaptive), le-game-codec,
│   │                       sbc-voice-sys y los crates -sys de los codificadores
│   ├── processing/         pipeline, media-queue, le-stream, multi-output, chain-api, spatial-matrix, dsp, speaker-layout
│   ├── profiles/           le-audio, auracast, voice-link, lan-audio, hid-types, hid-input, hid-bridge, input-helper, link-api, vendor-control
│   ├── stack/              bt-api, bt-config, bt-store, bt-host, btstack-sys, bt-stack-host, bt-stack, bt-engine, bt-proto
│   ├── transport/          bt-hci, bt-chips, hci-transport, driver-proto, driver-logic, driver-info, hci-open-proto, hci-socket-sys
│   ├── platform/           win-sys, mac-sys, linux-sys, os-api, os-host, ipc, service-trust, session-host, extern-version
│   ├── app/                core (bluecaster-core), ui-model y ui-host (la lógica de la ventana)
│   └── vendored/           nusb, gpui-pre-windows, accesskit-windows (crates de terceros con cambios)
├── Cargo.toml              Workspace de Cargo
├── drivers/                Controladores de Windows propios de BlueCaster, en desarrollo, cada uno en un workspace aparte
│   ├── bluecaster-usb/     Controlador USB para el adaptador Bluetooth
│   └── bluecaster-audio/   Cable de audio virtual
├── installer/              Script de versión, script de Inno Setup, notas del actualizador (installer/README.md)
├── packaging/              Linux: script del paquete Debian, archivos de escritorio y de servicio, regla de udev, scripts para el acceso al adaptador; macOS: script para empaquetar la aplicación
├── compat/                 Encabezados de compatibilidad MSVC para el código de AOSP
├── docs/                   Documentación (este sitio)
├── extern/                 Bibliotecas de terceros en C (submódulos de git)
│   ├── btstack/            Pila Bluetooth BTstack
│   ├── libldac/            Codificador LDAC de AOSP
│   ├── libopenaptx/        Codificador aptX / aptX HD / aptX LL
│   ├── fdk-aac/            Codificador AAC de Fraunhofer
│   ├── lhdcv5-enc/         Codificador LHDC V5
│   ├── opus/               libopus (codificador Opus)
│   ├── ssc-enc/            Codificador SSC (Samsung Scalable Codec)
│   └── libldacdec/         LDAC decoder
└── tools/
    ├── a2dp_decode/        bluecaster_decode: comprueba / decodifica el flujo multimedia de una captura HCI (.pklg)
    ├── bluecaster-emu/     Adaptadores Bluetooth virtuales para pruebas sin hardware
    ├── bluecaster-emu-*/   Dispositivos Bluetooth emulados y el programa de pruebas (bluecaster-emu-test)
    ├── bluecaster-lea-probe/ Se hace pasar por unos auriculares LE Audio y registra lo que configura y envía una fuente
    ├── bluecaster-sink/   Receptor A2DP de medición para un segundo PC con Linux
    ├── bt-virtual-controller/ Controladores Bluetooth virtuales, la biblioteca que usa bluecaster-emu
    ├── emu/                Escenarios y scripts de máquina virtual para las pruebas con el emulador
    ├── nrf5340-hci/        Firmware que convierte un nRF5340 DK en un adaptador para Auracast
    ├── sign-update/        Firma el instalador para las actualizaciones desde la aplicación
    ├── ui-shot/            Hace capturas de las pantallas de la ventana
    ├── check_docs.py       Comprueba los enlaces de la documentación y sus traducciones
    ├── check_lang.py       Comprueba los archivos de idioma
    ├── check_layers.py     Comprueba las dependencias entre las capas de crates
    ├── check_lproj.py      Comprueba los textos de permisos de la aplicación de macOS
    └── check_macos.sh      Comprueba el código de macOS en Linux
```

## Pruebas {#tests}

```bash
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
python tools/check_docs.py
python tools/check_lang.py
python tools/check_layers.py
python tools/check_lproj.py
```

`cargo test --workspace` también prueba la ventana. `ui-model` contiene las reglas de las pantallas, las traducciones y el formato, y no necesita ninguna ventana para ejecutarse.

En Linux o en WSL, `sh tools/check_macos.sh` comprueba el código de macOS con Clippy, sin necesidad de un Mac. La CI ejecuta este script en cada pull request.

### Pantallas sin núcleo ni adaptador {#screens-without-a-core-or-an-adapter}

Inicie `bluecaster.exe` con estas variables de entorno:

| Variable | Efecto |
|:---------|:-------|
| `BLUECASTER_UI_DEMO` | Ruta de un archivo JSON con una instantánea del estado del núcleo. `app/src/ui/src/demo.rs` describe el archivo |
| `BLUECASTER_UI_ROUTE` | Abre una sola pantalla |
| `BLUECASTER_UI_SIZE` | Establece el tamaño de la ventana |

## Paquetes de versión {#release-packages}

```powershell
pwsh installer/build-release.ps1 -Arch x64
```

El script genera estos archivos en `target/dist`:

- El instalador (`BlueCaster-<version>-win64-setup.exe`)
- El zip portable
- El zip de símbolos (archivos `.pdb`, para los volcados de bloqueo)
- El manifiesto del actualizador

**Requiere** Inno Setup 7.1.0 (`winget install JRSoftware.InnoSetup.7 --version 7.1.0`).

`installer/README.md` explica la firma de las actualizaciones desde la aplicación y otros detalles.

## Pruebas sin hardware {#emu}

`bluecaster-emu-test` transmite audio desde BlueCaster a unos auriculares emulados en el mismo PC. No necesita adaptador Bluetooth ni auriculares.

- Funciona en Windows, Linux y macOS. Los comandos siguientes son para Windows.
- La herramienta de decodificación necesita **CMake** (incluido con Visual Studio).

```bash
cmake -S tools/a2dp_decode -B build/a2dp_decode     # una vez: la herramienta de decodificación
cmake --build build/a2dp_decode --config Release
cargo build --release -p bluecaster-core-exe -p bluecaster-emu -p bluecaster-emu-headset -p bluecaster-emu-test
target/release/bluecaster-emu-test "codecs/*"             # todos los códecs
target/release/bluecaster-emu-test "codecs/*" --jobs 8    # lo mismo, pero 8 casos a la vez
target/release/bluecaster-emu-test sbc ldac               # solo estos casos
```

### Cómo funciona {#how-it-works}

```mermaid
flowchart LR
    subgraph emu["bluecaster-emu"]
        c1["Adaptador virtual 1"] <-->|"enlace virtual"| c2["Adaptador virtual 2"]
    end
    core["bluecaster-core.exe<br>--cli"] <-->|"H4 over TCP<br>(127.0.0.1)"| c1
    c2 <--> sink["Auriculares emulados<br>(bluecaster-emu-headset)"]
    core -->|"bluecaster.pklg"| dec["bluecaster_decode"]
    sink -->|"sink.pklg"| dec
```

1. `bluecaster-emu` proporciona dos adaptadores virtuales: uno para BlueCaster y otro para los auriculares emulados.
2. `bluecaster-emu-test` inicia `bluecaster-core.exe --cli` para cada caso. BlueCaster reproduce un tono de prueba (1 kHz a la izquierda, 1,5 kHz a la derecha) en lugar del sonido del sistema.
3. `bluecaster_decode` comprueba lo que envió BlueCaster y lo que recibieron los auriculares.

Cada caso tiene su propia carpeta de ajustes, así que las pruebas nunca tocan sus claves de emparejamiento reales.

### Cuándo supera la prueba un códec {#when-a-codec-passes}

Un códec supera la prueba cuando se cumple todo esto:

- BlueCaster y los auriculares acordaron usar el códec solicitado.
- `bluecaster_decode` no encuentra ningún problema en ninguno de los dos lados.
- Los auriculares recibieron todos los paquetes y se envió al menos el 90 % de la duración solicitada.
- El audio decodificado es idéntico en ambos lados y coincide con el tono de prueba. El audio de LDAC, LHDC V5 y aptX Adaptive no se compara, porque `bluecaster_decode` no puede decodificarlo.

### Opciones {#options}

| Opción | Descripción |
|:-------|:------------|
| `<case> ...` | Ejecuta solo estos casos. `*` equivale a cualquier texto y `"link/*"` selecciona un grupo entero |
| `--list` | Muestra todos los casos por grupo |
| `--jobs <n>` | Número de casos que se ejecutan a la vez (predeterminado 1) |
| `--duration <s>` | Segundos de transmisión por caso (predeterminado 5) |
| `--bluecaster <file>` | El `bluecaster-core` que se va a probar |
| `--decoder <file>` | La herramienta de decodificación (predeterminado `build/a2dp_decode/Release/bluecaster_decode.exe`) |
| `--out <folder>` | Carpeta de salida (predeterminado `tools/emu/out`) |

`--help` muestra todas las opciones. Otros grupos prueban LE Audio, Auracast, el micrófono de los auriculares, los audífonos, los teclados y más. La [nota sobre el programa de pruebas](../emu-test-dev) describe cada grupo y los programas que necesita.

### Resultados {#results}

- `tools/emu/out/<case>/` contiene las capturas Bluetooth, los registros, los informes de `bluecaster_decode` y los archivos WAV decodificados.
- El código de salida es 0 cuando no falla ningún caso.

{: .note }
El enlace virtual no usa radio. Las pruebas no muestran cómo se comporta BlueCaster con mala recepción ni cómo reproducen el audio unos auriculares reales.

### Receptor en Linux {#linux-receiver}

`bluecaster-emu` también puede ofrecer un adaptador virtual al propio Linux. El receptor de medición `tools/bluecaster-sink` lo usa entonces como si fuera real, lo que permite probar el receptor sin hardware. Consulte `tools/bluecaster-sink/README.md`.

## Dependencias {#dependencies}

Cargo descarga los crates de Rust. Sus versiones están fijadas en `Cargo.lock`, y `cargo deny check` comprueba sus licencias.

| Biblioteca | Método | Versión fijada | Licencia |
|:--------|:-------|:---------------|:--------|
| BTstack | submódulo de git | v1.8.3-39-g9edb5d82e | Licencia de BTstack (tipo BSD-3-Clause con una cláusula no comercial) |
| Códec SBC de Bluedroid | codificador portado a Rust; el decodificador y el códec mSBC del micrófono, de la copia incluida en BTstack | la de BTstack | Apache-2.0 |
| rijndael | incluido en BTstack (`3rd-party/rijndael`) | la de BTstack | Dominio público |
| liblc3 (lc3-google) | incluido en BTstack (`3rd-party/lc3-google`) | la de BTstack | Apache-2.0 |
| micro-ecc | incluido en BTstack (`3rd-party/micro-ecc`) | la de BTstack | BSD-2-Clause |
| libldac (AOSP) | submódulo de git | android-15.0.0_r36-4-geeee1a3 | Apache-2.0 |
| libopenaptx | submódulo de git | 0.2.0 (no actualizar) | LGPL-2.1+ |
| fdk-aac | submódulo de git | v3.0.0 | FDK AAC License |
| Codificador LHDC V5 | submódulo de git | la fijada | Apache-2.0 |
| Decodificador LHDC V5 | copia en `crates/codecs/lhdcv5-dec-sys` | la copiada | Apache-2.0 |
| Decodificador LDAC (libldacdec) | submódulo de git | la fijada | MIT |
| libopus | submódulo de git | v1.6.1 | BSD-3-Clause |
| Codificador SSC | submódulo de git | la fijada | BSD-3-Clause |
| GPUI, crates de Rust | Cargo | `Cargo.lock` | MIT / Apache-2.0 y otras (`licenses/third-party/rust-crates.txt` en la versión publicada) |

{: .warning }
Como BTstack se enlaza en el programa, cualquier BlueCaster que compile solo puede usarse y redistribuirse con fines personales y no comerciales, aunque el código fuente de BlueCaster en sí tenga licencia dual Apache-2.0 o MIT.

Encontrará todos los detalles de las licencias en [THIRD_PARTY_LICENSES.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/THIRD_PARTY_LICENSES.md).
