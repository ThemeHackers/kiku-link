---
title: BlueCaster driver method (developer note)
layout: default
nav_exclude: true
english_only: true
---

# BlueCaster driver method (developer note)

BlueCaster can talk to a USB Bluetooth adapter in two ways. For now, both
are available side by side:

- **WinUSB** (the default for everyone): Windows' own generic USB driver.
  Microsoft signs it, so BlueCaster ships no driver.
- **BlueCaster driver** (experimental, developer mode): `BlueCasterUsb`,
  BlueCaster's own kernel driver for one adapter. The driver passes USB
  requests through and does nothing more. Every HCI rule, chip quirk and
  stream policy stays in the app.

Status:

- **The driver builds and passed its first bring-up in a test VM** on a
  full-speed adapter, with Driver Verifier. In the same VM, the BlueCaster
  service brought the adapter up through the driver. No headphones have
  been connected yet. See "The app on the driver" in
  [drivers/bluecaster-usb/README.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/develop-v3.x/drivers/bluecaster-usb/README.md).
- **Only the service opens the device.** Only SYSTEM and Administrators can
  open the driver's device, so a core that runs as an ordinary user process
  cannot use the driver method.
- **No release ships the driver package.** Until a signed package exists,
  BlueCaster refuses to bind an adapter to the driver
  (`error.driver_package_missing`). WinUSB behaves exactly as before.
- **Verified**: the app side against an in-memory driver (unit tests) and
  on the emulator (WinUSB path). On a real adapter with the driver, only
  starting and stopping the adapter have been tested so far. See
  [What is verified](#what-is-verified).

## Three layers

| Layer | What it holds | Where |
|---|---|---|
| Common | Everything from the HCI-over-USB logic up: endpoint discovery, the event, ACL and SCO loops, SCO alternate settings, MediaTek interface 2 ISO data, the Intel bootloader path, HCI Reset on close, statistics, BTstack and everything above it | `hci-transport` `UsbTransport<L>`, `iso_intr`, bt-host, core |
| Per method | The USB link (how requests reach the adapter) and the binding step (what the helper installs on the adapter) | `hci-transport/src/usb_link/{winusb,driver}.rs`; `win-sys/src/binding.rs`, `win-sys/src/driver.rs`, `bluecaster-driver.exe` |
| The driver | A KMDF pass-through that checks every request and forwards it to the adapter's pipes | `drivers/bluecaster-usb/` (its own Cargo workspace), contract in `driver-proto` |

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TB
    subgraph common["Common to both methods"]
        host["bt-host / BTstack:<br>HCI, L2CAP, A2DP, LE Audio"]
        tr["UsbTransport&lt;L&gt;:<br>event / ACL / SCO / ISO loops,<br>chip quirks, HCI Reset on close"]
        host --> tr
    end
    subgraph method["Per method"]
        wl["WinUsbLink:<br>nusb + win-sys<br>(isochronous, raw control)"]
        dl["DriverLink:<br>overlapped IOCTLs<br>(driver-proto)"]
        bind["bluecaster-driver.exe:<br>assign / restore / repair / move<br>--method winusb | driver"]
    end
    tr --> wl
    tr --> dl
    wl --> winusb["winusb.sys<br>(Microsoft)"]
    dl --> own["BlueCasterUsb.sys<br>(drivers/bluecaster-usb)"]
    winusb --> usb["USB Bluetooth adapter"]
    own --> usb
    bind -.->|"installs"| winusb
    bind -.->|"installs"| own
```

### Who decides the link

The core decides per adapter, from what the adapter is bound to
(`DriverKind`), in `crates/core/src/adapter.rs` (`configure`, `usable`,
`pick_link`):

- An adapter on WinUSB opens through `WinUsbLink`.
- An adapter on BlueCaster driver opens through `DriverLink`, but only while
  **Developer > Adapters > BlueCaster driver** is on (`Settings::own_driver`,
  which also needs developer mode).
- The link of the chosen (or command-line) adapter wins. With no adapter
  chosen, WinUSB wins whenever any adapter is on it, as before BlueCaster
  driver existed. Only adapters on the winning link count for chip setup
  and the firmware loaders.
- A chip tool's adapter (probe, script) uses the link of that adapter
  (`link_for_instance`).
- The shared radio's adapter (stored as VID:PID) uses the link of a free
  adapter with those IDs, one on WinUSB first (`shared_radio_link`). The
  shared transport and its Intel or MediaTek firmware loader both open
  the adapter through that link (`TransportConfig::SharedRadio::link`,
  `usb_backend`). If every adapter with those IDs is on BlueCaster driver
  while the switch is off, the stack runs without sharing.
- While the switch is off, an adapter on BlueCaster driver is never opened.
  The adapter stays listed as **BlueCaster driver**. Its card explains why
  (`AdapterIssue::OwnDriverOff`, `error.own_driver_bound_off`) and offers
  **Restore original driver**. A start that finds only that adapter shows
  the same message.

## The contract: nothing lost

Every USB operation the transport uses is a method of the link traits
(`hci-transport/src/usb_link.rs`). A link that implements all of them can
do everything WinUSB does. The driver link carries each one as an IOCTL
of `driver-proto` (its crate docs hold the full table):

| Link trait method | IOCTL |
|---|---|
| `UsbLink::available`, `list` | SetupAPI by the driver's interface GUID, service query |
| `UsbLink::open` | open + `GET_VERSION`, `GET_DEVICE_INFO`, `GET_CONFIG_DESCRIPTOR` (cached) |
| `LinkDevice::device_descriptor`, `speed`, `active_configuration`, `configurations` | cached at open |
| `LinkDevice::claim_interface` | `CLAIM_INTERFACE`, `GET_ALT_SETTING`; released by `RELEASE_INTERFACE` |
| `LinkInterface::set_alt_setting` | `SET_ALT_SETTING` |
| `LinkInterface::control_in` / `control_out` | `CONTROL_IN` / `CONTROL_OUT` |
| `LinkInterface::control_out_raw` | `CONTROL_OUT` with `CONTROL_RAW` (reserved type or recipient) |
| `LinkInterface::isoch_pipes` | `QUERY_PIPES` |
| `LinkInterface::isoch_in` / `isoch_out` | `ISOCH_REGISTER`, ended by `ISOCH_UNREGISTER` |
| `LinkPipe::submit` | `READ_PIPE` / `WRITE_PIPE`, one overlapped IOCTL per transfer (interface 0's reads with `PIPE_READ_TIME` on a 1.1 driver) |
| `LinkPipe::cancel_all` | `ABORT_PIPE` + `CancelIoEx` |
| `LinkPipe::clear_halt` | `RESET_PIPE` |
| `IsochInStream::submit` / `IsochOutStream::submit` | `ISOCH_READ` / `ISOCH_WRITE` (`ISOCH_CONTINUE`) |
| `IsochInStream::abort` / `IsochOutStream::abort` | `ABORT_PIPE` + `CancelIoEx` |
| (not used yet) | `CYCLE_PORT` |

Errors keep WinUSB's Win32 codes (`driver_proto::status`), so the transport
reads a stall, a cancel or a gone adapter the same way on both links.

The scenarios in `usb_link/scenarios.rs` run the same on the WinUSB-style
fake link and on the driver link over an in-memory driver. Both must
produce the same log of requests to the adapter. One scenario opens the
shared radio's adapter through each link.

## No-regression audit

Every USB-level capability and recovery path of the WinUSB method, and how
the driver method covers it:

| Capability or path | Driver method |
|---|---|
| Open, close, exclusive use | Driver link (`open`, one open at a time in the driver) |
| HCI Reset on close | Shared (`UsbTransport`) |
| Firmware loaders' control transfers | Shared, over `control_out` / `control_in` |
| Raw control transfer with a reserved recipient | Driver link (`CONTROL_RAW`); whether the driver passes it unchanged is still open |
| Intel bootloader (Secure Send on bulk OUT, answers on bulk IN) | Shared |
| SCO over interface 1 alternate settings | Shared; streams in the driver link |
| MediaTek LE Audio ISO data on interface 2 | Shared (`iso_intr`) |
| ACL timing statistics, link quality facts | Shared (`usb::STATS`) |
| USB descriptors for diagnostics, last opened adapter | Shared |
| Adapter unplugged mid-stream | Shared: the driver link maps `DEVICE_NOT_CONNECTED` to `Disconnected`, the transport calls `Upstream::fail` |
| Sleep and resume, a dead handle after a port cycle | Shared: the core sees the stale power state or the dead controller and starts a new stack, whose transport opens the adapter again (`ensure_host`). The driver link fails the same way, so the same restart runs |
| Replug recovery (USB port reset) | Shared: the helper resets the hub port, whatever driver the adapter has |
| Health and diagnostics facts (Device Manager state) | Shared (device node); `OwnDriverOff` added |
| Probe before a start (another program holds it, vendor-class interface 0) | Driver link (`usb_link::probe`), while the switch is on |
| Vendor-class adapter registration | Driver link probe; adapters on BlueCaster driver also count as known |
| Idle address read (two adapters of one model) | Driver link (`usb_link::probe::read_bd_addr`), while the switch is on |
| A2DP sink tool and Auracast assistant on a second adapter | Shared; the child reads the main settings' switch |
| Shared radio (Windows BLE sharing) and its firmware loader | Shared: `SharedRadio` and the loader open the adapter through `usb_backend` with the link the core picked. Its adapter list includes adapters on BlueCaster driver while the switch is on |
| `CYCLE_PORT` from the app (no administrator rights) | **Missing**, but WinUSB has no such path either |

On a real adapter with the driver, only open, close and HCI Reset on close
have run so far, in the test VM (see [What is verified](#what-is-verified)).

## Safety model

- **Developer mode only.** The switch sits in **Developer > Adapters**. Turning
  developer mode off turns the switch off for good (`merge_settings`).
- **A strong warning first.** Turning the switch on opens a dialog that
  says Windows can crash with a blue screen at any time, and that unsaved
  work is lost. The user must select a check box. `settings.set` never
  turns the switch on; only `adapter.own_driver_enable` does, after the
  dialog.
- **The core refuses as well.** `adapter.assign` with the driver method
  fails unless the switch is on (`error.own_driver_off`), whatever client
  asks. It also fails while the install has no driver package
  (`error.driver_package_missing`).
- **Per device.** The helper installs the driver on the one adapter chosen,
  never on a class or a hardware ID.
- **Restore paths.** **Restore original driver** works for both methods. So
  do repair and move, which keep the adapter's method. The uninstaller
  restores adapters on either method. Turning the switch off keeps bound
  adapters listed, with **Restore original driver** still available.

## Versioning

The app and the driver can be updated separately. The app opens the driver's device and
sends `GET_VERSION` first:

- the same `PROTOCOL_MAJOR`, a minor version of at least
  `MIN_DRIVER_MINOR`, and every bit of `REQUIRED_CAPABILITIES`: the open
  continues
- anything else: refused as `DriverMismatch`, shown as
  `error.own_driver_version`

A minor version only adds IOCTLs or capability bits. A major version
changes a layout.

Protocol 1.1 adds `CAP_READ_TIME`, which is optional. The app opens a 1.0
driver as before and only goes without the read timing below. A 1.1 driver
behaves like 1.0 for an app that never sets `PIPE_READ_TIME`.

## Timing

What the driver method adds over WinUSB to keep delay low:

- **Pipe threads at audio priority.** The driver link runs one thread per
  bulk or interrupt pipe (`usb-drv-0xNN`). Each pipe thread starts the
  pipe's transfers and passes their completions to the transport. These
  threads use the same priority hook as the transport's own threads (MMCSS
  "Pro Audio" in the service). An event read that waits behind other work
  delays Number Of Completed Packets, and with it the next media packet.
- **Read completion times** (protocol 1.1). Interface 0's reads carry the
  time the driver completed them (`PIPE_READ_TIME`). The link measures how
  late the event and ACL readers picked each one up. The stream health
  line in the log shows the result as "driver: event reads picked up <= x
  ms (avg, pipe thread, reads), ACL reads <= y ms". The line contains
  only numbers. WinUSB and 1.0 drivers show nothing there.

The scenarios in `usb_link/scenarios.rs` run the driver link on a 1.1 and
on a 1.0 driver.

Measured on 2026-12-22 in the test VM with Driver Verifier on (full-speed
adapter, 4 virtual CPUs). The `driver_link_timing` example of
hci-transport sends HCI commands one after another and reads each
Command Complete, with 8 busy processes at normal priority:

| Pipe threads | Event read picked up after the driver completed it | Command round trip |
|---|---|---|
| Normal priority (before), transport threads at Pro Audio | avg 65 ms, max 170 to 179 ms | avg 79 ms, max 266 ms |
| Pro Audio (now) | avg 0.15 ms, max 1.7 to 2.0 ms | avg 3.2 ms |
| Pro Audio, transfers started on the submitting thread (not kept) | avg 0.19 to 0.20 ms, max 13 to 19 ms | avg 3.2 ms |
| Everything at normal priority | avg 21 ms, max 98 to 166 ms | avg 79 ms |

Without load, reads were picked up after 0.13 to 0.15 ms on average and
0.9 ms at most. Starting transfers on the submitting thread was measured
and not kept: it gave no gain, and its maximum under load was worse.

## What is verified

| Part | State |
|---|---|
| `driver-proto` (layouts, checks, handshake) | Unit tests |
| Driver link against an in-memory driver | Unit tests (`usb_link/scenarios.rs`, both links) |
| Link choice, health rules, messages | Unit tests (`adapter.rs`, `adapter_health.rs`) |
| Shared radio on either link, its adapter list | Unit tests (`usb_link/scenarios.rs`, `adapter.rs`, `ui-model` `shared_radio.rs`) |
| WinUSB path unchanged | Unit tests and the full emulator run |
| `win-sys` port (real IOCTLs) | Compiles only |
| The driver (`drivers/bluecaster-usb`) | Builds; bring-up steps 1 to 5 passed in a VM (the `driver_bringup` example in win-sys). Protocol 1.1 (`PIPE_READ_TIME`): 89 of 89 checks in the VM on 2026-12-22, with and without Driver Verifier |
| Driver link timing on the driver | In the VM: the `driver_link_timing` example of hci-transport (see [Timing](#timing)) |
| The service on a real adapter on the driver | In the VM: open, chip setup, `HCI ready`, close and reopen (service stop and restart, `adapter.restart`), with and without Driver Verifier |
| A core that is not the service | In the VM: refused with `error.own_driver_needs_service` |
| Realtek firmware download over the driver | In the VM, with Driver Verifier on: after the adapter lost power, the service downloaded the patch in 0.45 s and the firmware started |
| Binding through the service (`adapter.assign`, `adapter.restore_driver`) | In the VM: `adapter.restore_driver` put the adapter back on the vendor's driver, and `adapter.assign` bound the adapter to the driver again. Each needed the user to confirm the elevation prompt |
| Streaming to headphones | In the VM, with Sony headphones using an existing pairing: LDAC 990 kbps from the test tone and from system audio, stop and start, service stop while streaming, no USB errors. The tone run also passed with Driver Verifier on |
| SCO voice (mSBC) | In the VM: a 38 s voice link through the microphone test, no failed isochronous packets, then back to A2DP. With Driver Verifier on: ten voice links of up to 38 s, six of them ended by a stream stop. Writes never failed. At each close, every pending transfer ended with `CANCELLED`. There was no Verifier stop. A few reads fail while a link runs (driver README, open point 10) |
| Adapter lost while open | In the VM, by accident: the host lost the adapter's hub. With Driver Verifier on, the driver unloaded with no Verifier stop. After the replug, the service opened the adapter again at its next 5-minute check |

## Once driver signing is available

1. **Signing.** On Windows 10 1607 and later with Secure Boot, Windows loads
   only kernel drivers that Microsoft signed. An Authenticode signature on
   its own is not enough, whoever issues the certificate. The package needs
   attestation signing through the Microsoft Hardware Dev Center (Partner
   Center Hardware Dashboard, which requires an EV certificate to register)
   or WHQL.
2. **Build.** Done: the driver builds with the WDK (`cargo wdk build`, see
   the driver's README, "Building"). The remaining open points need hardware.
3. **Hardware bring-up** on a separate test PC with Driver Verifier and a
   kernel debugger: follow "First hardware bring-up" in
   [drivers/bluecaster-usb/README.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/develop-v3.x/drivers/bluecaster-usb/README.md).
4. **Release pipeline.** Add a step that builds the driver, submits it for
   signing, and puts the signed package (`bluecasterusb.inf`, `.sys`,
   `.cat`) into a `driver` folder beside `bluecaster-driver.exe` in both
   architectures' installers. Service setup also copies that folder into
   the service folder (`SERVICE_DIRS`), because in service mode the
   agent runs the helper from the service folder.
5. **App.** Once the package ships, `error.driver_package_missing` stops
   appearing and the switch can bind adapters. Keep the switch in developer
   mode until real adapters have run on the driver.

## Direction

The same pattern is intended for other parts: run the new way beside the
old one, keep the old one as the default, and switch once the new one has
proven itself. This is a direction, not a plan with dates.

1. **WinUSB to BlueCaster's own USB driver** (this note).
2. **The bundled virtual audio cables to BlueCaster's own virtual audio
   device.** A second driver on the same install and signing base, once
   signing exists.
3. **BTstack to BlueCaster's own Rust stack.** The first step is moving
   `HciBackend` and `ControlRequest` out of `btstack-sys` into a neutral
   crate, so transports stop depending on BTstack.
