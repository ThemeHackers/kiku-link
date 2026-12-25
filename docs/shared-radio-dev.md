---
title: Share with Windows (developer note)
layout: default
nav_exclude: true
english_only: true
---

# Share with Windows (experimental) - developer note

In developer mode, BlueCaster can share its adapter with Windows while the classic
audio stack owns the physical adapter. Windows can then use Bluetooth LE peripherals
and [classic devices](#classic-devices) through it. Sharing is for classic audio.

```mermaid
flowchart LR
    win["Windows'<br>Bluetooth stack"] <-->|"USB/IP<br>(usbip-win2)"| vc
    subgraph core["bluecaster-core.exe"]
        vc["Virtual<br>controller"] <--> broker["Broker"]
        stack["Classic<br>audio stack"] <--> broker
    end
    broker <--> ad["Adapter"]
    ad <-.-> hp["Headphones"]
    ad <-.-> per["Peripherals"]
```

## Turning sharing on

The section is on **Tools > Peripherals**, beside BlueCaster's own keyboards and
mice. It appears once **Peripherals** is turned on under **Tools > Choose tools**
and confirmed. Without a usable adapter, the section says so instead.

1. Select the adapter.
2. Scan for the peripherals, or type an address, and add them to the list (up to
   eight).
3. Turn on **Share BLE peripherals with Windows**.
4. Start a new classic connection and pair the peripherals in Windows Settings.

Windows can have up to three connections at a time, LE and classic combined
(`MAX_LINKS` in `hci-transport/src/shared/broker.rs`). Classic devices don't need to be
on the list: Windows finds and connects to them as usual (see
[Classic devices](#classic-devices)).

- **Turning the switch off** returns to ordinary audio, including LE Audio, on the
  next connection.
- **Turning developer mode off** turns sharing off and hides the section. The list
  and the switch are kept for when developer mode is on again.

The scan (`shared_radio.scan`) is a plain LE scan on the running stack, independent of
LE Audio. Beside a stream, it uses a short scan window. Peripherals with a changing
random address (resolvable or non-resolvable private) cannot be added, because the
broker matches peripherals by address.

### Effect on other features

- **LE Audio and hearing aids** stay off while sharing is set up (developer mode,
  sharing on, peripherals listed). BlueCaster then runs a classic-only stack.
  `Settings::le_audio` and `Settings::hearing_aids` both check
  `Settings::shared_radio`.
- **Connect Bluetooth keyboards and mice through BlueCaster** gives the stack sole
  use of the adapter, so sharing pauses while that switch is on.

## Requirements

- **Adapter**: any adapter that BlueCaster can play audio through. BlueCaster checks
  whether the adapter can share each time the adapter starts (see
  [Which adapters can share](#which-adapters-can-share)).
- **Driver**: WinUSB, or BlueCaster's own driver while **Adapters > Developer >
  BlueCaster driver** is on (see [the driver method note](driver-method-dev.md)).
- **usbip-win2**: the signed virtual host controller and its client, in the default
  USBip installation directory. Installing BlueCaster does not change the Windows
  kernel driver configuration.

## How it works

No other process or runtime takes part, apart from usbip-win2.

- **Opening the adapter.** The chip is set up first, as for ordinary audio (see
  [Chip setup](#chip-setup)). The setup and the shared transport use the link the
  adapter is bound to (`usb_backend`: WinUSB or BlueCaster's own driver).
- **Broker** (`hci-transport/src/shared/broker.rs`). The broker sits between the
  adapter, the classic audio stack and Windows. Classic audio goes from the stack
  to the adapter on the stack's own thread.
- **Virtual controller.** For the lifetime of the shared transport, the core serves
  a virtual USB Bluetooth controller (1209:BC03) over USB/IP on an ephemeral
  loopback port (`shared/usbip.rs`). `usbip.exe attach` attaches it once the
  adapter's public address is known and the adapter has passed the sharing check.
- **Windows' commands.** The virtual controller answers Windows' initialization and
  settings itself (`shared/vhci.rs`, the answers of Bumble's controller it was
  first built on). The broker sends everything that goes to the air to the adapter.
- **ACL buffers.** The broker keeps some of the adapter's data buffers for Windows (see
  [Data buffers](#data-buffers)).
- **Connections through the accept list.** When Windows connects to its paired
  peripherals this way, the broker connects the listed peripheral that advertised
  last. It switches to another one that starts advertising while the first stays
  quiet (`RETARGET_QUIET`). The cancel and the switched connection are internal:
  Windows sees one connection attempt.

### Status

The section shows one of these states, which `hci-transport/src/shared.rs` reports
as `AdapterState::shared_radio`:

| State | Meaning |
|:--|:--|
| Not running | Sharing starts with the next classic connection |
| Starting | |
| Waiting for Windows | The virtual controller is not attached yet |
| Ready | Pair or connect the peripherals in Windows |
| Connected | |
| Paused | BlueCaster's own keyboard and mouse support is on. The window derives this state from the setting |
| Stopped, with its error | Usually usbip-win2 is missing, or the adapter cannot share. Classic audio continues |

Once a second, the core also reports:

- each peripheral: connected, RSSI, connection parameters, ACL counts
- how long packets took from their sender to the adapter: median and 99th
  percentile, classic audio and Windows separately

**Diagnostics > Sharing** shows these values while sharing is on, with a two-minute
chart of the 99th percentile.

| Part of the window | File |
|:--|:--|
| The rules and their tests | `ui-model/src/view/shared_radio.rs` |
| The Share with Windows section on **Tools > Peripherals** | `ui/src/screens/shared_radio.rs` |
| **Diagnostics > Sharing** | `ui/src/screens/diagnostics/sharing_panel.rs` |

## Which adapters can share

This does not depend on a list of vendors. BlueCaster runs the same chip setup as for ordinary audio, then checks what the adapter reports.

### Chip setup

`service.rs` in the core fills in the chip settings for the shared adapter as if BlueCaster had that adapter to itself. `bt-host/src/chip_setup.rs` then picks the firmware loader. There are two cases:

- **A loader runs before HCI starts.** The loader opens the adapter directly, on the same link (WinUSB or BlueCaster's driver). When the loader is done, the adapter is closed and the shared transport opens it. If the loader fails, sharing does not start, and the error is the same as for ordinary audio.
- **The setup is part of HCI initialization.** The shared transport opens the adapter at once, and the setup commands go through the broker.

An adapter that has just restarted with new firmware may be missing from USB for a moment. The shared transport keeps looking for the adapter for up to two seconds, but only if BlueCaster had it open before.

| Adapter family | What runs before sharing | Tested on hardware? |
|:--|:--|:--|
| Intel | Intel's firmware loader | Not tested on hardware |
| MediaTek MT79xx, MT7663 | MediaTek's firmware loader | Only the MT7922, with 3.2.0-beta.1 (2026-12-20 and 2026-12-23, #983). Sharing reached **Ready** and LDAC 990 kbps kept playing, but Windows did not accept the radio, so no peripheral could be paired |
| Qualcomm QCA61x4, QCA9377, WCN6855, WCN785x | Qualcomm's firmware loader | Not tested on hardware |
| Qualcomm Atheros AR30xx | The AR30xx firmware loader | Not tested on hardware |
| Realtek chips with firmware only in Realtek's Windows driver (RTL8852BD, RTL8852BT, RTL8922A) | The loader for those driver files | Not tested on hardware |
| Other Realtek chips (RTL8761B, RTL8852B and others) | Nothing. The firmware is loaded during HCI initialization, through the broker | Not tested on hardware |
| Broadcom with a patch in Broadcom's Windows driver | Broadcom's patch loader | Not tested on hardware |
| Broadcom with a `.hcd` file in the firmware folder | Nothing. The patch is loaded during HCI initialization, through the broker | Not tested on hardware |
| CSR, Barrot, Actions, Marvell | Nothing. These chips run the firmware already on them | Not tested on hardware |

"Not tested" means that this repository has no record of a sharing test on that family. Nothing has been tested since the setup described here replaced the earlier one.

Workarounds for single chips also apply while sharing:

| Workaround | Where |
|:--|:--|
| MediaTek: running USB pipes are not cleared, ISO data uses interface 2 | `usb.rs`, which opens the adapter for the shared transport |
| No HCI Reset on close while a chip is in its bootloader | `usb.rs` |
| MediaTek: the ISO setup command after HCI initialization | `on_working` in `bt-host/src/app.rs` |
| Realtek: the check that the firmware is actually running | `on_working` in `bt-host/src/app.rs` |
| CSR8510 and ATS2851: commands that they list but do not support | `btstack-sys/src/transport.rs`. This file hides the commands from BlueCaster's stack only. The virtual controller tells Windows its own fixed list of commands |
| Channel map (AFH) and link policy | `bt-host`, above the transport |

### What the adapter must be able to do

`hci-transport/src/shared/capability.rs` reads the adapter's answers while the stack starts. Windows gets the virtual controller only after the check has passed. Otherwise the section shows one of these reasons, and ordinary audio continues:

| Requirement | Message |
|:--|:--|
| Bluetooth LE | This adapter does not support Bluetooth LE, so it cannot share LE peripherals. |
| A command to connect to an LE device, legacy or extended | This adapter cannot connect to LE peripherals, so it cannot share them. |
| At least two buffers in the pool that carries LE data | This adapter can hold only one data packet at a time. Sharing requires room for at least two. |
| The size of that pool is known | This adapter did not report how many data packets it can hold, so it cannot share LE peripherals. |

**The buffer rule.** The pool that carries LE data is the adapter's LE pool, or the BR/EDR pool if the adapter has no LE pool. The broker cannot split a pool with one buffer (see [Data buffers](#data-buffers)), so Windows would get no LE connection.

The check also looks at the BR/EDR pool by itself, for classic devices. If only that pool is too small, LE peripherals are still shared. In that case, Windows cannot connect to classic devices (status 0x0D), and the log says so. If the adapter cannot share LE peripherals, sharing does not start at all, even if classic devices would work.

### Hardware checklist

For each adapter family:

1. Unplug the adapter and plug it in again, so that the chip loses its firmware. Turn sharing on and start classic audio.
2. Check in the log that the loader finished (or, for Realtek and `.hcd` files, that the firmware is running) before the section shows **Ready**.
3. Pair an LE mouse or keyboard in Windows. Use it for ten minutes while audio plays. Then send a file to a phone.
4. Stop and start audio again without unplugging the adapter. The loader should report that the firmware is already running.
5. Turn sharing off and check that ordinary audio works.

Also check these:

- **Qualcomm, AR30xx, Broadcom and Realtek driver files**: whether the adapter disconnects from USB after its loader runs, and whether the shared transport finds the adapter again.
- **Realtek RTL8761B and similar**: a cold start, because the whole firmware goes through the broker.
- **CSR and older Broadcom**: which message appears on an adapter without LE. For adapters with LE, note the buffer counts in the log (`shared_radio`, "the adapter can be shared").
- **BlueCaster's own driver**: the same steps again, once a signed driver exists.

## Classic devices

Windows can search for classic devices, connect to them, pair with them and exchange data. The code is in `shared/broker/classic.rs`. So far only the emulator tests it, with a keyboard and mouse and with file transfers. Nobody has tried it with Windows and a real adapter yet.

**Who owns a device.** The adapter and a classic device have only one link and one link key between them, so each device belongs to either BlueCaster or Windows, with all its profiles. BlueCaster owns every device it is connected or connecting to, and every audio device saved in BlueCaster. Windows can have any other device. If BlueCaster connects to a device that Windows is using, the broker first ends Windows' link to it.

The broker sends each event to the owner of its handle. Pairing events have no handle, so the broker goes by the address. Commands for a device that the other side owns get Unknown Connection Identifier (0x02).

When the broker refuses Windows' Create Connection, the status gives the reason:

| Status | Reason |
| --- | --- |
| 0x0F, Unacceptable BD_ADDR | BlueCaster owns the device. This status applies only to that device. 0x0C would suggest trying again, and 0x0B would mean that Windows already has a link. |
| 0x0B, Connection Already Exists | Windows already has a link to the device, or is connecting to it |
| 0x09, Connection Limit Exceeded | Windows already has three connections |
| 0x0D, Limited Resources | The adapter has only one data buffer |
| 0x0C, Command Disallowed | BlueCaster is still starting the adapter |

**When Windows gets the radio.** Searches, connection attempts and name requests take airtime from audio. The broker accepts them at once and runs them one at a time:

- None starts while BlueCaster connects or starts its stream. This wait ends once audio has flowed for a second, and after 8 seconds at most. When a stream stops, the broker waits up to 3 seconds in case it restarts.
- When BlueCaster connects to a device, the broker ends a Windows search early, or cancels a connection attempt or name request and repeats it later. BlueCaster waits up to 4 seconds for the attempt or request to stop.
- While audio plays, a search takes at most 2.56 seconds, and the next one starts at least 20 seconds later.
- A connection attempt lasts at most 5.12 seconds. BlueCaster's own page timeout is much longer, and the adapter has only one setting for both.
- Anything that cannot start within 10 seconds fails. A search then ends with nothing found, so Windows always gets an answer (#983).

If BlueCaster is searching too, Windows gets the results of that search.

**Settings that both sides write.** The virtual controller keeps Windows' settings to itself: name, device class, scan settings, event mask and event filter. Three things reach further:

- The adapter's event mask also includes the events that Windows' links need.
- The adapter's inquiry mode follows the side that is searching.
- Pairing uses the Secure Simple Pairing and Secure Connections settings that BlueCaster gave the adapter. Until Windows turns on Secure Connections, the broker reports keys and encryption as they would be without it.

**Still missing: incoming connections.** When a classic device starts the connection, as a paired keyboard does when a key is pressed, the connection still goes to BlueCaster, not Windows. To change that, the broker has to:

- choose an owner for each Connection Request, for example by remembering which devices Windows paired
- combine both sides' page scan and inquiry scan settings, and their scan intervals
- decide whose name, device class and inquiry response data other devices see
- apply Windows' event filter, and its authentication and pairing settings, to Windows' devices only

Voice links need an owner too. The broker refuses voice links from devices that Windows owns.

## Data buffers

The adapter has a fixed number of buffers for outgoing data (ACL). `shared/broker/credits.rs` splits them so that Windows' data cannot hold up audio:

- Windows' share is a quarter of the buffers, at least one and at most three. BlueCaster is told that the adapter has only the rest. With 8 buffers, Windows gets 2 and BlueCaster 6.
- An adapter with one buffer leaves none for Windows, so Windows cannot connect.
- A separate pool for LE (MediaTek) is split too: Windows gets one buffer of it.
- Windows never has more packets in the adapter than its share. The rest wait in the broker until the adapter reports a packet as sent, or the link ends.

Windows is told of four classic buffers of the adapter's own size, up to 1021 bytes. This keeps the next packets ready in the broker.

## Known limits

- The headset microphone does not work while sharing: the shared transport carries no voice (SCO) audio.
- Classic devices cannot start a connection to Windows. Windows has to connect to them.
- Sharing starts only when at least one LE peripheral is listed, even if only classic devices are used.
- Any program on this PC can connect to the USB/IP port and see that a virtual controller is there. Only the usbip-win2 driver can attach the controller. BlueCaster refuses all other programs.
- The virtual controller is attached to Windows once per stack start. After Windows detaches it (`usbip detach`), sharing resumes only at the next stack start.
- BTstack repeats its first HCI Reset if the adapter does not answer. While sharing, the repeat waits in the broker behind the first one and never reaches the adapter. An adapter that misses the first command still starts for ordinary audio, but not for sharing.
- The virtual controller's list of LE features and commands is fixed. An older adapter may refuse a request that Windows makes because of that list. Windows then gets the adapter's error.
- Outside the tested configuration: rotating peripheral addresses, LE Audio sharing, and multiple physical adapters with identical USB IDs.

## Linux

On Linux, BlueCaster shares its adapter with the system's own Bluetooth (BlueZ). The system gets a virtual Bluetooth controller, and BlueCaster keeps the real adapter. Your keyboard, mouse or gamepad then stays connected to the system while BlueCaster streams. The rules are the same as on Windows, including those for [classic devices](#classic-devices) and the [known limits](#known-limits).

### How it works

The broker and the virtual controller are the same code as on Windows. Only the last step is different:

- `shared/presenter/linux.rs` opens `/dev/vhci`, the kernel's virtual HCI device. There is no USB/IP on Linux.
- The kernel creates a controller such as `hci1` and sets it up. The system's Bluetooth service then uses it like any other adapter.
- BlueCaster opens the device only after it knows the real adapter's address. If nothing is written to an open `/dev/vhci`, the kernel creates a controller after about a second.
- The virtual controller disappears when BlueCaster closes the device. This also happens if BlueCaster crashes.
- `linux_hci.rs` leaves virtual controllers out of the adapter list, so BlueCaster never opens its own.

During setup, Linux asks for the number of inquiry access codes, and stops if the controller does not know the command. The virtual controller therefore supports three more commands on Linux (`LINUX_COMMANDS` in `vhci.rs`). Windows still gets the same answers as before.

In the code, logs and traces of the broker, "Windows" means the operating system that uses the virtual controller. On Linux, that is Linux.

### Requirements

- **Kernel modules:** `hci_vhci` for the virtual controller, and `uhid` for LE keyboards and mice. On Ubuntu, both are in the package `linux-modules-extra`. If `/dev/vhci` is missing, run `sudo modprobe hci_vhci`.
- **Bluetooth service:** BlueZ must be running, and Bluetooth must be turned on. If the service does not use the virtual controller within 15 seconds, BlueCaster shows a message. The audio keeps playing.
- **Permission:** Only root can open `/dev/vhci`. Install BlueCaster's helper with the option `--share`:

  ```bash
  sudo sh packaging/linux/install-helper.sh --share
  ```

{: .warning }
With `--share`, every user of the computer can use the helper to create virtual Bluetooth controllers. A program could use one to present a fake keyboard to the system. Do not use `--share` on a computer that you share with people you do not trust. Packages must not turn it on by default.

### Supported adapters

| How BlueCaster reaches the adapter | Adapters that can be shared |
| --- | --- |
| Through the system's driver | Every adapter that the system can use. The driver has already loaded the firmware |
| Directly over USB | Only adapters that need no firmware from BlueCaster, such as CSR adapters |

BlueCaster tries the system's driver first. It opens the adapter directly only if that driver is not available, or if you start BlueCaster with `--adapter-way direct`. If the adapter needs firmware and the system's driver is not available, sharing does not start, and BlueCaster shows the reason.

So far, only emulated adapters have been tested.

### Turning on sharing

The BlueCaster window is not available on Linux yet. Add these lines to `settings.json`, then start BlueCaster:

```json
"debug_mode": true,
"dev_features": { "peripherals": true },
"shared_radio_enabled": true,
"shared_radio_adapter": "0A12:0001",
"shared_radio_peers": [{ "address": "XX:XX:XX:XX:XX:XX", "name": "Keyboard" }]
```

`shared_radio_adapter` is the adapter's USB ID or the name of its controller, such as `hci0`. After BlueCaster connects to the headphones, pair the peripherals in the system's Bluetooth settings.

### End-to-end test

`tools/emu/share_linux_test.py` tests sharing with the real kernel and BlueZ. BlueCaster streams SBC to an emulated headset. Meanwhile, BlueZ pairs an emulated LE keyboard through the virtual controller. The test then compares the kernel's input events with the reports that the keyboard sent. Other cases cover a classic keyboard, a keyboard that reconnects, both ways to reach an adapter, a crash, and each missing requirement.

Run the test in a virtual machine with `share_linux_test.sh`, because it starts its own Bluetooth service. This also works in WSL, even though the WSL kernel has no `hci_vhci` or `uhid`. You need root, `/dev/kvm`, QEMU and debug builds of `bluecaster-core` and `bluecaster-hci-open`:

```bash
cargo build -p bluecaster-core-exe -p bluecaster-hci-open
sudo env ROOT=/path/to/system BUILD_DIR=/path/to/decoder tools/emu/share_linux_test.sh
```

`ROOT` is a folder with the files of a Linux system, including its kernel, modules and BlueZ. The default is the running system. You can also use an Ubuntu desktop image without installing it. Mount the image and its three `minimal*.squashfs` layers read-only, then combine the layers with a read-only overlay. The last run used Ubuntu 24.04.4 with kernel 6.17 and BlueZ 5.72.

Several cases also list which commands Linux sent to the virtual controller and whether any of them are unknown.

## Other operating systems

On macOS, the shared radio refuses to open with a real adapter, because BlueCaster cannot present the virtual controller to macOS yet. The emulated setup of the [debug peer](debug-peer.md) works on every system. To support another system, add a `Presenter` in `shared/presenter.rs`.

## Build and test

Sharing is part of the core and needs no build option.

**Without hardware:**

- The [debug peer](debug-peer.md) plays both the device (LE or classic) and Windows, and
  shows where the broker sent each packet. Its page also explains what sharing does
  not support yet.
- `cargo test -p hci-transport` covers the broker's routing, the virtual controller's
  answers, the USB/IP framing and the shared transport's open on both USB links.

**On hardware**, you need:

- a controller on WinUSB (or on BlueCaster's own driver, once a signed driver exists)
- firmware for the controller
- a classic audio receiver, a BLE peripheral and a classic keyboard or phone

Verify the chosen audio codec in BlueCaster, read actual peripheral input in Windows
and send a file to the phone. Validate cold startup, disconnect/reconnect and disabling
sharing separately.
