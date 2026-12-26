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
- **Python 3.11 o posterior** para las comprobaciones (`tools/check_lang.py`) y la [prueba con el emulador](#emu)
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
| `bluecaster-driver.exe` | El auxiliar elevado que asigna / restaura el controlador WinUSB |

{: .note }
Mantenga los tres programas en la misma carpeta.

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

En Linux puede compilar el programa de línea de comandos, `bluecaster-core`, y su programa auxiliar `bluecaster-hci-open`. No hay ventana. En Ubuntu 24.04 o Debian, instale los paquetes necesarios y después compile:

```bash
sudo apt install build-essential cmake pkg-config libpipewire-0.3-dev libclang-dev
cargo build --release -p bluecaster-core-exe -p bluecaster-hci-open
```

Las pruebas que capturan sonido necesitan además los paquetes `pipewire`, `pipewire-bin` y `wireplumber`. Las pruebas se ejecutan en su propia sesión de PipeWire, separada de la del escritorio:

```bash
python3 tools/emu/pipewire_session.py cargo test -p audio-capture --test pipewire -- --test-threads 1
```

Inicie el programa con `target/release/bluecaster-core --cli`. La [guía de instalación](setup#linux) explica cómo preparar el acceso al adaptador y elegir qué enviar.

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
│   │   ├── driver/         bluecaster-driver.exe: asignar / restaurar WinUSB (elevado)
│   │   └── hci-open/       bluecaster-hci-open: toma un controlador HCI del kernel (Linux)
│   ├── lang/               Localización (en.json es el original; tools/check_lang.py comprueba los demás)
│   └── resources/          Icono y manifiesto
├── crates/                 Bibliotecas, una carpeta por capa
│   ├── audio/              audio-capture, audio-render, audio-devices, audio-driver-proto, pcm-link, resample, test-signal
│   ├── codecs/             codec, codec-api, codec-sbc … codec-g722, a2dp-caps, a2dp-sink, aptx-adaptive (codificador aptX Adaptive), le-game-codec,
│   │                       sbc-voice-sys y los crates -sys de los codificadores
│   ├── processing/         pipeline, media-queue, le-stream, multi-output, chain-api, spatial-matrix, dsp, speaker-layout
│   ├── profiles/           le-audio, auracast, voice-link, lan-audio, hid-types, hid-input, input-helper, link-api, vendor-control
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
├── packaging/              Linux: regla de udev y scripts para el acceso al adaptador; macOS: script para empaquetar la aplicación
├── compat/                 Encabezados de compatibilidad MSVC para el código de AOSP
├── docs/                   Documentación (este sitio)
├── extern/                 Bibliotecas de terceros en C (submódulos de git)
│   ├── btstack/            Pila Bluetooth BTstack
│   ├── libldac/            Codificador LDAC de AOSP
│   ├── libopenaptx/        Codificador aptX / aptX HD / aptX LL
│   ├── fdk-aac/            Codificador AAC de Fraunhofer
│   ├── lhdcv5-enc/         Codificador LHDC V5
│   ├── opus/               libopus (codificador Opus)
│   └── ssc-enc/            Codificador SSC (Samsung Scalable Codec)
└── tools/
    ├── a2dp_decode/        bluecaster_decode: comprueba / decodifica el flujo multimedia de una captura HCI (.pklg)
    ├── bluecaster-emu/     Adaptadores Bluetooth virtuales para pruebas sin hardware
    ├── bluecaster-emu-test/ Ejecutor de pruebas que sustituye poco a poco a emu/run_test.py
    ├── bt-virtual-controller/ Controladores Bluetooth virtuales, la biblioteca que usa bluecaster-emu
    ├── emu/                Prueba de extremo a extremo frente a un receptor Bluetooth virtual (Python)
    ├── linux_sink/         bluecaster_sink: receptor A2DP de medición en Linux (Python, Bumble)
    ├── nrf5340-hci/        Firmware que convierte un nRF5340 DK en un adaptador para Auracast
    ├── sign-update/        Firma el instalador para las actualizaciones desde la aplicación
    ├── ui-shot/            Hace capturas de las pantallas de la ventana
    ├── check_lang.py       Comprueba los archivos de idioma
    └── check_layers.py     Comprueba las dependencias entre las capas de crates
```

## Pruebas {#tests}

```bash
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
python tools/check_lang.py
python tools/check_layers.py
```

`cargo test --workspace` también prueba la ventana. `ui-model` contiene las reglas de las pantallas, las traducciones y el formato, y no necesita ninguna ventana para ejecutarse.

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

## Pruebas sin hardware (tools/emu) {#emu}

`tools/emu` transmite todos los códecs desde BlueCaster a un receptor Bluetooth virtual en el mismo PC, sin adaptador ni auriculares.

- Funciona en Windows, Linux y macOS. Los comandos siguientes son para Windows. En Linux, la CI solo ejecuta algunos casos de SBC y del [dispositivo de depuración](../debug-peer); en macOS, solo un caso de SBC.
- Necesita **CMake** (incluido con Visual Studio) para la herramienta de decodificación.

```bash
python tools/emu/setup_env.py                       # una vez: crea tools/emu/.venv con paquetes de versión fija
cmake -S tools/a2dp_decode -B build/a2dp_decode     # una vez: la herramienta de decodificación
cmake --build build/a2dp_decode --config Release
cargo build --release -p bluecaster-core-exe
python tools/emu/run_test.py                        # todos los códecs y casos de negociación
python tools/emu/run_test.py --jobs 8               # lo mismo, pero 8 casos a la vez
```

### Cómo funciona {#how-it-works}

```mermaid
flowchart LR
    subgraph emu["emu_sink.py (Bumble)"]
        c1["Controlador virtual 1"] <-->|"enlace dentro<br>del proceso"| c2["Controlador virtual 2"]
        c2 <--> sink["Receptor A2DP"]
    end
    core["bluecaster-core.exe<br>--cli"] <-->|"H4 over TCP<br>(127.0.0.1)"| c1
    core -->|"bluecaster.pklg"| dec["bluecaster_decode"]
    sink -->|"sink.pklg"| dec
```

1. `emu_sink.py` ejecuta dos controladores virtuales de [Bumble](https://github.com/google/bumble) sobre un enlace dentro del proceso.
   - El receptor ofrece SBC (compatible con SBC XQ), AAC, aptX, aptX HD, aptX LL, LDAC, LHDC V5, FastStream, Opus, Opus 05, aptX Adaptive y SSC.
2. `run_test.py` ejecuta `bluecaster-core.exe --cli` para cada códec con opciones de desarrollo:
   - `--hci-tcp`: controlador virtual en lugar de WinUSB
   - `--test-tone`: 1 kHz a la izquierda / 1.5 kHz a la derecha en lugar del audio del sistema
   - `--duration`
   - `--hci-capture`
   - La variable de entorno `BLUECASTER_CONFIG_DIR` hace que BlueCaster use una carpeta de configuración aparte, de modo que el emparejamiento con el receptor virtual nunca toca sus claves de enlace reales.
3. Después, `bluecaster_decode` comprueba ambas capturas HCI (la del receptor con `--received`).

### Cuándo supera la prueba un códec {#when-a-codec-passes}

Un códec supera la prueba cuando se cumple todo esto:

- se negoció el códec solicitado
- `bluecaster_decode` no encuentra ningún problema ni en el lado emisor ni en el receptor
- el receptor recibió todos los paquetes multimedia y todas las tramas que envió BlueCaster, y se envió al menos el 90 % de la duración de audio solicitada
- el audio decodificado es idéntico en ambos lados y coincide con el tono de prueba (salvo en LDAC, LHDC V5 y aptX Adaptive, que no tienen decodificador de código abierto)

### Opciones {#options}

| Opción | Descripción |
|:-------|:------------|
| `--codecs sbc aac ...` | Probar solo estos códecs (`sbc sbcxq aac aptx aptxhd aptxll ldac lhdcv5 faststream opus opus05`) o casos de negociación (frecuencias de muestreo, bitpools bajos, configuraciones de tramas SBC, aptX Adaptive, SSC, ...; `-h` los enumera); predeterminado: todos |
| `--le-audio [case ...]` | Ejecutar en su lugar los casos de LE Audio (predeterminado: todos) |
| `--auracast [case ...]` | Ejecutar en su lugar los casos de Auracast (predeterminado: todos) |
| `--scan [case ...]` | Ejecutar en su lugar los casos de búsqueda de dispositivos (`eir`, `name-request`, `le-audio`) |
| `--sink [case ...]` | Ejecutar en su lugar los casos de la herramienta de receptor A2DP: un teléfono simulado envía a BlueCaster la transmisión de cada códec. También se prueban el volumen, una transmisión simultánea a unos auriculares y la transmisión de BlueCaster a BlueCaster |
| `--link [case ...]` | Ejecutar en su lugar los casos de enlace (desconexiones, reconexiones, conexiones que abre el dispositivo; `-h` los enumera) |
| `--voice [case ...]` | Ejecutar en su lugar los casos del micrófono del auricular (HFP) |
| `--le-pairing [case ...]` | Ejecutar en su lugar los casos que emparejan un mismo dispositivo por LE y por Classic |
| `--multi [case ...]` | Ejecutar en su lugar los casos con varios auriculares a la vez |
| `--asha [case ...]` | Ejecutar en su lugar los casos de audífonos |
| `--hid [case ...]` | Ejecutar en su lugar los casos de teclados y ratones |
| `--peer [case ...]` | Ejecutar en su lugar los casos del [dispositivo de depuración](../debug-peer) |
| `--jobs <n>` | Número de casos que se ejecutan a la vez (predeterminado 1) |
| `--duration <s>` | Segundos de transmisión por códec (predeterminado 5) |
| `--max-packet <bytes>` | Se pasa a BlueCaster (tamaño máximo del paquete multimedia, consulte [Uso](usage)) |
| `--bluecaster <exe>` | El núcleo que se prueba (predeterminado `target/release/bluecaster-core.exe`) |
| `--decoder <exe>` | La herramienta de decodificación (predeterminado `<build-dir>/a2dp_decode/<config>/bluecaster_decode.exe`) |
| `--rust-controller <program>` | Ejecutar los casos con los adaptadores virtuales de este `bluecaster-emu` en lugar de los de Bumble (solo algunos casos; `-h` los enumera) |
| `--build-dir <dir>`, `--config <cfg>` | Dónde se compiló la herramienta de decodificación (predeterminado `build`, `Release`) |
| `--base-port <port>` | Primer puerto TCP (predeterminado 9101; los casos de LE Audio usan +100); cámbielo para ejecutar varias pruebas a la vez |
| `--out <dir>` | Carpeta de salida (predeterminado `tools/emu/out`) |

### Resultados {#results}

- Para cada códec, `tools/emu/out/<codec>/` contiene las capturas (`bluecaster.pklg`, `sink.pklg`), los registros, los informes de `bluecaster_decode` y los archivos WAV decodificados.
- El código de salida es 0 cuando todos los códecs superan la prueba.

{: .note }
El enlace virtual no tiene radio. La prueba comprueba la codificación, la paquetización, la señalización AVDTP / L2CAP y la interoperabilidad con una pila Bluetooth independiente (Bumble). No comprueba las condiciones de radio, la temporización en hardware real ni cómo reproducen el audio unos auriculares reales.

Los paquetes de Bumble son solo herramientas de prueba y no forman parte de BlueCaster (consulte THIRD_PARTY_LICENSES.md).

### Receptor en Linux (emu_vhci.py) {#linux-receiver-emu_vhcipy}

`emu_vhci.py` hace lo mismo con la pila Bluetooth de Linux.

- En Linux, `emu_vhci.py` conecta un adaptador virtual a BlueZ a través de `/dev/vhci`.
- El receptor de medición `tools/linux_sink` usa entonces ese adaptador como uno real.
- Así se prueba el receptor sin hardware, opcionalmente con paquetes multimedia perdidos o retenidos (`--drop`, `--stall`).
- Consulte `tools/linux_sink/README.md`.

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
| libopus | submódulo de git | v1.6.1 | BSD-3-Clause |
| Codificador SSC | submódulo de git | la fijada | BSD-3-Clause |
| GPUI, crates de Rust | Cargo | `Cargo.lock` | MIT / Apache-2.0 y otras (`licenses/third-party/rust-crates.txt` en la versión publicada) |

{: .warning }
Como BTstack se enlaza en el programa, cualquier BlueCaster que compile solo puede usarse y redistribuirse con fines personales y no comerciales, aunque el código fuente de BlueCaster en sí tenga licencia dual Apache-2.0 o MIT.

Encontrará todos los detalles de las licencias en [THIRD_PARTY_LICENSES.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/main/THIRD_PARTY_LICENSES.md).
