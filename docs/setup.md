---
title: Setup
layout: default
nav_order: 2
---

# Setup
{: .no_toc }

## Table of contents
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Prerequisites {#prerequisites}

- **Windows 10 / 11** (x64 or ARM64)
- **A USB Bluetooth adapter for BlueCaster.** A separate dongle is best. A built-in USB adapter also works, but then Windows has no Bluetooth of its own (see [Step 2](#winusb)).

BlueCaster assigns the WinUSB driver itself, so you don't need [Zadig](#zadig).

Using Linux or a Mac? See [Linux](#linux) or [macOS](#macos). Support for both is experimental.

## Installing BlueCaster {#installing-bluecaster}

Each [release](https://github.com/SeiyaFunaokaJP/BlueCaster/releases) comes in two forms with the same files.

| | Installer | Portable |
|:--|:--|:--|
| File (x64) | `BlueCaster-<version>-win64-setup.exe` | `BlueCaster-<version>-win64-portable.zip` |
| File (ARM64) | `BlueCaster-<version>-arm64-setup.exe` | `BlueCaster-<version>-arm64-portable.zip` |
| How to start | Start menu entry **BlueCaster** | Extract anywhere and run `bluecaster.exe` |
| Updates | **Settings > Updates > Update now** | The app only notifies you |
| Program location | `%LOCALAPPDATA%\BlueCaster\` | Wherever you extract it |

- The installer needs no administrator rights and adds an uninstaller.
- The portable version needs `bluecaster.exe`, `bluecaster-core.exe` and `bluecaster-driver.exe` in one folder.
- Both keep settings, profiles, link keys and firmware in `%APPDATA%\BlueCaster`, so you can switch between them.

{: .warning }
Uninstalling deletes `%APPDATA%\BlueCaster` unless you turn **Delete user data** off.

Upgrading from v1 or 2.0.x (A2DP Windows Bridge)? Run the installer over the old version. Your settings and pairings carry over ([details](upgrading#from-v1)).

## Step 1: First-Run Setup {#first-run}

Plug in the USB Bluetooth adapter and start BlueCaster. The **Setup Wizard** gets you to your first connection in four steps.

- The wizard opens when there is no audio device yet, or no adapter with WinUSB.
- **Set up later** skips the rest. **Settings > Advanced > Run setup** opens the wizard again.

### 1. Choose the adapter {#1-choose-the-adapter}

- If your adapter is missing, plug it in and press **Refresh**.
- Adapters marked **Unsupported** cannot be selected.

### 2. Driver and firmware {#2-driver-and-firmware}

**Set up this adapter** replaces the adapter's driver with WinUSB ([Step 2](#winusb)) and downloads any Realtek firmware it needs ([Firmware](#firmware)). Windows asks for administrator permission.

{: .warning }
Devices that Windows paired through this adapter, such as a keyboard or mouse, stop working in Windows while BlueCaster uses the adapter. **Set up this adapter** lists them first, and **Cancel** keeps them working. Devices with their own USB receiver are not affected.

### 3. Find your audio devices {#3-find-your-audio-devices}

1. Put the audio device into pairing mode. The scan starts automatically.
2. Press **Connect** next to the device, or type its address and press **Use**.
3. BlueCaster saves the device with the codec set to Auto (the best one the device supports) and connects.

- **Add a device** disconnects the current device and scans for another one.
- **Import pairings from Windows** brings over devices that Windows paired through this adapter ([Step 3](#headphones)).
- **Next** also works without a device. You can add devices later on **Audio Devices**.

#### Virtual cables {#virtual-cables}

BlueCaster chooses a new device's Output Source and microphone cable based on the cables you have installed ([details](usage#microphone-cables)).

| Cable | Recommended for | In the wizard |
|:--|:--|:--|
| Hi-Fi Cable | Sound (adds the least delay) | **Download** opens VB-Audio's page |
| VB-CABLE | The headphones' microphone | **Install** downloads and installs VB-Audio's package (1.3 MB) |

- If the administrator prompt for VB-CABLE does not appear, restart Windows.
- When you install a cable later, BlueCaster reconfigures the devices it set up automatically.

{: .note }
Both cables are donationware by VB-Audio ([vb-cable.com](https://vb-cable.com/)). BlueCaster does not include VB-CABLE, and donations go to VB-Audio. Companies and other organisations need a licence per installation ([licensing](https://vb-audio.com/Services/licensing.htm)).

### 4. General Settings {#4-general-settings}

The same options are in Settings. The first setup turns on **Start with Windows** and **Start in the tray**.

## Step 2: Assign WinUSB to the Adapter {#winusb}

BlueCaster controls the adapter directly through WinUSB, the generic USB driver included in Windows.

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 60
---
flowchart LR
    win["Windows driver<br>The adapter works in Windows"] -->|"Set up this adapter"| usb["WinUSB<br>The adapter works in BlueCaster"]
    usb -->|"Restore original driver"| win
```

The wizard's **Set up this adapter** does this for you. To do it by hand, click **Replace with WinUSB driver** on the **Adapters** screen.

If the driver line shows **Replug or restart Windows**, unplug the adapter and plug it back in (for a built-in adapter, restart Windows). Until then, connecting fails with `failed to initialize WinUSB (error 50)`.

{: .warning }
While the adapter has WinUSB, Windows' own Bluetooth cannot use it. If you give BlueCaster a built-in adapter, **the PC has no Windows Bluetooth at all** (no mice, keyboards or other audio devices) until you restore its driver.

### Giving the adapter back to Windows {#giving-the-adapter-back-to-windows}

**Restore original driver** on the **Adapters** screen returns the adapter to Windows Bluetooth.

- Windows uses only one Bluetooth adapter at a time. If another adapter is active, disable it in Device Manager and replug this one.
- Headphones that Windows had paired through this adapter connect in Windows without pairing again. BlueCaster passes the new key to Windows.
- LE devices (LE Audio) must be paired again in Windows. Developer mode can try to pass LE keys too ([Advanced](advanced#developer-debug)).

### When you uninstall {#when-you-uninstall}

| Option | What it does | Default |
|:--|:--|:--|
| **Restore the original Bluetooth driver** | Restores every adapter BlueCaster put on WinUSB | On |
| **Delete user data** | Deletes settings, codecs, pairings and firmware in `%APPDATA%\BlueCaster` | On |
| **Remove VB-CABLE**, **Remove Hi-Fi Cable** | Uninstalls the virtual cable | Off, because other apps may use it |

- For adapters set up with Zadig, **Restore the original Bluetooth driver** is off by default. If you turn it on, Windows picks a driver for them.
- Updates and a silent uninstall (`/S`) keep WinUSB and your user data.

### Using Zadig instead {#zadig}

A WinUSB driver from [Zadig](https://zadig.akeo.ie/) works just as well:

1. In Zadig, choose **Options > List All Devices**.
2. Select your USB Bluetooth adapter.
3. Select **WinUSB** and click **Replace Driver**.

### By hand in Device Manager {#device-manager}

Use Device Manager (right-click **Start**) if the adapter is missing from BlueCaster's list or a button on **Adapters** fails. Both tasks need administrator rights.

**Replace with WinUSB driver**

1. Find the adapter under **Bluetooth**. **View > Devices by connection** helps tell it apart from the built-in Bluetooth.
2. Right-click the adapter > **Update driver** > **Browse my computer for drivers** > **Let me pick from a list of available drivers on my computer**.
3. If Windows asks for a device type, choose **Universal Serial Bus devices**.
4. Clear **Show compatible hardware**, choose **WinUsb Device** as both manufacturer and model, click **Next** and confirm.
5. Restart BlueCaster, or open the **Adapters** screen again.

**Restore the original driver**

1. Under **Universal Serial Bus devices**, right-click the adapter > **Uninstall device**. If the driver came from Zadig, also tick **Attempt to remove the driver for this device**.
2. Unplug the adapter and plug it back in. Windows installs its own driver.
3. If the adapter then shows a yellow mark (for example Code 31), choose **Update driver** > **Browse my computer for drivers** > **Let me pick from a list of available drivers on my computer** > **Generic Bluetooth Adapter**.

## Step 3: Find Your Headphones {#headphones}

Put the headphones into pairing mode, then press **Add a device > Scan Devices** on **Audio Devices**. The scan runs for 30 seconds. In the wizard, the scan continues until a device connects.

### Entering the address by hand {#entering-the-address-by-hand}

If the scan does not find the headphones, enter their Bluetooth address under **Manual:** and click **Use**. Any common format works, such as `AA:BB:CC:DD:EE:FF` or `AABBCCDDEEFF`.

To find the address of headphones paired with Windows, open **Settings > Bluetooth & devices**, click the device, then **Properties**.

### Importing pairings from Windows {#importing-pairings-from-windows}

Headphones that Windows paired through this adapter can keep that pairing.

- **Import pairings from Windows** in the wizard lists them. Imported devices connect without pairing mode.
- **Add anyway** pairs such a device again as a new device.

See [Usage](usage) for everything else.

---

## Firmware (Realtek Adapters) {#firmware}

Realtek-based adapters (such as the TP-Link UB500) need Realtek's firmware. CSR adapters need none. For other chips, see [Recommended Adapters](#adapters).

{: .note }
Without the firmware, a Realtek adapter still opens and looks fine, but connecting or streaming fails. An adapter keeps loaded firmware until it loses power, so removing the files has no effect until a restart or replug.

### In the App (Guided Download) {#in-the-app-guided-download}

The **Adapters** screen and the wizard show the firmware status. **Firmware not found** also lists the missing files. **No Realtek files needed** means that the chip is set to **Not Realtek**.

**Download Firmware** downloads the files from linux-firmware (kernel.org), checks them and saves them in the firmware folder. The files are not part of BlueCaster and are downloaded only when you ask.

### Manual Download {#manual-download}

1. **Open Download Page** opens [linux-firmware/rtl_bt](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/rtl_bt). Download the firmware and config `.bin` files for your chip (such as `rtl8761bu_fw.bin` and `rtl8761bu_config.bin`).
2. **Open Firmware Folder** opens `%APPDATA%\BlueCaster\firmware`. Put both files there.

{: .note }
These proprietary Realtek files come from the linux-firmware project. See [WHENCE](https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/tree/WHENCE) for redistribution terms.

### RTL8761B with Realtek's Windows driver {#rtl8761b-with-realteks-windows-driver}

If Realtek's Windows driver is installed, an RTL8761B adapter (such as the TP-Link UB500) needs no download. BlueCaster uses the driver's firmware.

To load the files in the firmware folder instead, select **Use custom firmware** in the adapter's firmware box. **Use the driver's firmware** switches back.

### Other vendors {#other-vendors}

For other vendors, a tag shows where the firmware comes from:

| Tag | Vendor | Notes |
|:--|:--|:--|
| **From MediaTek's driver** | MediaTek | Keep the vendor's Windows driver installed |
| **From Qualcomm's driver** | Qualcomm | Keep the vendor's Windows driver installed |
| **From the Wi-Fi driver** | Marvell | Keep Wi-Fi on |
| **From the firmware folder** | Intel | See [Intel details](#intel-details) |
| **Optional** | Broadcom | See [Broadcom details](#broadcom-details) |
| **Not needed** | CSR, Barrot, Actions, Realtek RTL8761C | |

After loading, the tag reads **Loaded** or **Not loaded**.

### Bluetooth Chip setting {#bluetooth-chip-setting}

The **Bluetooth Chip** list on **Adapters** decides whether BlueCaster uploads Realtek firmware:

| Choice | Meaning |
|:-------|:--------|
| **Auto** (default) | Picks the chip for known Realtek adapters. Other adapters get no Realtek firmware |
| **Not Realtek** | Never upload Realtek firmware |
| **RTL8761BU**, **RTL8822CU**, ... | For a Realtek adapter that Auto does not recognize, such as an OEM product |
| **Custom** | Uploads `custom_fw.bin` and `custom_config.bin` from the firmware folder instead of the chip's own files. Works only for Realtek adapters that Auto recognizes |

{: .warning }
Don't choose a Realtek chip or **Custom** for a non-Realtek adapter. The adapter may fail to start.

---

## Recommended Adapters {#adapters}

USB Bluetooth 5.0+ adapters work best for high bit rates like LDAC. [Verified Hardware](hardware) lists the adapters and headphones users have tried.

| Chipset | Example Products | Firmware | Notes |
|:--------|:-----------------|:---------|:------|
| Realtek | TP-Link UB500, RTL8761BU | From Realtek's driver, or [download it](#firmware) | Best tested |
| Realtek | RTL8852BD (`0BDA:B853`), RTL8852BT | From Realtek's Windows driver, or the file named in the log | Not yet tested on real hardware |
| Realtek | RTL8922A (`0BDA:D922`) | From Realtek's Windows driver, or the file named in the log | Works, including LE Audio |
| Realtek | RTL8761C dongles (ASUS USB-BT540, USB-BT600, Edimax `7392:F611`) | None needed | Works out of the box |
| Realtek | RTL8922D | – | Not supported ([help add one](chip-support)) |
| CSR | CSR8510 dongles | None needed | Works out of the box |
| Barrot | Bluetooth 5.3 / 5.4 / 6.0 dongles (`33FA:0001`, `33FA:0010`, `33FA:0012`) | None needed | Two user reports so far |
| Barrot | Bluetooth 6.0 dongles (`33FA:0013`, `33FA:0014`) | None needed | Not yet tested on real hardware |
| Marvell | Microsoft Surface Pro / Surface Book (88W8897) | From the Wi-Fi driver: keep Wi-Fi on | Not yet tested on real hardware |
| Actions | ATS2851 dongles (`10D7:B012`) | None needed | Not yet tested on real hardware |
| Broadcom | ASUS BT400 (BCM20702), other BCM20702 / BCM20703 / BCM43142 | Optional patch ([details](#broadcom-details)) | Works without the patch |
| Intel | 7260 / 3160 / 7265 / 3165 / 3168 / 8260 / 8265 / 9260 / 9560 / AX200 / AX201 / AX210 / AX211 | `ibt-*.sfi` + `ibt-*.ddc` ([details](#intel-details)) | Reading the files from Intel's driver is not yet tested on real hardware |
| MediaTek | MT7925, MT7927, MT7922, MT7921, MT7920, MT7902 (AMD RZ717, RZ738, RZ616, RZ608) | `BT_RAM_CODE_MT*_hdr.bin` from MediaTek's driver, or linux-firmware `mediatek/` | MT7927, MT7920 and MT7902 not yet tested on real hardware |
| MediaTek | MT7663 | Patch file from MediaTek's driver, or the file named in the log | Not yet tested on real hardware |
| Qualcomm | WCN785x (FastConnect 7800) | From Qualcomm's driver, or linux-firmware `qca/` | Works, including the microphone. One user report so far |
| Qualcomm | QCA61x4, QCA9377, WCN6855 (FastConnect 6900) | From Qualcomm's driver, or linux-firmware `qca/` | Not yet tested on real hardware |
| Qualcomm Atheros | AR3012 and other AR30xx (older laptops) | From Qualcomm Atheros' driver, or the files named in the log | Not yet tested on real hardware |
| MediaTek, Qualcomm | MT7935, MT7630, MT7650, QCA6290 | – | Not supported ([help add one](chip-support)) |

Put files from linux-firmware, or files the log names, in the firmware folder.

### Choosing between several adapters {#choosing-between-several-adapters}

If you chose one of several adapters in the **Setup Wizard**, BlueCaster uses that one. Otherwise, BlueCaster uses the first adapter with WinUSB it finds. To use another one, press **Use this adapter** on its card on **Adapters**.

### Broadcom details {#broadcom-details}

- BlueCaster uploads the patch from Broadcom's Windows driver, if installed. A PatchRAM `.hcd` in the firmware folder takes precedence.
- If the patch fails, BlueCaster asks you to replug the adapter and then skips the patch.
- The driver's patch is not yet tested on real hardware.

### Intel details {#intel-details}

- After a cold boot, the adapter needs the `ibt-*.sfi` and `ibt-*.ddc` files named in the log.
- BlueCaster reads them from Intel's Windows driver, if installed. Otherwise, put the files from linux-firmware `intel/` in the firmware folder.
- The 7260 / 3160 / 7265 / 3165 / 3168 need no files.

---

## Linux (Experimental) {#linux}

There is no Linux release yet, but you can build BlueCaster [from source](building#linux). BlueCaster has not been tested with real USB adapters on Linux yet, and its window has not been tested on a real Linux desktop. This guide uses `bluecaster-core`, BlueCaster's command-line program.

You do not need to install a driver on Linux. BlueCaster can use an adapter in two ways and chooses one automatically:

| | Through the system's driver | Directly |
|:--|:--|:--|
| Adapters | Every Bluetooth adapter that Linux supports, including built-in ones | Only some USB adapters |
| Headset microphone | Not supported | Supported, not yet tested on hardware |
| Setup | Install a small helper program | Install a udev rule |
| Option to always use it | `--adapter-way system` | `--adapter-way direct` |

Start with the system's driver, which works with the most adapters. If you set up both, BlueCaster chooses based on the adapter's chip:

- **The chip needs no firmware:** BlueCaster uses the adapter directly.
- **The chip needs firmware:** BlueCaster uses the system's driver, which has already loaded the firmware. To use the headset microphone with such an adapter, set **Adapters > Adapter access** to **Direct** or add `--adapter-way direct`.

Neither way has been tested with LE Audio on real adapters yet.

{: .warning }
While BlueCaster is using an adapter, the system's own Bluetooth cannot use that adapter. Keyboards, mice and other devices connected through that adapter are disconnected.

### Installing the Debian packages {#linux-package}

On Debian and Ubuntu, two packages install BlueCaster and set up both ways at once, so you can skip the manual steps below.

- **`bluecaster`:** BlueCaster's window.
- **`bluecaster-core`:** The program that plays the audio, and the adapter setup. The window needs this package.

There are no packages to download yet, but you can build them:

1. Install the [build requirements](building#linux) and cargo-about:

   ```bash
   cargo install cargo-about --locked
   ```

2. Build BlueCaster, then the packages:

   ```bash
   cargo build --release --locked -p bluecaster-core-exe -p bluecaster-hci-open
   cargo build --release --locked -p bluecaster-ui
   sh packaging/linux/build-deb.sh
   ```

3. Install the packages:

   ```bash
   sudo apt install ./target/dist/bluecaster_*.deb ./target/dist/bluecaster-core_*.deb
   ```

4. If your adapter was already plugged in, unplug it and plug it back in.

You can now open BlueCaster from the app menu. To use the command line, run `bluecaster-core` from any folder.

- **Without a desktop:** Install only the `bluecaster-core` package. BlueCaster then runs in the background or from the command line.
- **Updates:** Build and install the new packages. You do not need to run any script afterwards.
- **Uninstalling:** Run `sudo apt remove bluecaster bluecaster-core`. Your settings and pairings are kept.
- **Earlier manual setup:** Remove the old files with `sudo rm -rf /usr/local/libexec/bluecaster /etc/udev/rules.d/60-bluecaster.rules`.

### Starting BlueCaster when you sign in {#linux-autostart}

If you installed the packages, BlueCaster can run in the background from the moment you sign in. Choose one of these methods:

- **From the BlueCaster window:** Turn on **Settings > General > Start at sign-in**. If **Start in the tray** is also on, only the tray icon appears. On a desktop without a system tray, the window opens instead.

- **With systemd:** BlueCaster also restarts automatically after a crash.

  ```bash
  systemctl --user enable --now bluecaster.service
  ```

  To turn this off, run `systemctl --user disable --now bluecaster.service`.

- **With your desktop's autostart:** Use this if you did not install the window and your system does not have systemd.

  ```bash
  mkdir -p ~/.config/autostart
  cp /usr/share/doc/bluecaster-core/examples/BlueCaster.desktop ~/.config/autostart/
  ```

  To turn this off, delete `BlueCaster.desktop` from that folder.

While BlueCaster runs in the background, other programs can control BlueCaster through its [socket](integration#socket). To quit BlueCaster, run `bluecaster-core --quit`.

### Using the system's driver {#linux-system-driver}

1. Build BlueCaster and its helper:

   ```bash
   cargo build --release -p bluecaster-core-exe -p bluecaster-hci-open
   ```

2. Install the helper. The script needs `setcap` (package `libcap2-bin` on Debian and Ubuntu, `libcap` on Fedora).

   ```bash
   sudo sh packaging/linux/install-helper.sh
   ```

3. Start BlueCaster with the Bluetooth address of your headphones:

   ```bash
   target/release/bluecaster-core --cli -d XX:XX:XX:XX:XX:XX
   ```

   If you also installed the udev rule and your adapter's chip needs no firmware, add `--adapter-way system`.

   If your headphones are already paired in your system's Bluetooth settings, you can leave out `-d`: BlueCaster connects to the first paired audio device. `target/release/bluecaster-core -l` lists the paired devices with their addresses. You still need to pair your headphones with BlueCaster, so put them in pairing mode the first time.

- **Permission:** The helper opens the adapter for BlueCaster, so you can run BlueCaster without `sudo`. Every user of this computer can use the helper.
- **Updates:** Run the install script again after you update BlueCaster.
- **Adapter in use:** If BlueCaster reports that the adapter is in use, turn off Bluetooth in your system settings and try again.
- **Bluetooth turned off:** If BlueCaster reports that Bluetooth is turned off, turn off airplane mode or turn on Bluetooth in your system settings, then try again.
- **Returning the adapter to the system:** Quit BlueCaster. If Bluetooth stays off, turn on Bluetooth in your system settings.

### Using the adapter directly {#linux-direct}

1. Install the udev rule from the source folder:

   ```bash
   sudo cp packaging/linux/60-bluecaster.rules /etc/udev/rules.d/
   sudo udevadm control --reload
   ```

2. Unplug the adapter and plug it back in.

- **Returning the adapter to the system:** Quit BlueCaster. If the system's Bluetooth still cannot use the adapter, unplug the adapter and plug it back in.
- **Firmware:** BlueCaster looks in its own firmware folder first, then in `/lib/firmware`. Compressed files (`.zst`, `.xz`) in `/lib/firmware` also work.
- **Realtek adapters:** The firmware loader for adapters such as the TP-Link UB500 is new and not yet tested on real hardware. See [Realtek chips on Linux](chip-support#realtek-chips-on-linux).

### Choosing the adapter {#linux-choose-adapter}

If your computer has several adapters, choose one with `-u`. To choose how BlueCaster uses the adapter, add `--adapter-way` or, in the window, change **Adapters > Adapter access**. Both command-line options work with `--cli` and when BlueCaster [runs in the background](integration#socket).

| Option | Effect |
|:-------|:-------|
| `-u 0bda:8771` | Uses the USB adapter with this vendor and product ID |
| `-u hci0` | Uses the adapter that the system calls `hci0`. `ls /sys/class/bluetooth` lists the names |
| `--adapter-way auto` | Automatically chooses how to use the adapter (default) |
| `--adapter-way direct` | Always uses the adapter directly |
| `--adapter-way system` | Always uses the system's driver |

If you unplug the adapter, plug it back into the same USB port. BlueCaster then finds the adapter again, even if its `hci` name has changed.

### Choosing what to send {#linux-sound}

BlueCaster needs [PipeWire](https://pipewire.org) with the WirePlumber session manager to capture sound. Current desktop editions of Ubuntu, Fedora and Debian (with GNOME) use PipeWire by default. On a system that uses PulseAudio, switch to PipeWire first.

| Option | Sends | Your speakers |
|:-------|:------|:--------------|
| None | The sound of the default output device | Keep playing |
| `-m virtual` | Everything apps play to the **BlueCaster** output device | Silent |
| `-m virtual --audio-device <name>` | The sound of the output device with that PipeWire node name | Silent, unless you choose the speakers' own device |
| `-m app --app <name>` | The sound of one app, such as `firefox` | Keep playing |

- **To hear the sound only in your headphones**, use `-m virtual`. BlueCaster adds an output device named **BlueCaster** and makes it the default while streaming. When streaming ends, BlueCaster restores your previous default output device.
- **Without an option**, your speakers keep playing too. If you mute the speakers, the headphones keep playing.
- If you change the default output device while streaming, BlueCaster switches to the new device.
- **Volume:** When BlueCaster [runs in the background](integration#socket), your speakers' volume slider also controls the headphones' volume, and the volume buttons on the headphones move the slider. When streaming ends, your speakers return to their previous volume. With `--cli`, the two volumes are separate.
- **Volume with `-m virtual`:** The volume slider of the **BlueCaster** output device changes the level of the audio sent to the headphones. The headphones' own volume stays the same.
- **One app:** `<name>` is the name of the app's program file, such as `firefox`. If the app is not running yet, BlueCaster waits until it starts.
- **If the sound cuts out while your computer is busy**, look for `normal priority` in BlueCaster's log. If you find this text, install the `rtkit` package and restart BlueCaster.

### Using the headphones' microphone {#linux-microphone}

To use the headphones' microphone, BlueCaster needs [direct access to the adapter](#linux-direct).

While your headphones are connected, your system has an input device named **BlueCaster Microphone**. Choose this device as the microphone in your app or in your system's sound settings. The headphones' microphone turns on when an app starts recording and turns off afterwards. You do not need a virtual cable.

In the BlueCaster window, this is already the default for new headphones. On the command line, add `--headset-mic auto`:

```bash
target/release/bluecaster-core --cli -d XX:XX:XX:XX:XX:XX --headset-mic auto
```

| Option | Where the microphone's sound goes |
|:-------|:------|
| None | The **BlueCaster Microphone** input device |
| `--mic-output <name>` | The output device with this name |
| `--mic-output <file>.wav` | A WAV file |

- To keep the microphone on for as long as the headphones are connected, use `--headset-mic` without `auto`.
- BlueCaster's microphone support on Linux has not been tested with real headphones yet.

### Unlocking the keyring {#linux-keyring}

BlueCaster encrypts your saved pairings with a key. Your desktop's keyring, such as GNOME Keyring or KWallet, stores this key.

- **If your desktop asks you to unlock the keyring**, enter the keyring's password. This is often the password you sign in with.
- **If you do not unlock the keyring within a minute**, BlueCaster cannot read your saved pairings or save new ones. To be asked again, restart BlueCaster.
- **If your system has no keyring**, BlueCaster saves the pairings without encryption in `~/.config/bluecaster/pairing`. Only your user account can read these files.

### Media buttons, notifications and sleep {#linux-desktop}

- **Media buttons:** The play, pause, stop and track buttons on your headphones control the media player that is playing, or the one you used last. The player must support your desktop's media controls.
- **Track info:** LE Audio headphones can also read the title, length and position of the current track.
- **Notifications:** While BlueCaster [runs in the background](integration#socket), your desktop shows a notification when your headphones connect or their battery is low.
- **Sleep:** BlueCaster reconnects to your headphones after your computer wakes from sleep. This feature requires systemd or elogind.
- **System tray:** If your desktop has a system tray, BlueCaster shows an icon there. From the icon's menu, you can connect or disconnect a device and quit BlueCaster. On GNOME, tray icons need an extension.

These features have not been tested with real headphones or on a real desktop yet.

## macOS (Experimental) {#macos}

BlueCaster for macOS is new and has not been tested with real Bluetooth adapters or headphones yet. There is no macOS release yet, but you can [build the app from source](building#macos).

You need:

- **macOS 14.6 or later**
- **A USB Bluetooth adapter for BlueCaster**

You do not need to install a driver on macOS.

### Opening BlueCaster for the first time {#macos-first-start}

macOS blocks a downloaded copy of BlueCaster, such as a test build, because the app is not signed with an Apple certificate. To allow the app:

1. Open the `.dmg` file and drag BlueCaster to the **Applications** folder.
2. Open BlueCaster and close the message from macOS.
3. Go to **System Settings > Privacy & Security** and click **Open Anyway**.

On macOS 14, you can also Control-click the app and choose **Open**.

### Permissions {#macos-permissions}

macOS may ask you to allow the following:

| Permission | What BlueCaster uses it for |
|:--|:--|
| System audio recording | Sending your Mac's sound to your headphones |
| Microphone | Sending sound from a microphone or another audio input |
| Local network | Sharing sound with other computers on your network |
| Keychain | Protecting your saved pairings |
| Notifications | Telling you when a device connects or its battery is low |

- **If you hear nothing in the headphones**, check in **System Settings > Privacy & Security** that BlueCaster is allowed to record system audio.
- **After an update**, macOS asks for access to the Keychain again. Click **Always Allow**. macOS may also ask again about system audio and the microphone.

### Using the headphones' microphone {#macos-microphone}

BlueCaster cannot add its own microphone to macOS. To use the headphones' microphone in your apps, you need a virtual audio device that has both an output and an input, such as VB-CABLE.

1. Install the virtual audio device.
2. In BlueCaster, open **Audio Devices** and select your headphones.
3. Under **Input Source**, choose **Auto**, then choose the virtual audio device from the list.
4. In your app, choose the same virtual audio device as the microphone.

- The headphones' microphone turns on when an app starts recording and turns off afterwards.
- While your headphones are connected, the virtual audio device is your Mac's default input. When they disconnect, BlueCaster restores the previous default input.
- Do not choose the same virtual audio device as your Mac's sound output or as the **Output Source** in BlueCaster. Otherwise, apps may record the sound you are playing.
- You do not need a virtual audio device just to listen to your Mac's sound on the headphones.
- Using the headphones' microphone has not been tested on a Mac yet.

### If the adapter is in use {#macos-adapter}

macOS can take over a USB Bluetooth adapter for its own Bluetooth when you plug in the adapter. BlueCaster then reports that the adapter is in use. Turn off Bluetooth in **System Settings > Bluetooth** and try again.

{: .warning }
Turning off Bluetooth disconnects all Bluetooth devices from your Mac, including keyboards and mice.

### Differences from Windows {#macos-differences}

- **Menu bar:** BlueCaster has a menu bar item instead of a tray icon. The menu shows the connection status and the battery level. From the menu you can also connect or disconnect a device, change noise control, open BlueCaster and quit.
- **Closing the window:** The audio continues and BlueCaster stays in the Dock. To stop BlueCaster, choose **Quit BlueCaster** or press Cmd+Q.
- **Updates:** BlueCaster tells you about new versions but cannot install them. Download the new version from the release page, or [build it](building#macos) if there is none for macOS. Then replace the app.
- **Headphone buttons:** To control playback with the headphones' play/pause and track buttons, turn on **Developer > Features > Control playback with the audio device's buttons** in developer mode. This has not been tested on a Mac yet.
