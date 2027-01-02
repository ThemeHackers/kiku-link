---
title: BlueCaster driver method (developer note)
layout: default
nav_exclude: true
english_only: true
---

# BlueCaster driver method (developer note)

BlueCaster can talk to a USB Bluetooth adapter in two ways:

- **WinUSB** (the default for everyone): Windows' own generic USB driver.
  Microsoft signs it, so BlueCaster ships no driver.
- **BlueCaster driver** (experimental, developer mode): `BlueCasterUsb`,
  BlueCaster's own kernel driver for one adapter. The driver passes USB
  requests through and does nothing more. Every HCI rule, chip quirk and
  stream policy stays in the app.

Status:

- **The driver works in a test VM** with a real full-speed adapter, with and
  without Driver Verifier. On 2026-12-20 and 2026-12-21 the BlueCaster service
  streamed LDAC 990 kbps to Sony headphones and ran mSBC voice links through
  the driver. See "The app on the driver" in
  [drivers/bluecaster-usb/README.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/develop-v3.x/drivers/bluecaster-usb/README.md).
- **Not tested yet**: a physical PC and a high-speed adapter. The driver's
  code changed on 2026-12-24 (the `driver-logic` crate and protocol 1.2), and
  that version has not been loaded in the VM yet.
- **Only the service opens the device.** Only SYSTEM and Administrators can
  open the driver's device, so a core that runs as an ordinary user process
  cannot use the driver method.
- **No release ships the driver package.** Until a signed package exists,
  BlueCaster refuses to bind an adapter to the driver
  (`error.driver_package_missing`). WinUSB behaves exactly as before.
- **The app side** also has unit tests against an in-memory driver. The
  emulator covers the WinUSB path. [What is verified](#what-is-verified) lists
  the state of each part.

## Three layers

| Layer | What it holds | Where |
|---|---|---|
| Common | Everything from the HCI-over-USB logic up: endpoint discovery, the event, ACL and SCO loops, SCO alternate settings, MediaTek interface 2 ISO data, the Intel bootloader path, HCI Reset on close, statistics, BTstack and everything above it | `hci-transport` `UsbTransport<L>`, `iso_intr`, bt-host, core |
| Per method | The USB link (how requests reach the adapter) and the binding step (what the helper installs on the adapter) | `hci-transport/src/usb_link/{winusb,driver}.rs`; `driver-info/src/binding.rs`, `win-sys/src/driver.rs`, `bluecaster-driver.exe` |
| The driver | A KMDF pass-through that checks every request and forwards it to the adapter's pipes | `drivers/bluecaster-usb/` (its own Cargo workspace), contract in `driver-proto`, decisions that need no kernel in `driver-logic` |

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
(`DriverKind`), in `crates/app/core/src/adapter.rs` (`configure`, `usable`,
`pick_link`):

- An adapter on WinUSB opens through `WinUsbLink`.
- An adapter on BlueCaster driver opens through `DriverLink`, but only while
  **Adapters > Developer > BlueCaster driver** is on (`Settings::own_driver`,
  which also needs developer mode).
- The link of the chosen (or command-line) adapter wins. With no adapter
  chosen, WinUSB wins whenever any adapter is on it, as before BlueCaster
  driver existed. Only adapters on the winning link count for chip setup
  and the firmware loaders.
- A chip tool's adapter (probe, script) uses the link of that adapter
  (`link_for_instance`).
- The shared radio's adapter (stored as VID:PID) uses the link of a free
  adapter with those IDs, one on WinUSB first (`shared_radio_link`). The
  shared transport and the adapter's firmware loader both open
  the adapter through that link (`TransportConfig::SharedRadio::link`,
  `hci-transport/src/source.rs`). If every adapter with those IDs is on
  BlueCaster driver while the switch is off, the stack runs without
  sharing.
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
| (the link itself, for the log) | `GET_STATS` on a 1.2 driver |
| `LinkDevice::cycle_port` | `CYCLE_PORT`, if the driver has `CAP_CYCLE_PORT` |

Errors keep WinUSB's Win32 codes (`driver_proto::status`), so the transport
reads a stall, a cancel or a gone adapter the same way on both links.

An `ISOCH_READ` that lost every packet succeeds, and each packet carries its
USBD status. This is a behaviour fix within protocol 1.1, without a
capability bit: the layout is unchanged, and the app already had to handle
failed packets in a successful read. An older driver fails such a read with
Win32 57 instead. The transport treats both the same: it drops the SCO
packet that was cut short and continues with the next read.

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
| Adapter arrives or leaves (plugged in, port cycle, driver change, resume) | Shared: the core is notified of both methods' device interfaces and checks the adapters at once (`adapter_watch.rs`). See [Adapter arrival](#adapter-arrival) |
| Replug recovery (USB port reset) | Driver link first (`CYCLE_PORT`), then the shared path: the helper resets the hub port, whatever driver the adapter has. See [Replug recovery](#replug-recovery) |
| Health and diagnostics facts (Device Manager state) | Shared (device node); `OwnDriverOff` added |
| Probe before a start (another program holds it, vendor-class interface 0) | Driver link (`usb_link::probe`), while the switch is on |
| Vendor-class adapter registration | Driver link probe; adapters on BlueCaster driver also count as known |
| Idle address read (two adapters of one model) | Driver link (`usb_link::probe::read_bd_addr`), while the switch is on |
| A2DP sink tool and Auracast assistant on a second adapter | Shared; the child reads the main settings' switch |
| Shared radio (Windows BLE sharing) and its firmware loader | Shared: `SharedRadio` and the loader open the adapter through `usb_backend` with the link the core picked. Its adapter list includes adapters on BlueCaster driver while the switch is on |
| `CYCLE_PORT` from the app (no administrator rights) | Driver link. WinUSB has no such path |

These rows have run on a real adapter with the driver, all in the test VM: open,
close, HCI Reset on close, the Realtek firmware download, streaming, SCO voice,
and binding and restoring through the service. The Intel and MediaTek paths,
replug recovery and the shared radio have not run yet (see
[What is verified](#what-is-verified)).

## Adapter arrival

An adapter that is plugged in or comes back is used again within about a
second, on both methods. The adapter list in the window updates by itself.

- **Source.** Windows notifies the core through `CM_Register_Notification`,
  which needs no window and works in a service. The core watches three
  device interface classes: every USB device, adapters BlueCaster bound to
  WinUSB, and adapters on BlueCaster driver.
- **One check per plug.** One plug sends several notifications. The core
  waits until none has come for 0.3 s (1 s at most), then checks once.
  Checks are at least 1 s apart. Other USB devices are ignored.
- **Held back.** Nothing is checked while the driver helper runs or while
  the PC sleeps. The check follows right after.
- **Arrival.** If the adapter is not ready yet, the core tries again after
  1 s and 3 s more. A session that is reconnecting because its adapter was
  lost tries again at once.
- **Removal.** The list updates at once. A stream ends through its own
  failure path. An idle stack is checked after 5 s, so that an adapter that
  only restarts is not replaced by another one.
- **Repeated failures.** After 6 failed starts within 5 minutes, arrivals
  no longer start the stack until 5 minutes have passed since the earliest
  one. Some chips restart on USB when their start fails, and this keeps
  them from looping.
- **Fallback.** The timers stay: every 30 s with a stack, every 5 minutes
  without an adapter.

An adapter that has no driver at all sends no notification until Windows
installs one. It appears in the list after a refresh.

## Replug recovery

Some failures need the adapter to be unplugged and plugged in again. For an
adapter on BlueCaster driver, the app can reset the USB port instead, which
Windows handles as a replug. The reset needs no administrator rights and no
signed-in user, so it also works in the service. The rules are in
`crates/app/core/src/port_cycle.rs`.

```mermaid
flowchart TD
    fail["The start failed, and<br>a replug may help"] --> limit{"Already reset in the<br>last 5 minutes?"}
    limit -->|no| cycle["CYCLE_PORT"]
    cycle --> back{"Adapter gone within 3 s<br>and back within 10 s?"}
    back -->|yes| again["Start the stack<br>once more"]
    again --> ok["Adapter works"]
    again -->|fails| msg["The user sees<br>the usual message"]
    limit -->|yes| msg
    back -->|no| msg
```

- **After a failed start.** The core resets the port when the controller did
  not answer, a firmware download stopped part way, or a firmware loader
  asked for a replug. A controller that did not answer is first opened a
  second time, as on WinUSB. When the adapter is back, the core starts the
  stack once more. If that fails too, the user sees the usual message.
- **Repair.** **Restart device** on the adapter's card resets the port
  through the driver first. If the adapter then works, there is no
  administrator prompt. Otherwise the helper's steps run as before. An
  adapter on WinUSB whose chip does not answer also gets **Restart device**.
  The helper then resets its port at once (`repair --action reset_port`),
  because Windows still reports the device as working.
- **Who sends the request.** The driver takes one open at a time, so the
  stack closes the adapter first. The process that ran the stack then opens
  the adapter again only to send `CYCLE_PORT`. A child process with a second
  adapter does the same for its own adapter.
- **Waiting.** The adapter must leave within 3 s and be back within 10 s. The
  core listens for the arrival notifications and also looks at the device
  list every 0.1 s.
- **If it does not help.** The driver may refuse, or the adapter may stay or
  not come back. After a failed start, the user then sees the message to
  replug the adapter. The core never opens the administrator prompt by
  itself. A repair continues with the helper.
- **Limit.** After failed starts, an adapter is reset at most once every
  5 minutes. A repair is not limited.

A port reset may not cut the adapter's power. In the test VM, a Realtek
adapter kept its firmware through `CYCLE_PORT`. An adapter that recovers only
after losing power still has to be unplugged.

On WinUSB nothing changes: only the helper can reset the port.

## Safety model

- **Developer mode only.** The switch sits in **Adapters > Developer**. Turning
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
- **Updates follow the same rules.** The core refuses to update the driver
  (`adapter.repair` with `update_driver`) unless developer mode and the
  switch are on and the install has a driver package. A failed update puts
  the old driver back.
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

Protocol 1.2 adds `CAP_STATS` and its IOCTL `GET_STATS`, also optional. With
a 1.1 or 1.0 driver, the app never sends `GET_STATS`, and the log has no
driver counters. The answer has a fixed size of 384 bytes. Reserved fields
are 0, so a later minor version can use them.

### Updating an installed driver

An app update can ship a newer driver than the one an adapter is on. The
handshake alone cannot tell the user, so the core also compares the two
packages. It never opens the device for this and needs no administrator
rights:

- **Installed**: the driver date and version Windows keeps for the device
  (`DEVPKEY_Device_DriverDate`, `DEVPKEY_Device_DriverVersion`).
- **Shipped**: `DriverVer` in `driver\bluecasterusb.inf` beside the app.

`driver_info::version` holds the rules. The date counts first, then the
version, which is how Windows ranks two packages.

| Installed driver | What happens |
|---|---|
| Older than the shipped package | The adapter's card says so (`AdapterIssue::OwnDriverOutdated`, `error.driver_outdated`) and offers **Update driver**. The adapter keeps working if the handshake accepts the driver. If the handshake refuses it, the failed start shows the same message and button |
| Same | Nothing |
| Newer | Nothing, as long as the handshake accepts the driver. Otherwise `error.own_driver_version`. BlueCaster never installs an older driver over a newer one; to go back, restore the original driver and assign BlueCaster driver again |
| Either version unknown | Nothing |

**Update driver** runs `bluecaster-driver.exe update <instance-id>`
elevated. The helper checks the versions again, installs the shipped
package on that adapter, and removes the package it replaced from the
driver store. The adapter's record of its original driver does not change.

A replaced package stays in the driver store while another adapter still
has it, even an unplugged one, because that adapter would have no driver
when it is plugged in again. Updating that adapter removes the package.
So does the next restore of any adapter from BlueCaster driver, unless a
plugged-in adapter still uses the package. The uninstaller restores
adapters the same way.

Two adapters on BlueCaster driver share one loaded driver file. After an
update of one of them, Windows may keep running the old file until both
have been updated or replugged. This has not been tested.

**Stamping.** `stampinf` writes `DriverVer` when the package is built. By
default, it uses the build's date and time of day, so a rebuild of
unchanged source counts as newer. For a release, set `STAMPINF_VERSION` to
the driver's crate version with `.0` added, and ship the same built package
until the driver changes (see "Building" in the driver's README).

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
- **Driver counters** (protocol 1.2). The driver counts how its USB transfers
  end, separately for control, bulk and interrupt in and out, and
  isochronous in and out. It also counts failed isochronous packets, gaps in
  isochronous streams, opens and power changes, and keeps the longest time a
  completion routine took. The stream health line adds the sums of the
  interval as "driver counted: ...". When the adapter is closed, a debug line
  lists every counter since the open. WinUSB and older drivers show neither.
- **LE Audio** logs the read times and the counters in lines of their own:
  "LE driver health: ..." every 10 s, and "LE driver health summary: ..." when
  the stream or broadcast ends.

The same numbers are in the app while the adapter is open:

- **Diagnostics > Stream** has a **BlueCaster driver** card with the
  driver's version and protocol, how late event and ACL reads were picked
  up, and the driver's counters. Everything counts from when the adapter was
  opened. The card is there without a stream too.
- **Copy Diagnostics** and the diagnostic bundle add the same facts to the
  adapter's block, with the capability bits and the counters of each
  transfer kind. They are numbers only, so masking changes nothing.

The core sends the facts with its link samples (`LinkSample::driver`) and
asks the driver nothing extra: `driver_facts` in hci-transport returns the
counters that the health log read last. The counters therefore move every
10 s while an A2DP stream, an LE Audio stream or an Auracast broadcast runs,
and once more when it ends. Until the first reading, the card has no
counters. An older driver shows what it has: a 1.1
driver no counters, a 1.0 driver only its version. An A2DP sink tool or an
Auracast assistant runs its stack in a child process, and the facts of that
second adapter are not shown.

A gap is an isochronous transfer that did not start in the frame right after
the previous one. The driver takes the start frame from the finished URB
(`StartFrame`). If the USB stack reports 0 there, or the endpoint is polled
less often than once per frame, no gaps are counted. Whether the USB stack
fills in the field on a real adapter is not verified yet.

The scenarios in `usb_link/scenarios.rs` run the driver link on a 1.2, a
1.1 and a 1.0 driver.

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
| `driver-logic` (status mapping, descriptors, pipe lookup, isochronous layout, slots, power state, counters) | Unit tests |
| Driver link against an in-memory driver | Unit tests (`usb_link/scenarios.rs`, both links) |
| Link choice, health rules, messages | Unit tests (`adapter.rs`, `adapter_health.rs`) |
| Shared radio on either link, its adapter list | Unit tests (`usb_link/scenarios.rs`, `adapter.rs`, `ui-model` `shared_radio.rs`) |
| WinUSB path unchanged | Unit tests and the full emulator run |
| `win-sys` port (real IOCTLs) | In the VM: the bring-up example and the service use it |
| Driver versions: parsing, comparison, the update offer, who may update | Unit tests. Reading the date and version of installed drivers also ran against real devices, read-only |
| Updating the driver (`bluecaster-driver.exe update`), removing replaced packages | Compiles only. Not run on any PC or VM |
| The driver (`drivers/bluecaster-usb`) | Builds; bring-up steps 1 to 5 passed in a VM (the `driver_bringup` example in win-sys). Protocol 1.1 (`PIPE_READ_TIME`): 89 of 89 checks in the VM on 2026-12-22, with and without Driver Verifier. Protocol 1.2 (`GET_STATS`) and the move of the decisions to `driver-logic`, both 2026-12-24, build but have not been loaded in the VM yet |
| Driver link timing on the driver | In the VM: the `driver_link_timing` example of hci-transport (see [Timing](#timing)) |
| The service on a real adapter on the driver | In the VM: open, chip setup, `HCI ready`, close and reopen (service stop and restart, `adapter.restart`), with and without Driver Verifier |
| A core that is not the service | In the VM: refused with `error.own_driver_needs_service` |
| Realtek firmware download over the driver | In the VM, with Driver Verifier on: after the adapter lost power, the service downloaded the patch in 0.45 s and the firmware started |
| Binding through the service (`adapter.assign`, `adapter.restore_driver`) | In the VM: `adapter.restore_driver` put the adapter back on the vendor's driver, and `adapter.assign` bound the adapter to the driver again. Each needed the user to confirm the elevation prompt |
| Streaming to headphones | In the VM, with Sony headphones using an existing pairing: LDAC 990 kbps from the test tone and from system audio, stop and start, service stop while streaming, no USB errors. The tone run also passed with Driver Verifier on |
| SCO voice (mSBC) | In the VM: a 38 s voice link through the microphone test, no failed isochronous packets, then back to A2DP. With Driver Verifier on: ten voice links of up to 38 s, six of them ended by a stream stop. Writes never failed. At each close, every pending transfer ended with `CANCELLED`. There was no Verifier stop. A few reads failed while a link ran. The driver has since changed how it reports such reads, which has not run on hardware yet (driver README, open point 10) |
| Adapter lost while open | In the VM, by accident: the host lost the adapter's hub. With Driver Verifier on, the driver unloaded with no Verifier stop. After the replug, the service opened the adapter again at its next 5-minute check (before the core was notified of arrivals) |
| Replug recovery through the driver | Unit tests: the request and the dead handle on the in-memory driver, the wait for the adapter, the limits, and which failures and adapters count. The app's recovery has not run on the driver yet. `CYCLE_PORT` itself passed in the VM's bring-up |
| Driver facts on Diagnostics and in the report | Unit tests, with an in-memory driver. Not yet seen in the app with a real driver |
| Notification of arrival and removal | Unit tests; registering and unregistering on a real PC. Not yet run with a real unplug or driver change |

## Once driver signing is available

1. **Signing.** On Windows 10 1607 and later with Secure Boot, Windows loads
   only kernel drivers that Microsoft signed. An Authenticode signature on
   its own is not enough, whoever issues the certificate. The package needs
   attestation signing through the Microsoft Hardware Dev Center (Partner
   Center Hardware Dashboard, which requires an EV certificate to register)
   or WHQL.
2. **Build.** Done: the driver builds with the WDK (`cargo wdk build`, see
   the driver's README, "Building"), and CI builds the unsigned package for
   x64 and ARM64. The remaining open points need hardware.
3. **Hardware bring-up** on a separate test PC with Driver Verifier and a
   kernel debugger: follow "First hardware bring-up" in
   [drivers/bluecaster-usb/README.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/develop-v3.x/drivers/bluecaster-usb/README.md).
4. **Release pipeline.** The packaging is ready and waits for a signed
   package. `build-release.ps1 -DriverPackageDir <folder>` takes the package
   that the Hardware Dev Center returned for that architecture, checks it
   offline, and puts it into a `driver` folder beside `bluecaster-driver.exe`
   in the installer and the portable zip. See
   [installer/README.md](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/develop-v3.x/installer/README.md#bluecaster-driver-signed-package).
   Without the parameter, a release has no `driver` folder.
   Service setup copies the `driver` folder into the service folder
   (`SERVICE_DIRS`), because in service mode the agent runs the helper from
   the service folder. Uninstalling removes both copies. Submitting the
   package for signing is still a manual step. For the test VM,
   `package-dev.ps1` in `drivers/bluecaster-usb` makes the same folder with a
   test-signed package.
5. **App.** Once the package ships, `error.driver_package_missing` stops
   appearing and the switch can bind adapters. Keep the switch in developer
   mode until the driver has run on physical PCs and on more adapters.

## Direction

The same pattern is intended for other parts: run the new way beside the
old one, keep the old one as the default, and switch once the new one has
proven itself. This is a direction, not a plan with dates.

1. **WinUSB to BlueCaster's own USB driver** (this note).
2. **The bundled virtual audio cables to BlueCaster's own virtual audio
   device.** A second driver on the same install and signing base, once
   signing exists. The cable works in the test VM. The design and the stages are in
   the [virtual audio device note](virtual-audio-driver-dev.md).
3. **BTstack to BlueCaster's own Rust stack.** The Rust stack (`bt-stack-host`)
   exists and uses the same transports, chip loaders (`bt-chips`) and media
   queue (`media-queue`). It is the only stack outside Windows. On Windows,
   BTstack is still the default, and the environment variable
   `BLUECASTER_STACK=rust` selects the Rust stack for development. The
   [architecture page](architecture.md) describes the Rust stack.

   The Rust stack does not yet support firmware loading for the RTL8723A, RTL8723F,
   RTL8725A, RTL8821D, RTL8822E and RTL8851A. The Rust stack refuses these
   adapters (`NOT_SERVED` in `bt-chips/src/realtek_common/table.rs`). On Linux,
   BlueCaster can still use them through the system's driver, which loads the
   firmware itself. The RTL8922D is refused too, because neither stack has a
   loader for it.

   [Share with Windows](shared-radio-dev.md#bluetooth-stacks) works with both
   stacks. With the Rust stack, sharing has only been tested in the emulator.

   Both stacks tune streams on Realtek controllers in the same way. To turn off
   a tuning for tests, set its environment variable to `0`:

   | Variable | Tuning |
   |---|---|
   | `BLUECASTER_QUIET_SCAN` | Page scan is off while a busy stream plays, so no other device can connect |
   | `BLUECASTER_SHORT_POLL` | Every stream asks for a poll interval of 7.5 ms |
