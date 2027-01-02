---
title: Instalación
layout: default
parent: Inicio
nav_order: 1
---

# Instalación
{: .no_toc }

## Contenido
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Requisitos previos {#prerequisites}

- **Windows 10 / 11** (x64 o ARM64)
- **Un adaptador Bluetooth USB para BlueCaster.** Lo mejor es un adaptador aparte. Un adaptador USB integrado también sirve, pero entonces Windows se queda sin Bluetooth propio (consulte el [Paso 2](#winusb)).

BlueCaster asigna el controlador WinUSB desde la propia aplicación, así que no necesita [Zadig](#zadig).

¿Usa Linux o un Mac? Consulte [Linux](#linux) o [macOS](#macos). La compatibilidad con ambos es experimental.

## Instalar BlueCaster {#installing-bluecaster}

Cada [versión](https://github.com/SeiyaFunaokaJP/BlueCaster/releases) se publica en dos formatos con los mismos archivos.

| | Instalador | Portable |
|:--|:--|:--|
| Archivo (x64) | `BlueCaster-<version>-win64-setup.exe` | `BlueCaster-<version>-win64-portable.zip` |
| Archivo (ARM64) | `BlueCaster-<version>-arm64-setup.exe` | `BlueCaster-<version>-arm64-portable.zip` |
| Cómo se inicia | Entrada **BlueCaster** del menú Inicio | Extráigalo en cualquier carpeta y ejecute `bluecaster.exe` |
| Actualizaciones | **Configuración > Actualizaciones > Actualizar ahora** | La aplicación solo avisa |
| Ubicación de los programas | `%LOCALAPPDATA%\BlueCaster\` | Donde lo extraiga |

- El instalador no necesita derechos de administrador y añade un desinstalador.
- La versión portable necesita `bluecaster.exe`, `bluecaster-core.exe` y `bluecaster-driver.exe` en la misma carpeta.
- Ambos formatos guardan la configuración, los perfiles, las claves de enlace y el firmware en `%APPDATA%\BlueCaster`, así que puede cambiar de uno a otro.

{: .warning }
La desinstalación elimina `%APPDATA%\BlueCaster`, salvo que desactive **Eliminar los datos de usuario**.

¿Actualiza desde la v1 o la 2.0.x (A2DP Windows Bridge)? Ejecute el instalador sobre la versión anterior. La configuración y los emparejamientos se conservan ([detalles](upgrading#from-v1)).

## Paso 1: Configuración inicial {#first-run}

Conecte el adaptador Bluetooth USB e inicie BlueCaster. El **Asistente de configuración** le lleva hasta la primera conexión en cuatro pasos.

- El asistente se abre cuando aún no hay ningún dispositivo de audio o ningún adaptador con WinUSB.
- **Configurar más tarde** omite el resto. **Configuración > Avanzado > Ejecutar la configuración inicial** vuelve a abrir el asistente.

### 1. Elegir el adaptador {#1-choose-the-adapter}

- Si falta su adaptador, conéctelo y pulse **Actualizar**.
- Los adaptadores marcados como **No compatible** no se pueden elegir.

### 2. Controlador y firmware {#2-driver-and-firmware}

**Preparar este adaptador** reemplaza el controlador del adaptador por WinUSB ([Paso 2](#winusb)) y descarga el firmware de Realtek que necesite ([Firmware](#firmware)). Windows solicita permiso de administrador.

{: .warning }
Los dispositivos que Windows emparejó a través de este adaptador, como un teclado o un ratón, dejan de funcionar en Windows mientras BlueCaster usa el adaptador. **Preparar este adaptador** los muestra primero, y **Cancelar** los mantiene en funcionamiento. Los dispositivos con su propio receptor USB no se ven afectados.

### 3. Encontrar los dispositivos de audio {#3-find-your-audio-devices}

1. Ponga el dispositivo de audio en modo de emparejamiento. La búsqueda empieza automáticamente.
2. Pulse **Conectar** junto al dispositivo, o escriba su dirección y pulse **Usar**.
3. BlueCaster guarda el dispositivo con el códec en Automático (el mejor que admite el dispositivo) y se conecta.

- **Añadir un dispositivo** desconecta el dispositivo actual y busca otro.
- **Importar emparejamientos de Windows** trae los dispositivos que Windows emparejó a través de este adaptador ([Paso 3](#headphones)).
- **Siguiente** funciona también sin dispositivo. Puede añadir dispositivos más tarde en **Dispositivos de audio**.

#### Cables virtuales {#virtual-cables}

BlueCaster elige el origen de salida y el cable del micrófono de un dispositivo nuevo según los cables instalados ([detalles](usage#microphone-cables)).

| Cable | Recomendado para | En el asistente |
|:--|:--|:--|
| Hi-Fi Cable | El sonido (añade el menor retardo) | **Descargar** abre la página de VB-Audio |
| VB-CABLE | El micrófono de los auriculares | **Instalar** descarga e instala el paquete de VB-Audio (1,3 MB) |

- Si no aparece la solicitud de permisos de administrador para VB-CABLE, reinicie Windows.
- Si instala un cable más tarde, BlueCaster vuelve a configurar los dispositivos que configuró automáticamente.

{: .note }
Ambos cables son donationware de VB-Audio ([vb-cable.com](https://vb-cable.com/)). BlueCaster no incluye VB-CABLE, y las donaciones van a VB-Audio. Las empresas y otras organizaciones necesitan una licencia por instalación ([licencias](https://vb-audio.com/Services/licensing.htm)).

### 4. Configuración general {#4-general-settings}

Las mismas opciones están en Configuración. La primera configuración activa **Iniciar con Windows** e **Iniciar en la bandeja**.

## Paso 2: Asignar WinUSB al adaptador {#winusb}

BlueCaster controla el adaptador directamente mediante WinUSB, el controlador USB genérico incluido en Windows.

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 60
---
flowchart LR
    win["Controlador de Windows<br>El adaptador funciona en Windows"] -->|"Preparar este adaptador"| usb["WinUSB<br>El adaptador funciona en BlueCaster"]
    usb -->|"Restaurar el controlador original"| win
```

**Preparar este adaptador**, en el asistente, lo hace por usted. Para hacerlo a mano, haga clic en **Reemplazar por el controlador WinUSB** en la pantalla **Adaptador**.

Si la línea del controlador muestra **Reconecte o reinicie Windows**, desconecte el adaptador y vuelva a conectarlo (si es un adaptador integrado, reinicie Windows). Hasta entonces, la conexión falla con `failed to initialize WinUSB (error 50)`.

{: .warning }
Mientras el adaptador tiene WinUSB, el Bluetooth de Windows no puede usarlo. Si cede a BlueCaster un adaptador integrado, **el PC se queda sin Bluetooth de Windows** (ni ratones, ni teclados, ni otros dispositivos de audio) hasta que restaure su controlador.

### Devolver el adaptador a Windows {#giving-the-adapter-back-to-windows}

**Restaurar el controlador original**, en la pantalla **Adaptador**, devuelve el adaptador al Bluetooth de Windows.

- Windows usa un solo adaptador Bluetooth a la vez. Si hay otro adaptador activo, deshabilítelo en el Administrador de dispositivos y vuelva a conectar este.
- Los auriculares que Windows tenía emparejados a través de este adaptador se conectan en Windows sin volver a emparejarlos. BlueCaster pasa la clave nueva a Windows.
- Los dispositivos LE (LE Audio) deben volver a emparejarse en Windows. El modo de desarrollador puede intentar pasar también las claves LE ([Opciones avanzadas](advanced#developer-debug)).

### Al desinstalar {#when-you-uninstall}

| Opción | Qué hace | Predeterminado |
|:--|:--|:--|
| **Restaurar el controlador Bluetooth original** | Restaura cada adaptador al que BlueCaster asignó WinUSB | Activada |
| **Eliminar los datos de usuario** | Elimina la configuración, los códecs, los emparejamientos y el firmware de `%APPDATA%\BlueCaster` | Activada |
| **Quitar VB-CABLE**, **Quitar Hi-Fi Cable** | Desinstala el cable virtual | Desactivada, porque otras aplicaciones pueden usarlo |

- Para los adaptadores configurados con Zadig, **Restaurar el controlador Bluetooth original** está desactivada de forma predeterminada. Si la activa, Windows elige su controlador.
- Las actualizaciones y una desinstalación silenciosa (`/S`) conservan WinUSB y los datos de usuario.

### Usar Zadig en su lugar {#zadig}

Un controlador WinUSB instalado con [Zadig](https://zadig.akeo.ie/) funciona igual de bien:

1. En Zadig, elija **Options > List All Devices**.
2. Seleccione su adaptador Bluetooth USB.
3. Seleccione **WinUSB** y haga clic en **Replace Driver**.

### A mano en el Administrador de dispositivos {#device-manager}

Use el Administrador de dispositivos (clic derecho en **Inicio**) si el adaptador no aparece en la lista de BlueCaster o falla un botón de la pantalla **Adaptador**. Ambas tareas requieren permisos de administrador.

**Reemplazar por el controlador WinUSB**

1. Busque el adaptador en **Bluetooth**. **Ver > Dispositivos por conexión** ayuda a distinguirlo del Bluetooth integrado.
2. Haga clic derecho en el adaptador > **Actualizar controlador** > **Buscar controladores en mi equipo** > **Elegir en una lista de controladores disponibles en el equipo**.
3. Si Windows pide un tipo de dispositivo, elija **Dispositivos de bus serie universal**.
4. Desmarque **Mostrar hardware compatible**, elija **Dispositivo WinUsb** como fabricante y como modelo, haga clic en **Siguiente** y confirme.
5. Reinicie BlueCaster o vuelva a abrir la pantalla **Adaptador**.

**Restaurar el controlador original**

1. En **Dispositivos de bus serie universal**, haga clic derecho en el adaptador > **Desinstalar el dispositivo**. Si el controlador vino de Zadig, marque también **Intentar quitar el controlador de este dispositivo**.
2. Desconecte el adaptador y vuelva a conectarlo. Windows instala su propio controlador.
3. Si después el adaptador muestra una marca amarilla (por ejemplo, el código 31), elija **Actualizar controlador** > **Buscar controladores en mi equipo** > **Elegir en una lista de controladores disponibles en el equipo** > **Adaptador Bluetooth genérico**.

## Paso 3: Encontrar los auriculares {#headphones}

Ponga los auriculares en modo de emparejamiento y pulse **Añadir un dispositivo > Buscar dispositivos** en **Dispositivos de audio**. La búsqueda dura 30 segundos. En el asistente, la búsqueda continúa hasta que se conecta un dispositivo.

### Escribir la dirección a mano {#entering-the-address-by-hand}

Si la búsqueda no encuentra los auriculares, escriba su dirección Bluetooth en **Manual:** y haga clic en **Usar**. Sirve cualquier formato habitual, como `AA:BB:CC:DD:EE:FF` o `AABBCCDDEEFF`.

Para ver la dirección de unos auriculares emparejados con Windows, abra **Configuración > Bluetooth y dispositivos**, haga clic en el dispositivo y después en **Propiedades**.

### Importar emparejamientos de Windows {#importing-pairings-from-windows}

Los auriculares que Windows emparejó a través de este adaptador pueden conservar ese emparejamiento.

- **Importar emparejamientos de Windows**, en el asistente, los muestra. Los dispositivos importados se conectan sin modo de emparejamiento.
- **Añadir de todos modos** vuelve a emparejar un dispositivo así como dispositivo nuevo.

Consulte [Uso](usage) para todo lo demás.

---

## Firmware (adaptadores Realtek) {#firmware}

Los adaptadores basados en Realtek (como el TP-Link UB500) necesitan el firmware de Realtek. Los adaptadores CSR no necesitan ninguno. Para otros chips, consulte [Adaptadores recomendados](#adapters).

{: .note }
Sin el firmware, un adaptador Realtek se abre igualmente y parece estar bien, pero la conexión o la transmisión fallan. Un adaptador conserva el firmware cargado hasta que pierde la alimentación, así que quitar los archivos no tiene efecto hasta que se reinicie el PC o se vuelva a conectar el adaptador.

### En la aplicación (descarga guiada) {#in-the-app-guided-download}

La pantalla **Adaptador** y el asistente muestran el estado del firmware. **Firmware no encontrado** indica también qué archivos faltan. **No necesita archivos de Realtek** significa que el chip está en **No Realtek**.

**Descargar firmware** descarga los archivos de linux-firmware (kernel.org), los comprueba y los guarda en la carpeta de firmware. Los archivos no forman parte de BlueCaster y solo se descargan cuando usted lo pide.

### Descarga manual {#manual-download}

1. **Abrir página de descarga** abre [linux-firmware/rtl_bt](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/rtl_bt). Descargue los archivos `.bin` de firmware y de configuración de su chip (como `rtl8761bu_fw.bin` y `rtl8761bu_config.bin`).
2. **Abrir carpeta de firmware** abre `%APPDATA%\BlueCaster\firmware`. Coloque allí ambos archivos.

{: .note }
Estos archivos propietarios de Realtek proceden del proyecto linux-firmware. Consulte [WHENCE](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/WHENCE) para conocer las condiciones de redistribución.

### RTL8761B con el controlador de Windows de Realtek {#rtl8761b-with-realteks-windows-driver}

Si el controlador de Windows de Realtek está instalado, un adaptador RTL8761B (como el TP-Link UB500) no necesita ninguna descarga. BlueCaster usa el firmware del controlador.

Para cargar en su lugar los archivos de la carpeta de firmware, seleccione **Usar firmware personalizado** en el recuadro de firmware del adaptador. **Usar el firmware del controlador** vuelve atrás.

### Otros fabricantes {#other-vendors}

En los adaptadores de otros fabricantes, una etiqueta indica de dónde viene el firmware:

| Etiqueta | Fabricante | Notas |
|:--|:--|:--|
| **Del controlador de MediaTek** | MediaTek | Mantenga instalado el controlador de Windows del fabricante |
| **Del controlador de Qualcomm** | Qualcomm | Mantenga instalado el controlador de Windows del fabricante |
| **Del controlador Wi-Fi** | Marvell | Mantenga el Wi-Fi activado |
| **De la carpeta de firmware** | Intel | Consulte [Detalles de Intel](#intel-details) |
| **Opcional** | Broadcom | Consulte [Detalles de Broadcom](#broadcom-details) |
| **No necesario** | CSR, Barrot, Actions, Realtek RTL8761C | |

Después de la carga, la etiqueta indica **Cargado** o **No cargado**.

### Opción Chip Bluetooth {#bluetooth-chip-setting}

La lista **Chip Bluetooth** de la pantalla **Adaptador** decide si BlueCaster carga firmware de Realtek:

| Opción | Significado |
|:-------|:--------|
| **Automático** (predeterminado) | Elige el chip de los adaptadores Realtek conocidos. Los demás adaptadores no reciben firmware de Realtek |
| **No Realtek** | No carga nunca firmware de Realtek |
| **RTL8761BU**, **RTL8822CU**, ... | Para un adaptador Realtek que Automático no reconoce, como un producto OEM |
| **Custom** | Carga `custom_fw.bin` y `custom_config.bin` de la carpeta de firmware en lugar de los archivos propios del chip. Solo para adaptadores Realtek que reconoce Automático |

{: .warning }
No elija un chip Realtek ni **Custom** para un adaptador que no sea Realtek. Es posible que el adaptador no llegue a iniciarse.

---

## Adaptadores recomendados {#adapters}

Los adaptadores USB Bluetooth 5.0+ funcionan mejor con tasas de bits altas como las de LDAC. [Hardware verificado](hardware) recoge los adaptadores y auriculares que han probado los usuarios.

| Chipset | Productos de ejemplo | Firmware | Notas |
|:--------|:-----------------|:---------|:------|
| Realtek | TP-Link UB500, RTL8761BU | Del controlador de Realtek, o [descárguelo](#firmware) | El más probado |
| Realtek | RTL8852BD (`0BDA:B853`), RTL8852BT | Del controlador de Windows de Realtek, o el archivo que indica el registro | Aún no se ha probado en hardware real |
| Realtek | RTL8922A (`0BDA:D922`) | Del controlador de Windows de Realtek, o el archivo que indica el registro | Funciona, también con LE Audio |
| Realtek | Adaptadores RTL8761C (ASUS USB-BT540, USB-BT600, Edimax `7392:F611`) | No necesita | Funcionan sin más |
| Realtek | RTL8922D | – | No compatible ([ayude a añadir uno](chip-support)) |
| CSR | Adaptadores CSR8510 | No necesita | Funcionan sin más |
| Barrot | Adaptadores Bluetooth 5.3 / 5.4 / 6.0 (`33FA:0001`, `33FA:0010`, `33FA:0012`) | No necesita | Por ahora, dos informes de usuarios |
| Barrot | Adaptadores Bluetooth 6.0 (`33FA:0013`, `33FA:0014`) | No necesita | Aún no se ha probado en hardware real |
| Marvell | Microsoft Surface Pro / Surface Book (88W8897) | Del controlador Wi-Fi: mantenga el Wi-Fi activado | Aún no se ha probado en hardware real |
| Actions | Adaptadores ATS2851 (`10D7:B012`) | No necesita | Aún no se ha probado en hardware real |
| Broadcom | ASUS BT400 (BCM20702), otros BCM20702 / BCM20703 / BCM43142 | Parche opcional ([detalles](#broadcom-details)) | Funciona sin el parche |
| Intel | 7260 / 3160 / 7265 / 3165 / 3168 / 8260 / 8265 / 9260 / 9560 / AX200 / AX201 / AX210 / AX211 | `ibt-*.sfi` + `ibt-*.ddc` ([detalles](#intel-details)) | La lectura de los archivos desde el controlador de Intel aún no se ha probado en hardware real |
| MediaTek | MT7925, MT7927, MT7922, MT7921, MT7920, MT7902 (AMD RZ717, RZ738, RZ616, RZ608) | `BT_RAM_CODE_MT*_hdr.bin` del controlador de MediaTek, o de `mediatek/` de linux-firmware | Los MT7927, MT7920 y MT7902 aún no se han probado en hardware real |
| MediaTek | MT7663 | El archivo de parche del controlador de MediaTek, o el archivo que indica el registro | Aún no se ha probado en hardware real |
| Qualcomm | WCN785x (FastConnect 7800) | Del controlador de Qualcomm, o de `qca/` de linux-firmware | Funciona, también el micrófono. Un informe de usuario hasta ahora |
| Qualcomm | QCA61x4, QCA9377, WCN6855 (FastConnect 6900) | Del controlador de Qualcomm, o de `qca/` de linux-firmware | Aún no se ha probado en hardware real |
| Qualcomm Atheros | AR3012 y otros AR30xx (portátiles antiguos) | Del controlador de Qualcomm Atheros, o los archivos que indica el registro | Aún no se ha probado en hardware real |
| MediaTek, Qualcomm | MT7935, MT7630, MT7650, QCA6290 | – | No compatibles ([ayude a añadir uno](chip-support)) |

Los archivos de linux-firmware, o los que indica el registro, van en la carpeta de firmware.

### Elegir entre varios adaptadores {#choosing-between-several-adapters}

Si eligió uno de varios adaptadores en el **Asistente de configuración**, BlueCaster usa ese. De lo contrario, BlueCaster usa el primer adaptador con WinUSB que encuentra. Para usar otro, pulse **Usar este adaptador** en su tarjeta, en la pantalla **Adaptador**.

### Detalles de Broadcom {#broadcom-details}

- BlueCaster carga el parche del controlador de Windows de Broadcom, si está instalado. Un archivo PatchRAM `.hcd` en la carpeta de firmware tiene prioridad.
- Si falla el parche, BlueCaster le pide que vuelva a conectar el adaptador y después omite el parche.
- El parche del controlador aún no se ha probado en hardware real.

### Detalles de Intel {#intel-details}

- Tras un arranque en frío, el adaptador necesita los archivos `ibt-*.sfi` e `ibt-*.ddc` que indica el registro.
- BlueCaster los lee del controlador de Windows de Intel, si está instalado. Si no, coloque en la carpeta de firmware los archivos de `intel/` de linux-firmware.
- Los 7260 / 3160 / 7265 / 3165 / 3168 no necesitan archivos.

---

## Linux (experimental) {#linux}

Todavía no hay una versión para Linux, pero puede compilar BlueCaster [desde el código fuente](building#linux). BlueCaster aún no se ha probado en Linux con adaptadores USB reales, ni su ventana en un escritorio Linux real. Esta guía usa `bluecaster-core`, el programa de línea de comandos de BlueCaster.

En Linux no hace falta instalar ningún controlador. BlueCaster puede usar un adaptador de dos formas y elige una automáticamente:

| | Mediante el controlador del sistema | Directamente |
|:--|:--|:--|
| Adaptadores | Todos los adaptadores Bluetooth compatibles con Linux, incluidos los integrados | Solo algunos adaptadores USB |
| Micrófono de los auriculares | No compatible | Compatible, aún sin probar con hardware |
| Preparación | Instalar un pequeño programa auxiliar | Instalar una regla de udev |
| Opción para usarla siempre | `--adapter-way system` | `--adapter-way direct` |

Empiece por el controlador del sistema, que funciona con la mayoría de los adaptadores. Si prepara las dos formas, BlueCaster elige según el chip del adaptador:

- **El chip no necesita firmware:** BlueCaster usa el adaptador directamente.
- **El chip necesita firmware:** BlueCaster usa el controlador del sistema, que ya ha cargado el firmware. Para usar el micrófono de los auriculares con un adaptador de este tipo, cambie **Adaptador > Acceso al adaptador** a **Directo** o añada `--adapter-way direct`.

Ninguna de las dos formas se ha probado todavía con LE Audio en adaptadores reales.

{: .warning }
Mientras BlueCaster usa un adaptador, el Bluetooth del sistema no puede usar ese adaptador. Los teclados, ratones y demás dispositivos conectados a través de ese adaptador se desconectan.

### Instalar los paquetes Debian {#linux-package}

En Debian y Ubuntu, dos paquetes instalan BlueCaster y preparan las dos formas a la vez, así que puede omitir los pasos manuales que siguen.

- **`bluecaster`:** La ventana de BlueCaster.
- **`bluecaster-core`:** El programa que reproduce el audio, además de la preparación del adaptador. La ventana necesita este paquete.

Todavía no hay paquetes para descargar, pero puede crearlos usted:

1. Instale los [requisitos de compilación](building#linux) y cargo-about:

   ```bash
   cargo install cargo-about --locked
   ```

2. Compile BlueCaster y, después, cree los paquetes:

   ```bash
   cargo build --release --locked -p bluecaster-core-exe -p bluecaster-hci-open
   cargo build --release --locked -p bluecaster-ui
   sh packaging/linux/build-deb.sh
   ```

3. Instale los paquetes:

   ```bash
   sudo apt install ./target/dist/bluecaster_*.deb ./target/dist/bluecaster-core_*.deb
   ```

4. Si el adaptador ya estaba conectado, desconéctelo y vuelva a conectarlo.

Ahora puede abrir BlueCaster desde el menú de aplicaciones. Para usar la línea de comandos, ejecute `bluecaster-core` desde cualquier carpeta.

- **Sin escritorio:** Instale solo el paquete `bluecaster-core`. Así, BlueCaster se ejecuta en segundo plano o desde la línea de comandos.
- **Actualizaciones:** Cree e instale los paquetes nuevos. No hace falta ejecutar ningún script al terminar.
- **Desinstalación:** Ejecute `sudo apt remove bluecaster bluecaster-core`. Su configuración y sus emparejamientos se conservan.
- **Instalación manual anterior:** Elimine los archivos antiguos con `sudo rm -rf /usr/local/libexec/bluecaster /etc/udev/rules.d/60-bluecaster.rules`.

### Iniciar BlueCaster al iniciar sesión {#linux-autostart}

Si instaló los paquetes, BlueCaster puede ejecutarse en segundo plano desde que inicia sesión. Elija uno de estos métodos:

- **Desde la ventana de BlueCaster:** Active **Configuración > General > Abrir al iniciar sesión**. Si también está activado **Iniciar en la bandeja**, solo aparece el icono de la bandeja. En un escritorio sin bandeja del sistema, se abre la ventana en su lugar.

- **Con systemd:** BlueCaster también se reinicia automáticamente si se bloquea.

  ```bash
  systemctl --user enable --now bluecaster.service
  ```

  Para desactivarlo, ejecute `systemctl --user disable --now bluecaster.service`.

- **Con el inicio automático de su escritorio:** Use este método si no instaló la ventana y su sistema no tiene systemd.

  ```bash
  mkdir -p ~/.config/autostart
  cp /usr/share/doc/bluecaster-core/examples/BlueCaster.desktop ~/.config/autostart/
  ```

  Para desactivarlo, elimine `BlueCaster.desktop` de esa carpeta.

Mientras BlueCaster se ejecuta en segundo plano, otros programas pueden controlarlo a través de su [socket](integration#socket). Para cerrar BlueCaster, ejecute `bluecaster-core --quit`.

### Usar el controlador del sistema {#linux-system-driver}

1. Compile BlueCaster y su programa auxiliar:

   ```bash
   cargo build --release -p bluecaster-core-exe -p bluecaster-hci-open
   ```

2. Instale el programa auxiliar. El script necesita `setcap` (paquete `libcap2-bin` en Debian y Ubuntu, `libcap` en Fedora).

   ```bash
   sudo sh packaging/linux/install-helper.sh
   ```

3. Inicie BlueCaster con la dirección Bluetooth de sus auriculares:

   ```bash
   target/release/bluecaster-core --cli -d XX:XX:XX:XX:XX:XX
   ```

   Si también instaló la regla de udev y el chip de su adaptador no necesita firmware, añada `--adapter-way system`.

   Si los auriculares ya están emparejados en la configuración de Bluetooth del sistema, puede omitir `-d`: BlueCaster se conecta al primer dispositivo de audio emparejado. `target/release/bluecaster-core -l` muestra los dispositivos emparejados con sus direcciones. Aun así, debe emparejar los auriculares con BlueCaster, así que póngalos en modo de emparejamiento la primera vez.

- **Permisos:** El programa auxiliar abre el adaptador para BlueCaster, así que puede ejecutar BlueCaster sin `sudo`. Todos los usuarios de este equipo pueden usar el programa auxiliar.
- **Actualizaciones:** Vuelva a ejecutar el script de instalación después de actualizar BlueCaster.
- **Adaptador en uso:** Si BlueCaster indica que el adaptador está en uso, desactive el Bluetooth en la configuración del sistema e inténtelo de nuevo.
- **Bluetooth desactivado:** Si BlueCaster indica que el Bluetooth está desactivado, desactive el modo avión o active el Bluetooth en la configuración del sistema e inténtelo de nuevo.
- **Devolver el adaptador al sistema:** Cierre BlueCaster. Si el Bluetooth sigue desactivado, actívelo en la configuración del sistema.

### Usar el adaptador directamente {#linux-direct}

1. Instale la regla de udev desde la carpeta del código fuente:

   ```bash
   sudo cp packaging/linux/60-bluecaster.rules /etc/udev/rules.d/
   sudo udevadm control --reload
   ```

2. Desconecte el adaptador y vuelva a conectarlo.

- **Devolver el adaptador al sistema:** Cierre BlueCaster. Si el Bluetooth del sistema sigue sin poder usar el adaptador, desconecte el adaptador y vuelva a conectarlo.
- **Firmware:** BlueCaster busca primero en su propia carpeta de firmware y después en `/lib/firmware`. Los archivos comprimidos (`.zst`, `.xz`) de `/lib/firmware` también funcionan.
- **Adaptadores Realtek:** El cargador de firmware para adaptadores como el TP-Link UB500 es nuevo y aún no se ha probado en hardware real. Consulte [Chips Realtek en Linux](chip-support#realtek-chips-on-linux).

### Elegir el adaptador {#linux-choose-adapter}

Si su equipo tiene varios adaptadores, elija uno con `-u`. Para elegir cómo usa BlueCaster el adaptador, añada `--adapter-way` o, en la ventana, cambie **Adaptador > Acceso al adaptador**. Ambas opciones de línea de comandos funcionan con `--cli` y cuando BlueCaster [se ejecuta en segundo plano](integration#socket).

| Opción | Efecto |
|:--|:--|
| `-u 0bda:8771` | Usa el adaptador USB con este identificador de fabricante y producto |
| `-u hci0` | Usa el adaptador que el sistema llama `hci0`. `ls /sys/class/bluetooth` muestra los nombres |
| `--adapter-way auto` | Elige automáticamente cómo usar el adaptador (predeterminado) |
| `--adapter-way direct` | Usa siempre el adaptador directamente |
| `--adapter-way system` | Usa siempre el controlador del sistema |

Si desconecta el adaptador, vuelva a conectarlo en el mismo puerto USB. BlueCaster lo encontrará de nuevo, aunque su nombre `hci` haya cambiado.

### Elegir qué enviar {#linux-sound}

Para capturar el sonido, BlueCaster necesita [PipeWire](https://pipewire.org) con el gestor de sesiones WirePlumber. Las ediciones de escritorio actuales de Ubuntu, Fedora y Debian (con GNOME) usan PipeWire de forma predeterminada. En un sistema que usa PulseAudio, cambie primero a PipeWire.

| Opción | Envía | Sus altavoces |
|:-------|:------|:--------------|
| Ninguna | El sonido del dispositivo de salida predeterminado | Siguen sonando |
| `-m virtual` | Todo lo que las aplicaciones reproducen en el dispositivo de salida **BlueCaster** | En silencio |
| `-m virtual --audio-device <name>` | El sonido del dispositivo de salida cuyo nodo de PipeWire tiene ese nombre | En silencio, salvo que elija el dispositivo de los propios altavoces |
| `-m app --app <name>` | El sonido de una sola aplicación, por ejemplo `firefox` | Siguen sonando |

- **Para oír el sonido solo en los auriculares**, use `-m virtual`. BlueCaster añade un dispositivo de salida llamado **BlueCaster** y lo establece como predeterminado mientras transmite. Cuando termina la transmisión, BlueCaster restaura el dispositivo de salida predeterminado anterior.
- **Sin ninguna opción**, los altavoces también siguen sonando. Si silencia los altavoces, los auriculares siguen sonando.
- Si cambia el dispositivo de salida predeterminado durante la transmisión, BlueCaster pasa al nuevo dispositivo.
- **Volumen:** Cuando BlueCaster [se ejecuta en segundo plano](integration#socket), el control de volumen de los altavoces también ajusta el volumen de los auriculares, y los botones de volumen de los auriculares mueven ese control. Cuando termina la transmisión, los altavoces recuperan su volumen anterior. Con `--cli`, los dos volúmenes son independientes.
- **Volumen con `-m virtual`:** El control de volumen del dispositivo de salida **BlueCaster** cambia el nivel del audio que se envía a los auriculares. El volumen de los propios auriculares no cambia.
- **Una sola aplicación:** `<name>` es el nombre del archivo del programa, por ejemplo `firefox`. Si la aplicación aún no se está ejecutando, BlueCaster espera a que se inicie.
- **Si el sonido se corta cuando el equipo está muy ocupado**, busque `normal priority` en el registro de BlueCaster. Si encuentra ese texto, instale el paquete `rtkit` y reinicie BlueCaster.

### Usar el micrófono de los auriculares {#linux-microphone}

Para usar el micrófono de los auriculares, BlueCaster necesita [acceso directo al adaptador](#linux-direct).

Mientras los auriculares están conectados, el sistema tiene un dispositivo de entrada llamado **BlueCaster Microphone**. Elija este dispositivo como micrófono en su aplicación o en la configuración de sonido del sistema. El micrófono de los auriculares se activa cuando una aplicación empieza a grabar y se desactiva al terminar. No necesita un cable virtual.

En la ventana de BlueCaster, esta ya es la opción predeterminada para los auriculares nuevos. En la línea de comandos, añada `--headset-mic auto`:

```bash
target/release/bluecaster-core --cli -d XX:XX:XX:XX:XX:XX --headset-mic auto
```

| Opción | Adónde va el sonido del micrófono |
|:-------|:------|
| Ninguna | Al dispositivo de entrada **BlueCaster Microphone** |
| `--mic-output <name>` | Al dispositivo de salida con ese nombre |
| `--mic-output <file>.wav` | A un archivo WAV |

- Para mantener el micrófono activado mientras los auriculares estén conectados, use `--headset-mic` sin `auto`.
- El uso del micrófono con BlueCaster en Linux todavía no se ha probado con auriculares reales.

### Desbloquear el depósito de claves {#linux-keyring}

BlueCaster usa una clave para cifrar los emparejamientos guardados. Esa clave se guarda en el depósito de claves de su escritorio, como GNOME Keyring o KWallet.

- **Si el escritorio le pide que desbloquee el depósito de claves**, escriba la contraseña del depósito. A menudo es la misma con la que inicia sesión.
- **Si no lo desbloquea en un minuto**, BlueCaster no puede leer los emparejamientos guardados ni guardar otros nuevos. Para que se lo vuelva a pedir, reinicie BlueCaster.
- **Si su sistema no tiene depósito de claves**, BlueCaster guarda los emparejamientos sin cifrar en `~/.config/bluecaster/pairing`. Solo su cuenta de usuario puede leer esos archivos.

### Botones multimedia, notificaciones y suspensión {#linux-desktop}

- **Botones multimedia:** Los botones de reproducción, pausa, detención y cambio de pista de los auriculares controlan el reproductor que está sonando o el último que usó. El reproductor debe ser compatible con los controles multimedia de su escritorio.
- **Información de la pista:** Los auriculares LE Audio también pueden consultar el título, la duración y la posición de la pista actual.
- **Notificaciones:** Mientras BlueCaster [se ejecuta en segundo plano](integration#socket), el escritorio muestra una notificación cuando los auriculares se conectan o tienen poca batería.
- **Suspensión:** BlueCaster vuelve a conectarse a los auriculares cuando el equipo sale de la suspensión. Para ello se necesita systemd o elogind.
- **Bandeja del sistema:** Si su escritorio tiene una bandeja del sistema, BlueCaster muestra un icono en ella. Desde el menú del icono puede conectar o desconectar un dispositivo y salir de BlueCaster. En GNOME, los iconos de la bandeja necesitan una extensión.

Estas funciones aún no se han probado con auriculares reales ni en un escritorio real.

## macOS (experimental) {#macos}

BlueCaster para macOS es nuevo y aún no se ha probado con adaptadores Bluetooth ni auriculares reales. Todavía no hay una versión para macOS, pero puede [compilar la aplicación desde el código fuente](building#macos).

Necesita:

- **macOS 14.6 o posterior**
- **Un adaptador Bluetooth USB para BlueCaster**

En macOS no hace falta instalar ningún controlador.

### Abrir BlueCaster por primera vez {#macos-first-start}

macOS bloquea las copias descargadas de BlueCaster, como las versiones de prueba, porque la aplicación no está firmada con un certificado de Apple. Para permitir la aplicación:

1. Abra el archivo `.dmg` y arrastre BlueCaster a la carpeta **Aplicaciones**.
2. Abra BlueCaster y cierre el mensaje de macOS.
3. Vaya a **Ajustes del Sistema > Privacidad y seguridad** y haga clic en **Abrir igualmente**.

En macOS 14 también puede hacer clic en la aplicación con la tecla Control pulsada y elegir **Abrir**.

### Permisos {#macos-permissions}

Es posible que macOS le pida los siguientes permisos:

| Permiso | Para qué lo usa BlueCaster |
|:--|:--|
| Grabación del audio del sistema | Enviar el sonido del Mac a los auriculares |
| Micrófono | Enviar el sonido de un micrófono u otra entrada de audio |
| Red local | Compartir el sonido con otros equipos de la red |
| Llavero | Proteger los emparejamientos guardados |
| Notificaciones | Avisarle cuando se conecta un dispositivo o le queda poca batería |

- **Si no oye nada en los auriculares**, compruebe en **Ajustes del Sistema > Privacidad y seguridad** que BlueCaster tiene permiso para grabar el audio del sistema.
- **Después de una actualización**, macOS vuelve a pedir acceso al llavero. Haga clic en **Permitir siempre**. Es posible que macOS también vuelva a pedir permiso para el audio del sistema y el micrófono.

### Usar el micrófono de los auriculares {#macos-microphone}

BlueCaster no puede añadir su propio micrófono a macOS. Para usar el micrófono de los auriculares en sus aplicaciones, necesita un dispositivo de audio virtual que tenga tanto salida como entrada, como VB-CABLE.

1. Instale el dispositivo de audio virtual.
2. En BlueCaster, abra **Dispositivos de audio** y seleccione sus auriculares.
3. En **Origen de entrada**, elija **Auto** y, después, el dispositivo de audio virtual en la lista.
4. En su aplicación, elija ese mismo dispositivo de audio virtual como micrófono.

- El micrófono de los auriculares se activa cuando una aplicación empieza a grabar y se desactiva al terminar.
- Mientras los auriculares están conectados, el dispositivo de audio virtual es la entrada predeterminada del Mac. Cuando se desconectan, BlueCaster restaura la entrada predeterminada anterior.
- No elija ese mismo dispositivo de audio virtual como salida de sonido del Mac ni como **Origen de salida** en BlueCaster. De lo contrario, las aplicaciones podrían grabar también el sonido que se está reproduciendo.
- Para escuchar el sonido del Mac en los auriculares no necesita un dispositivo de audio virtual.
- El uso del micrófono de los auriculares aún no se ha probado en un Mac.

### Si el adaptador está en uso {#macos-adapter}

Al conectar un adaptador Bluetooth USB, macOS puede quedárselo para su propio Bluetooth. En ese caso, BlueCaster indica que el adaptador está en uso. Desactive el Bluetooth en **Ajustes del Sistema > Bluetooth** y vuelva a intentarlo.

{: .warning }
Al desactivar el Bluetooth, se desconectan del Mac todos los dispositivos Bluetooth, incluidos los teclados y ratones.

### Diferencias con Windows {#macos-differences}

- **Barra de menús:** BlueCaster tiene un icono en la barra de menús en lugar del icono de la bandeja. El menú muestra el estado de la conexión y el nivel de batería. Desde el menú también puede conectar o desconectar un dispositivo, cambiar el control de ruido, abrir BlueCaster o salir de la aplicación.
- **Al cerrar la ventana:** El audio continúa y BlueCaster permanece en el Dock. Para detener BlueCaster, elija **Salir de BlueCaster** o pulse Cmd+Q.
- **Actualizaciones:** BlueCaster avisa cuando hay una versión nueva, pero no puede instalarla. Descargue la nueva versión desde la página de versiones o, si no la hay para macOS, [compílela](building#macos). Después, sustituya la aplicación anterior.
- **Botones de los auriculares:** Para controlar la reproducción con los botones de reproducción/pausa y de cambio de pista de los auriculares, active **Desarrollador > Funciones > Controlar la reproducción con los botones del dispositivo de audio** en el modo de desarrollador. Esta función aún no se ha probado en un Mac.
