# BlueCasterUsb: USB pass-through driver (KMDF)

> **Status: first audio over the driver in a VM.**
> The driver builds without warnings with WDK 10.0.26100 and the current
> windows-drivers-rs crates. The driver package passes stampinf, InfVerif
> and Inf2Cat. On 2026-12-20 the driver ran in a VMware test VM (Windows 11)
> on a full-speed adapter (TP-Link UB500, RTL8761BU), both with and without
> Driver Verifier. Steps 1 to 5 of the bring-up below passed, with no blue
> screen and no Verifier stop. The BlueCaster service then streamed LDAC to
> Sony headphones through the driver and opened an mSBC voice link (see
> [The app on the driver](#the-app-on-the-driver)). On 2026-12-21 the
> service downloaded the Realtek firmware through the driver, and six voice
> links closed under Driver Verifier with every pending transfer cancelled.
> The driver has not been tried on a high-speed adapter or a physical PC yet.
> The changes of 2026-12-24 (the `driver-logic` crate, protocol 1.2) build, but
> have not been loaded in the VM yet.

BlueCasterUsb is a Windows kernel-mode driver (KMDF, written in Rust with
Microsoft's [windows-drivers-rs](https://github.com/microsoft/windows-drivers-rs))
for one USB Bluetooth adapter. It gives the app the same USB access WinUSB
gives it today, and nothing more: control transfers, bulk and interrupt
pipes, alternate settings, pipe abort and reset, and isochronous streams. Every
HCI rule, chip quirk and stream policy stays in the app.

The contract between app and driver is the
[`driver-proto`](../../crates/transport/driver-proto/src/lib.rs) crate: device
interface GUID, version handshake, IOCTL codes, request layouts, completion
statuses, and the `check` functions every request passes before the driver
touches the device. This crate depends on it by path, so both sides always
build from the same definitions.

Everything the driver decides without calling Windows is in a second crate,
[`driver-logic`](../../crates/transport/driver-logic/src/lib.rs): status
mapping, descriptor parsing, pipe lookup, request admission, the layout of
isochronous transfers, slot bookkeeping and the power state. That crate has
no `unsafe` code, and its tests run without the WDK.

The crate is its own Cargo workspace. The app's workspace does not include
it, so building the app never needs the WDK.

## Before you load it: read this

> [!CAUTION]
> **A bug in a kernel driver crashes Windows (blue screen), and can corrupt
> data on the disk.** Load this driver **only on a separate test PC** that
> holds nothing you would miss, never on the PC you develop on. A VMware VM
> works too: [test-vm/README.md](test-vm/README.md) shows how to run one from the host.
>
> - Test-signing mode (`bcdedit /set testsigning on`) lowers the security of
>   the whole PC. Turn it on only on the test PC, and turn it off again when
>   you are done (`bcdedit /set testsigning off`).
> - Run Driver Verifier on the driver during every test session.
> - Attach a kernel debugger (KDNET) so a crash leaves a usable trace.
> - In the app, the driver link stays behind developer mode until it has
>   been tested on real adapters.

## Prerequisites

`setup-host.ps1` installs everything below except Visual Studio and Rust,
and skips what is already there. `.\setup-host.ps1 -Check` only reports.

- Windows 11 with Visual Studio 2022 (Desktop development with C++), the
  Windows SDK and the **matching WDK** (for example SDK and WDK 10.0.26100),
  or the Enterprise WDK (eWDK).
- Debugging Tools for Windows (a Windows SDK feature), for `kd.exe`: the
  test VM's crash dump analysis and live debugging need it.
- LLVM (libclang), as windows-drivers-rs needs it for bindgen, with
  `LIBCLANG_PATH` pointing at its `bin` folder. The windows-drivers-rs
  README names LLVM 17.0.6 (LLVM 18 breaks ARM64 bindings).
- The Rust toolchain from the repository's `rust-toolchain.toml`.
- `cargo-wdk` (`cargo install --locked cargo-wdk`), the windows-drivers-rs
  build tool. Keep the five `wdk*` crate versions in `Cargo.toml` on the same
  windows-drivers-rs release.

## Building

```powershell
cd drivers\bluecaster-usb
cargo wdk build --profile release --sign-mode off
```

The package lands in `target\release\bluecasterusb_package\`:
`bluecasterusb.sys`, `bluecasterusb.inf` (from the `.inx` via stampinf),
`bluecasterusb.cat` (Inf2Cat) and the PDB. Use the release build on the
test PC: the debug build has stack frames larger than 4 KB, and a kernel
stack is only 24 KB on x64.

`--sign-mode off` leaves the files unsigned. `test-vm\vm.ps1 sign` signs
them with the test VM's own certificate. Without that flag, cargo-wdk signs
them with its own self-signed test certificate.

stampinf writes the INF's `DriverVer`: today's date and, by default, the
time of day as the version. For a package that ships, use the crate version
from `Cargo.toml` with `.0` added, which is also the version the driver
reports in `GET_VERSION`:

```powershell
$env:STAMPINF_VERSION = "0.1.0.0"
cargo wdk build --profile release --sign-mode off
```

The app compares `DriverVer` with the installed driver, the date first, and
offers an update when the shipped package is newer. Ship the same package
again until the driver changes.

The `driver` workflow sets `STAMPINF_VERSION` this way for both drivers. In a
local build the version stays the time of day, so each rebuild counts as newer
in the test VM.

`cargo make` (the older flow, see `Makefile.toml`) builds the same package,
but it needs permission to create symbolic links (Developer Mode or an
elevated shell). With current Cargo, its scripts can also fail to link
(LNK1104) because their paths exceed 260 characters.

`Cargo.lock` names the versions of `driver-proto` and `driver-logic`, which are
the app's version. After a version bump, `cargo update driver-proto driver-logic`
brings both entries up to date. A build without `--locked` does the same.

### CI

The `driver` workflow (`.github/workflows/driver.yml`) builds the package for
x64 and ARM64 on every pull request that touches the driver, `driver-proto` or
`driver-logic`.
The workflow also runs clippy, checks the crates' licences and checks the INF
with InfVerif: `/u` (part of `cargo wdk build`), `/w` (Windows Driver rules) and
`/h` (what a signature from Microsoft requires). The unsigned packages are
attached to the run for 7 days.

The runner image has no WDK, so the workflow takes WDK 10.0.26100 from
Microsoft's NuGet packages. LLVM is 17.0.6, as in `setup-host.ps1`. Change the
versions in both places. ARM64 is compiled on x64 and has never run on a
device. The workflow also fails if `cargo fmt --all --check` finds a
difference.

### Tests

The driver crate itself has no unit tests: a test program would link the
kernel libraries, and those clash with the user-mode C runtime (LNK2005).
The logic that needs no kernel is in `driver-logic`, and the contract is in
`driver-proto`. Both belong to the app's workspace. Their tests need no WDK
and also run in CI:

```powershell
# from the repository root
cargo test -p driver-logic -p driver-proto
```

These tests do not cover the calls into WDF and the USB stack. Only a run on
an adapter does (see "First hardware bring-up").

## Signing

- **Test PC:** test signing as above. Copy the package, trust the test
  certificate on the test PC, then bind the driver to the adapter (see
  "Binding").
- **Release:** Windows 10 1607 and later with Secure Boot load only kernel
  drivers that Microsoft signed. A code-signing certificate on its own
  (Authenticode, also an open-source signing service's) is **not enough**.
  A release needs attestation signing through the Microsoft Partner Center
  Hardware Dashboard (an EV certificate is needed to register) or WHQL.
  Check this before planning a release around the driver.
- The driver should pass HVCI (memory integrity): it allocates only
  non-executable pool (`NonPagedPoolNx`) and has no writable code. Check
  with the WDK's HVCI tests before submitting.

## Binding

The INF matches no real device (`USB\BLUECASTER_USB_PASSTHROUGH`, plus
`ExcludeFromSelect = *`), so Windows never picks the driver on its own and
Device Manager does not offer it. The app's binder (elevated, as
`bluecaster-driver.exe` is today) installs it on the one adapter the user
chooses, the same way it installs `winusb.inf` now
(`crates/platform/win-sys/src/driver.rs`). The binding side and this
package agree on these, kept in `driver_proto` (`SERVICE_NAME`,
`INTERFACE_GUID`, `INF_NAME`):

- service `BlueCasterUsb`; device interface
  `{1F73149B-FB1B-4487-A8E0-65B7656E2507}`
- the package ships as `driver\bluecasterusb.inf` (with its `.sys` and
  `.cat`) beside `bluecaster-driver.exe`; the binder reports "driver
  package missing" when the file is absent
- the binder takes the class from the INF's `ClassGuid` and accepts any
  model section, so the placeholder ID below is all the INF needs
- after a restore it removes the package from the driver store once no
  device uses it
- `bluecaster-driver.exe update` installs a newer package on an adapter that
  is already on the driver, then removes the package it replaced (see
  "Updating an installed driver" in
  [docs/driver-method-dev.md](../../docs/driver-method-dev.md))

The steps:

1. Find the package's INF in the `driver` folder beside
   `bluecaster-driver.exe`. No separate staging is needed: Windows copies the
   package into the driver store as `oemNN.inf` when step 3 installs it.
2. Open the chosen device by instance ID, point its install parameters at
   that one INF (`DI_ENUMSINGLEINF` + `DriverPath`, plus
   `DI_FLAGSEX_ALLOWEXCLUDEDDRVS`), build the **class** driver list
   (`SPDIT_CLASSDRIVER`, class `USBDevice`, changing the device's class first
   where Windows needs that, exactly as for WinUSB) and select the
   "BlueCaster Bluetooth adapter" model.
3. `DiInstallDevice`. Then wait for the device interface
   `driver_proto::INTERFACE_GUID` to appear.
4. Restore works as it does for WinUSB: reinstall the recorded driver, or
   remove the device and re-enumerate the hub so Windows ranks its drivers
   again. The placeholder ID keeps our driver out of that ranking.

Why this approach:

| Approach | Trade-off |
|---|---|
| **Placeholder ID + per-device selection (chosen)** | Never binds by itself; works for any adapter without re-signing; same flow and restore as the WinUSB path already in use. Needs admin rights, as the WinUSB switch does. |
| Hardware IDs of known adapters in the INF | Windows could take an adapter away from Windows Bluetooth without the user asking; every new adapter needs a new signed package. |
| Generic compatible ID (`USB\Class_E0&SubClass_01&Prot_01`) | Matches every Bluetooth adapter, the laptop's built-in one too; ranking against Windows' `bth.inf` and Windows Update becomes the deciding factor. |
| INF generated per device | Breaks the catalog signature; a kernel driver cannot be installed that way. |

The driver itself binds to the **whole** USB device (not an `MI_xx`
function), as WinUSB does on these adapters.

## Design

### WDF objects

| Object | Holds |
|---|---|
| `WDFDEVICE` + `DeviceContext` | USB device object; spin lock; `ops` wait lock; passive queue; `gone` flag; power `generation`; `open` flag; start-time facts (`Info`: speed, device descriptor, configuration descriptors in device-owned `WDFMEMORY`); interface table (`Locked`: per interface its `WDFUSBINTERFACE`, number, current alt, pipes of the current setting, `changing` flag; the open file); in-flight transfer counters per interface; `GET_STATS` counters |
| `WDFFILEOBJECT` + `FileContext` | generation at open; behind the device lock: claimed-interface bitmap, `closed` flag, stream table (up to 8), last stream number |
| Stream (`WDFOBJECT` + `StreamContext`, parent = file) | interface index, `WDFUSBPIPE` and USBD pipe handle, pipe facts for `check`, packets / packet length / slot length, slot count, in-flight counter, the frame the next transfer should start in, per slot: preallocated isochronous URB (`WDFMEMORY`, child of the stream) and a busy flag |
| `WDFREQUEST` + `RequestContext` | kind, device, interface index, URB, stream and slot, partial MDL and results address (isochronous IN), lengths, send time and timeout |
| Default queue | parallel, not power managed |
| Passive queue | sequential, `WdfExecutionLevelPassive`, not power managed |
| I/O targets | the USB device's default target (control transfers) and each pipe's target |

Locks: one spin lock for the interface table and all file state; the `ops`
wait lock (PASSIVE_LEVEL) serialises everything that stops I/O targets or
replaces pipe objects. Facts read at start are written once, before the
device interface is first enabled, and read-only afterwards.

### IOCTLs

Every request first passes `admit`: adapter present, handle opened in the
current power generation (else `DEVICE_NOT_CONNECTED`), handle not cleaned
up (else `CANCELLED`). Input lengths must equal the structure's
`Wire::SIZE`; reserved fields must be 0.

| IOCTL | Queue | Checks | Sends |
|---|---|---|---|
| `GET_VERSION` | default | no input; output ≥ 24 | nothing: `VersionInfo::current(<crate version>)` |
| `GET_DEVICE_INFO` | default | no input; output ≥ 24 | nothing: cached speed and device descriptor, and how many interfaces the driver has no room for |
| `GET_STATS` (protocol 1.2) | default | `check::stats`: no input; output ≥ 384 | nothing: `DriverStats`, the counters since device add; sets the longest completion back to 0 |
| `GET_CONFIG_DESCRIPTOR` | default | `ConfigRequest`; `check::config_buffer`; index read at start | nothing: cached descriptor, cut to the output |
| `GET_ALT_SETTING` | default | interface claimed | nothing: current alt from the table |
| `QUERY_PIPES` | default | interface claimed; setting exists; output ≥ n × 12 | nothing: parsed from the cached descriptor (any setting) |
| `CONTROL_IN` / `CONTROL_OUT` | default | `check::control` (direction, wLength = buffer, timeout, flags, forbidden requests) | `URB_FUNCTION_CONTROL_TRANSFER_EX` (timeout in the URB, a WDF timeout 1 s later as backstop) to the default target |
| `READ_PIPE` / `WRITE_PIPE` | default | `check::pipe_transfer`; pipe in a claimed interface's current setting; bulk or interrupt; direction; interface not changing (`DEVICE_BUSY`) | `URB_FUNCTION_BULK_OR_INTERRUPT_TRANSFER` on the app's MDL; WDF send timeout when `timeout_ms` > 0. A read with `PIPE_READ_TIME` (protocol 1.1) reads into a partial MDL of all but the last 8 bytes; the completion routine writes `KeQueryInterruptTimePrecise` there |
| `ISOCH_READ` / `ISOCH_WRITE` | default | stream is this handle's; `check::isoch_transfer`; direction; READ output = `isoch_read_len`, WRITE 1..=slot length; slot free (`DEVICE_BUSY`) | the slot's `URB_FUNCTION_ISOCH_TRANSFER`, ASAP |
| `CLAIM_INTERFACE` | passive | interface exists | nothing |
| `RELEASE_INTERFACE` | passive | claimed | ends its streams, stops and drains its pipes, back to alt 0, restarts. The interface is released even if this fails |
| `SET_ALT_SETTING` | passive | claimed; setting exists | ends its streams, stops and drains its pipes, `WdfUsbInterfaceSelectSetting`, new pipe table, restarts. If a pipe does not start, the request fails but the new setting stays; sending the request again retries |
| `ABORT_PIPE` | passive | any pipe of a claimed interface's current setting | `WdfUsbTargetPipeAbortSynchronously` (streams stay registered) |
| `RESET_PIPE` | passive | as above | `WdfUsbTargetPipeResetSynchronously` (host side + CLEAR_FEATURE(ENDPOINT_HALT)) |
| `ISOCH_REGISTER` | passive | isochronous pipe of a claimed interface's current setting; no other stream on it; ≤ 8 streams; `check::isoch_register` | nothing: allocates the stream and one URB per slot |
| `ISOCH_UNREGISTER` | passive | stream is this handle's | aborts the pipe, drains, deletes |
| `CYCLE_PORT` | passive (without `ops`) | no input | `WdfUsbTargetDeviceCyclePortSynchronously` |

The driver never forwards a URB or SETUP packet bytes it did not check, and
never trusts a length or offset from the app or the device: lengths come
from the I/O manager, results are clamped to the buffers.

### Counters

`driver_logic::stats` holds the counters `GET_STATS` returns. The completion
routines add to them with relaxed atomics, without a lock, just before they
complete the request. Each transfer costs a few atomic additions and two
clock reads. A request that the driver refused or could not send is not
counted. The counters belong to the device object: they survive a close and
a sleep, and start at 0 after a replug or `CYCLE_PORT`.

`isoch_gaps` compares each URB's `StartFrame` with the frame after the
stream's previous transfer. It has not been checked on hardware.

### Statuses

`driver_logic::status` maps every result to the contract's values: a stall
(`USBD_STATUS_STALL_PID` / `ENDPOINT_HALTED`) becomes `UNSUCCESSFUL`
(`ERROR_GEN_FAILURE`, as WinUSB); cancel becomes `CANCELLED` (or
`DEVICE_NOT_CONNECTED` once the adapter is gone, or `IO_TIMEOUT` when the
transfer's own timeout ran out); `USBD_STATUS_TIMEOUT` becomes
`IO_TIMEOUT`; device gone and stopped targets become `DEVICE_NOT_CONNECTED`;
a transfer refused by a pipe that a setting change is replacing becomes
`CANCELLED`; no memory in the USB stack becomes `INSUFFICIENT_RESOURCES`.
Bus errors, requests the USB stack did not take and statuses `usb.h` does
not list become `ADAPTER_HARDWARE_ERROR`. `status::outcome` names every
status a transfer can end with.

Isochronous IN results carry each packet's raw USBD status, as WinUSB's
packet descriptors do. A read that lost every packet succeeds like a read
that lost some, with every packet marked as failed (open point 10). A write
has no packet results, so a write that lost every packet fails with
`ADAPTER_HARDWARE_ERROR`.

### Isochronous streams

- Register preallocates a URB per slot (`WdfUsbTargetDeviceCreateIsochUrb`,
  which needs the USBD client contract 602 the USB device is created with).
- READ uses the app's output buffer in place: a partial MDL
  (`IoBuildPartialMdl`) for the data part goes into the URB; at completion
  the packet results are written into the head (offset `i × packet_len`,
  length clamped to `packet_len`).
- WRITE cuts the data into packets of the pipe's bytes per interval
  (`check::isoch_out_packets`); on high speed the zero-length padding
  packets to whole frames all start at the end of the data.
- Start frame: always `USBD_START_ISO_TRANSFER_ASAP`. The stack tracks the
  next frame of the stream, and each transfer continues from it. Packets of
  a late transfer are not sent. After 1024 idle frames, the
  next transfer starts as soon as possible again. An explicit start frame
  was not chosen because the lead each host controller needs is
  undocumented, and a frame out of range fails the whole transfer (see
  `isoch.rs`).
- Each sent transfer holds WDF references on the stream object and its
  slot's URB memory, so a late completion never touches freed memory.
- A setting change or release on the interface, unregister, cleanup and D0
  exit end the streams.

### Cleanup paths

| Event | What happens |
|---|---|
| App cancels (CancelIoEx) | WDF cancels the sent request through the I/O target; completion maps the status |
| `EvtFileCleanup` (handle closed) | under `ops`: handle marked closed (queued requests get `CANCELLED`), streams ended (abort, drain, delete), each claimed interface stopped, drained, put back on alt 0 and restarted. Alt 0 on close differs from WinUSB: an isochronous setting reserves bus bandwidth, and the next session starts from a known state |
| `EvtFileClose` | open flag cleared, the next open may come |
| `EvtDeviceSurpriseRemoval` | `gone` set: new requests fail with `DEVICE_NOT_CONNECTED` |
| `EvtDeviceD0Exit` | `gone` set; under `ops` (bounded wait of 10 s) every pipe target and the default target are purged (`WdfIoTargetPurgeIoAndWait`) and drained; the open handle's streams are deleted. If `ops` stays busy, only the default target is purged |
| `EvtDeviceD0Entry` | generation +1 (a handle from before is dead and has to be reopened), targets restarted (a target that fails to start fails D0 entry), `gone` cleared |
| `EvtDeviceReleaseHardware` | interface table emptied; WDF deletes interface and pipe objects. The USB device object and start-time facts stay for the next start |

All queues are not power managed, so a request while the adapter is away
fails at once instead of waiting.

## Open points

The first bring-up (VM, full-speed adapter) settled some of these points. The
rest need a high-speed adapter, a physical PC or the app.

1. **Who may open the device: decided.** The INF sets the device's security
   to `D:P(A;;GA;;;SY)(A;;GA;;;BA)` with `FILE_DEVICE_SECURE_OPEN`, so only
   SYSTEM and Administrators can open the device. The app's service runs as
   SYSTEM and opens it. A core that runs as an ordinary user process cannot
   use the driver method. Checked in the VM: SYSTEM and an elevated
   administrator can open the device. A token whose Administrators group is
   deny-only, as in a non-elevated process, gets access denied. Windows
   applies the INF's security at install time, so changing the security
   means installing the package again.
2. **`ISOCH_CONTINUE`**: WinUSB fails a continued transfer that cannot
   follow on from the previous one. With the ASAP flag, the USB stack sends
   the packets that are still on time and drops the late ones. In the VM, a
   stream with gaps between rounds got a few IN packets with
   `USBD_STATUS_BAD_START_FRAME` (0xC0000A00), but every transfer succeeded.
   A real mSBC voice link on the full-speed adapter ran for 38 s with no
   failed isochronous packet. Still to check: a high-speed adapter.
3. **High-speed isochronous OUT padding**: the zero-length packets that pad
   a write to whole frames have `Offset` equal to the transfer length.
   Microsoft's docs do not say whether the stack accepts that. Check on a
   high-speed adapter.
4. **`WdfIoTargetPurge(IoAndWait)`** waits for sent requests; the drain
   loops (at most 10 s, by elapsed time) are a safety net. Check that they
   never wait.
5. **A failed `WdfUsbInterfaceSelectSetting`**: the driver then re-reads the
   interface's pipes from WDF instead of keeping the old handles.
   Check that a refused setting leaves the interface usable.
6. **`CONTROL_RAW`** with reserved type or recipient bits: whether the USB
   stack sends such SETUP packets unchanged.
7. **`RESET_PIPE`** is sent without an abort first. Settled for bulk IN in
   the VM: the USB stack accepts the reset while a read is pending and
   cancels that read (`CANCELLED`).
8. **D0 exit** while an operation holds `ops` for more than 10 s purges
   only the default target and leaves the pipes to that operation. The
   pipes' transfers end when the adapter powers down. To check this, put
   the PC to sleep during a setting change. In the VM, sleep (S1) suspends
   the whole VM, and the adapter comes back as a new device on resume. The
   open handle's transfers then ended with `DEVICE_NOT_CONNECTED` and a new
   open worked, but that run did not test D0 exit on its own. Check D0 exit
   on a physical PC.
9. **Interfaces**: at most 16, claims by table index below 32; at most 4
   configurations are read at start. Bluetooth adapters have 2 to 4
   interfaces. If an adapter has more than 16, `GET_DEVICE_INFO` reports how
   many were left out (`interfaces_left_out`), and the app logs a warning.
10. **Isochronous reads that lose every packet: changed, not yet seen on
    hardware.** On 2026-12-21, with Driver Verifier on, six real voice links
    ran in the VM. In 4 of them, 1 to 5 reads failed with Win32 57 in some
    10 s windows. Writes never failed. The driver gave 57 for any USBD
    status it did not know, so the log does not show which status it was.
    - **Most likely cause.** Microsoft's documentation of
      `_URB_ISOCH_TRANSFER` says the USB stack reports success unless every
      packet failed or the request was malformed. If every packet failed,
      the URB ends with `USBD_STATUS_ISOCH_REQUEST_FAILED`, or with
      `USBD_STATUS_ISO_NOT_ACCESSED_LATE` when all of them were too late.
    - **The change.** Such a read now succeeds, and every packet carries its
      failure status. The app already handles a read with some failed
      packets this way. Cancelled reads, a removed adapter and requests the
      USB stack did not take still fail.
    - **Still to check.** This follows the documentation, not a captured
      status. `driver_bringup sco` now reads after pauses, which should make
      every packet late, and prints each packet status. Also run voice
      links and look for "every packet failed" in the log. If reads still
      fail with 57, the cause is another one.
    - **WinUSB.** Its documentation does not say how `WinUsb_ReadIsochPipe`
      reports a read that lost every packet. The app handles both an error
      and a success with failed packets.

    In the first bring-up, an isochronous write ended by a setting change or
    a close sometimes completed with 57 too. The app has not seen this: when
    the six voice links closed, all 47 pending reads and all 28 pending
    writes ended with `CANCELLED` (Win32 995).
11. **`CYCLE_PORT`** returns as soon as the hub has the request, and the
    removal follows later. In the VM, the old handle failed with
    `DEVICE_NOT_CONNECTED` 20 to 240 ms later. Transfers pending at the
    cycle ended with `CANCELLED`, not `DEVICE_NOT_CONNECTED`. A caller has
    to wait for the device to disappear and come back before opening it
    again. The app now does this to recover an adapter that hangs (see
    "Replug recovery" in the
    [developer note](../../docs/driver-method-dev.md#replug-recovery)). The
    app's side has unit tests only and has not run on the driver. In the VM,
    a Realtek adapter kept its firmware through `CYCLE_PORT`, so the reset
    may not help an adapter that needs to lose power.
12. **Unplugging** with transfers pending has not been deliberately
    tested. VMware cannot disconnect a USB device that the VM connected on
    its own, and disabling the device with a handle open only asks for a
    restart. `CYCLE_PORT` covered the surprise-removal path instead. On
    2026-12-21, with Driver Verifier on, the host lost the adapter's hub
    while the service held the adapter open (see "Adapter lost with Driver
    Verifier" under [Headphones](#headphones)). No voice link was up at the
    time. When the adapter came back, the core
    found it only at its next 5-minute check, 79 s after Windows had
    registered it. Since then the core asks Windows to notify it when an
    adapter arrives or leaves, on both the driver and WinUSB
    (`CM_Register_Notification`). It checks the adapters about 0.3 s after
    the last notification. The 5-minute check stays as a fallback. The
    notifications have been tested with unit tests only, not with a real
    unplug.

## First hardware bring-up

Run these steps on the test PC, with Driver Verifier (standard settings
plus I/O verification) and a kernel debugger attached. `driver_bringup.exe` runs
steps 1 to 5 (see [test-vm/README.md](test-vm/README.md), "Bring-up
checks"). Steps 1 to 5 passed in the VM on 2026-12-20; step 6 is still to
do.

1. Bind to a full-speed adapter (RTL8761B class). Open, `GET_VERSION`,
   `GET_DEVICE_INFO`, `GET_CONFIG_DESCRIPTOR`.
2. Claim interface 0, HCI Reset over `CONTROL_OUT`, event over `READ_PIPE`
   on the interrupt IN pipe, ACL over bulk.
3. Close with transfers pending, reopen. Unplug with transfers pending.
4. SCO: interface 1, set alt, register streams, read and write, change alt
   while streaming, unregister.
5. Sleep and resume with the handle open; `CYCLE_PORT`.
6. A high-speed adapter (MediaTek MT79xx: interface 2 interrupt pipes for
   LE Audio ISO data) and a SuperSpeed port.

## The app on the driver

On 2026-12-20 the real BlueCaster service ran on the driver in the test VM,
with and without Driver Verifier. Nobody was signed in to the VM. The steps
were:

1. Install the service from the deployed app folder (`AppFiles`, with
   `bluecaster-core.exe` and `bluecaster-driver.exe`) with
   `bluecaster-core.exe --service-setup install`.
2. Turn on developer mode (`settings.set`) and the BlueCaster driver switch
   (`adapter.own_driver_enable` with `risk_understood`). Each request went
   to the service through the helper
   `"C:\Program Files\BlueCaster Service\bluecaster-core.exe" --request <JSON>`,
   run in the elevated SSH session.
3. Bind the adapter with `bluecaster-driver.exe assign` from the test
   folder. The service's own `adapter.assign` needs a session agent, so it
   fails while nobody is signed in (`no session agent is connected`).
4. Make the service start its stack while idle: setup done,
   reconnecting on, and one saved profile. Idle listening does not page any device.

Results:

- The service opened the adapter through the driver and initialized it:
  HCI Reset, Realtek setup, local version, address read, `HCI ready` after
  180 to 510 ms.
- **Firmware download.** On 2026-12-20 the chip kept its firmware from
  the vendor driver through a `CYCLE_PORT` and through a restart of the
  VM, so the service logged "firmware already running" each time. On
  2026-12-21 the adapter lost power and was plugged in again. The service
  then downloaded the Realtek patch (29,124 bytes from the vendor's driver
  package) through the driver in 0.45 s, with Driver Verifier on. The LMP
  subversion changed from 0x8761 to 0xC761, and `HCI ready` came 1.23 s
  after the open.
- A service stop, a service restart, a Windows shutdown and
  `adapter.restart` each closed the adapter cleanly (HCI Reset on close in
  about 10 ms) and opened it again.
- A core run as an ordinary user (`runas /trustlevel:0x20000`) reported
  `error.own_driver_needs_service`, not "in use", while the service held
  the adapter.

### Headphones

Later that day the service connected to Sony headphones through the driver.
The headphones were already paired with the same adapter on the host PC.
Their link key, their entry in `devices.txt` and one profile were copied
into the service's data folder, so the test used the existing pairing and
did not pair again. Results:

- **Connection.** The stored key worked, and the link was encrypted. Connecting took about 1.1 s.
- **LDAC at 990 kbps.** The test tone (`stream.start_custom`, source
  `tone`) streamed at 96 kHz and 24 bits. The tone was audible in the headphones. System audio
  (the profile, loopback capture through the session agent) streamed at
  48 kHz. Over 60 s, each 10 s window sent about 1,876 ACL packets
  (1.28 MB). USB errors stayed at 0, and the controller never held more
  than its 6 ACL buffers. The encoder kept up in real
  time with no errors, and its queue never held more than 11 packets.
- **Stop and start.** In three stop and start cycles, the link closed and
  reconnected in about 5 s each time.
- **mSBC voice link.** The microphone test (`mic_test.record`) suspended
  A2DP and opened an eSCO link with mSBC on interface 1. The link ran for
  38 s. Each 10 s window carried about 3,334 isochronous packets in each
  direction, with no USB error and no failed isochronous packet. When the SCO
  thread stopped, every transfer had returned, and A2DP resumed at LDAC
  990 kbps. About 1.5% of the received packets had over-the-air errors.
- **Service stop while streaming.** The service stopped in about 0.5 s
  and closed the stream and the adapter cleanly. When the service started
  again, the stream reconnected.
- **Driver Verifier.** With Driver Verifier on, the tone streamed for 60 s
  with the same counters, and a stop and start cycle and a service stop
  while streaming both worked. There was no Verifier stop and no crash dump.
- **Voice link with Driver Verifier.** On 2026-12-21, with a user signed
  in, the profile streamed system audio at LDAC 990 kbps and the
  microphone test opened the mSBC voice link four times. Two links ran for
  33 s and 38 s and then ended normally. A2DP resumed at LDAC 990 kbps
  about 0.1 s after each link closed. In two more runs, `stream.stop` ended
  the stream while the voice link was up. Each 10 s window carried 3,123 to
  3,335 SCO packets in and 3,328 to 3,335 out. Writes never failed. One
  window had 5 failed reads, and two windows had one failed isochronous
  packet. Each time the SCO thread stopped, every transfer had returned.
  The core logged no Win32 57, but at that time it did not log errors
  from transfers that ended at a stop (see open point 10). There was no
  Verifier stop and no crash dump.
- **Adapter lost with Driver Verifier.** Later that day the adapter
  dropped off the host's USB bus together with other devices on the same
  hub, while the service held the adapter open. VMware's log shows the
  host losing the hub, so the driver did not cause the drop. The event and
  ACL reads failed with Win32 57 and then `DEVICE_NOT_CONNECTED` (1167).
  The driver unloaded with no Verifier stop and no crash dump. This is the
  closest test of an unplug so far.
- **Back after the replug.** The service reopened the adapter
  automatically at its next 5-minute check and downloaded the firmware.
  The headphones then connected and streamed LDAC at 990 kbps.
- **Voice links closed with logging.** Later on 2026-12-21, still with
  Driver Verifier on, six voice links ran for 20 s to 36 s. Four ended by
  `stream.stop` and two by ending the microphone test. After each
  microphone test, A2DP resumed at LDAC 990 kbps within 2 s. Every
  pending transfer ended with `CANCELLED` (see open point 10). There was
  no Verifier stop and no crash dump.
- **Restore through the service.** With a user signed in and the
  elevation prompt confirmed, `adapter.restore_driver` put the adapter
  back on the vendor's driver. A prompt that nobody confirms ends after
  about 2 minutes with `error.uac_cancelled`. The adapter then went back
  onto BlueCasterUsb with `bluecaster-driver.exe assign`, and the service
  streamed LDAC 990 kbps again.
- **Service stop during a voice link.** With Driver Verifier on, the
  service stopped in 527 ms while a voice link was up. The 13 pending
  isochronous transfers ended with `CANCELLED`, and the service
  reconnected and streamed 9 s after the next start.
- **Binding through the service.** With the adapter on the vendor's
  driver and the elevation prompt confirmed, `adapter.assign` bound the
  adapter to BlueCasterUsb in 7 s. The service opened the adapter 5 s
  later and streamed LDAC 990 kbps. While the driver changed, one open
  attempt of the idle service failed, and the next one succeeded.

Two app bugs turned up and were fixed:

- The test tone opened in the session agent, so a service with nobody
  signed in could not play it. Generated sources now always open in the
  core (`opens_here` in `audio-capture`).
- The microphone test failed when the running stack had no voice. The test
  gave up before the stream started again on a stack with voice, and that
  stack then came up without voice too. The voice link now waits for the
  new stack (`waits_for_voice_stack` in the core's `voice.rs`). This bug
  does not depend on the driver.
