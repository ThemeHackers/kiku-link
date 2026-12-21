# BlueCasterUsb: USB pass-through driver (KMDF)

> **Status: never compiled.** This driver was written without the Windows
> Driver Kit (WDK) and has never been built, loaded or run. Every call whose
> exact windows-drivers-rs spelling could not be checked is marked
> `// UNVERIFIED:` in the source. Treat the first build as a port, not a
> rebuild.

BlueCasterUsb is a Windows kernel-mode driver (KMDF, written in Rust with
Microsoft's [windows-drivers-rs](https://github.com/microsoft/windows-drivers-rs))
for one USB Bluetooth adapter. It gives the app the same USB access WinUSB
gives it today, and nothing more: control transfers, bulk and interrupt
pipes, alternate settings, pipe abort and reset, and isochronous streams. Every
HCI rule, chip quirk and stream policy stays in the app.

The contract between app and driver is the
[`driver-proto`](../../app/src/crates/driver-proto/src/lib.rs) crate: device
interface GUID, version handshake, IOCTL codes, request layouts, completion
statuses, and the `check` functions every request passes before the driver
touches the device. This crate depends on it by path, so both sides always
build from the same definitions.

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
- `cargo-make` (the windows-drivers-rs samples' flow) or `cargo-wdk` (the
  newer flow). Use whichever the windows-drivers-rs version in `Cargo.toml`
  documents, and align the five `wdk*` crate versions with that sample.

## Building

```powershell
cd drivers\bluecaster-usb
cargo make            # or: cargo wdk build
```

The package lands in `target\<profile>\bluecasterusb_package\`:
`bluecasterusb.sys`, `bluecasterusb.inf` (from the `.inx` via stampinf),
`bluecasterusb.cat` and the PDB. The cargo-make flow also test-signs the
package with the WDK test certificate.

### Tests

`status.rs` and `descriptors.rs` are pure and have unit tests, but `build.rs`
needs the WDK even for `cargo test`, so they run only where the driver
builds. The contract's own tests run anywhere:
`cargo test -p driver-proto` from the repository root.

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
(`app/src/crates/win-sys/src/driver.rs`). The binding side and this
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

The steps:

1. Stage the package once: `DiInstallDriverW` (what `pnputil /add-driver`
   does). Windows copies it into the driver store as `oemNN.inf`;
   `SetupGetInfDriverStoreLocationW` gives its path.
2. Open the chosen device by instance ID, point its install parameters at
   that one INF (`DI_ENUMSINGLEINF` + `DriverPath`, plus
   `DI_FLAGSEX_ALLOWEXCLUDEDDRVS`), build the **class** driver list
   (`SPDIT_CLASSDRIVER`, class `USBDevice`, changing the device's class first
   where Windows needs that, exactly as for WinUSB) and select the
   "BlueCaster USB Bluetooth adapter" model.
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
| `WDFDEVICE` + `DeviceContext` | USB device object; spin lock; `ops` wait lock; passive queue; `gone` flag; power `generation`; `open` flag; start-time facts (`Info`: speed, device descriptor, configuration descriptors in device-owned `WDFMEMORY`); interface table (`Locked`: per interface its `WDFUSBINTERFACE`, number, current alt, pipes of the current setting, `changing` flag; the open file); in-flight transfer counters per interface |
| `WDFFILEOBJECT` + `FileContext` | generation at open; behind the device lock: claimed-interface bitmap, `closed` flag, stream table (up to 8), last stream number |
| Stream (`WDFOBJECT` + `StreamContext`, parent = file) | interface index, `WDFUSBPIPE` and USBD pipe handle, pipe facts for `check`, packets / packet length / slot length, slot count, in-flight counter, per slot: preallocated isochronous URB (`WDFMEMORY`, child of the stream) and a busy flag |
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
| `GET_DEVICE_INFO` | default | no input; output ≥ 24 | nothing: cached speed and device descriptor |
| `GET_CONFIG_DESCRIPTOR` | default | `ConfigRequest`; `check::config_buffer`; index read at start | nothing: cached descriptor, cut to the output |
| `GET_ALT_SETTING` | default | interface claimed | nothing: current alt from the table |
| `QUERY_PIPES` | default | interface claimed; setting exists; output ≥ n × 12 | nothing: parsed from the cached descriptor (any setting) |
| `CONTROL_IN` / `CONTROL_OUT` | default | `check::control` (direction, wLength = buffer, timeout, flags, forbidden requests) | `URB_FUNCTION_CONTROL_TRANSFER_EX` (timeout in the URB, a WDF timeout 1 s later as backstop) to the default target |
| `READ_PIPE` / `WRITE_PIPE` | default | `check::pipe_transfer`; pipe in a claimed interface's current setting; bulk or interrupt; direction; interface not changing (`DEVICE_BUSY`) | `URB_FUNCTION_BULK_OR_INTERRUPT_TRANSFER` on the app's MDL; WDF send timeout when `timeout_ms` > 0 |
| `ISOCH_READ` / `ISOCH_WRITE` | default | stream is this handle's; `check::isoch_transfer`; direction; READ output = `isoch_read_len`, WRITE 1..=slot length; slot free (`DEVICE_BUSY`) | the slot's `URB_FUNCTION_ISOCH_TRANSFER`, ASAP |
| `CLAIM_INTERFACE` | passive | interface exists | nothing |
| `RELEASE_INTERFACE` | passive | claimed | ends its streams, stops and drains its pipes, back to alt 0, restarts |
| `SET_ALT_SETTING` | passive | claimed; setting exists | ends its streams, stops and drains its pipes, `WdfUsbInterfaceSelectSetting`, new pipe table, restarts |
| `ABORT_PIPE` | passive | any pipe of a claimed interface's current setting | `WdfUsbTargetPipeAbortSynchronously` (streams stay registered) |
| `RESET_PIPE` | passive | as above | `WdfUsbTargetPipeResetSynchronously` (host side + CLEAR_FEATURE(ENDPOINT_HALT)) |
| `ISOCH_REGISTER` | passive | isochronous pipe of a claimed interface's current setting; no other stream on it; ≤ 8 streams; `check::isoch_register` | nothing: allocates the stream and one URB per slot |
| `ISOCH_UNREGISTER` | passive | stream is this handle's | aborts the pipe, drains, deletes |
| `CYCLE_PORT` | passive (without `ops`) | no input | `WdfUsbTargetDeviceCyclePortSynchronously` |

The driver never forwards a URB or SETUP packet bytes it did not check, and
never trusts a length or offset from the app or the device: lengths come
from the I/O manager, results are clamped to the buffers.

### Statuses

`status.rs` maps every result to the contract's values: a stall
(`USBD_STATUS_STALL_PID` / `ENDPOINT_HALTED`) becomes `UNSUCCESSFUL`
(`ERROR_GEN_FAILURE`, as WinUSB); cancel becomes `CANCELLED` (or
`DEVICE_NOT_CONNECTED` once the adapter is gone, or `IO_TIMEOUT` when the
transfer's own timeout ran out); `USBD_STATUS_TIMEOUT` becomes
`IO_TIMEOUT`; device gone and stopped targets become `DEVICE_NOT_CONNECTED`;
anything else is `ADAPTER_HARDWARE_ERROR`. Isochronous IN results carry each
packet's raw USBD status, as WinUSB's packet descriptors do.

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
- Start frame: always `USBD_START_ISO_TRANSFER_ASAP`. With transfers pending
  the stack continues the stream; with none it starts at the next possible
  frame. An explicit start frame was not chosen because the lead each host
  controller needs is undocumented and a near frame fails the transfer
  (see `isoch.rs`).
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
| `EvtDeviceD0Exit` | `gone` set; under `ops` (bounded wait of 10 s) every pipe target and the default target are stopped with `WdfIoTargetCancelSentIo` and drained; the open handle's streams are deleted |
| `EvtDeviceD0Entry` | generation +1 (a handle from before is dead and has to be reopened), targets restarted, `gone` cleared |
| `EvtDeviceReleaseHardware` | interface table emptied; WDF deletes interface and pipe objects. The USB device object and start-time facts stay for the next start |

All queues are not power managed, so a request while the adapter is away
fails at once instead of waiting.

## Open points

These need the WDK or hardware to settle:

1. **Every `UNVERIFIED:` in the source**: crate versions and the `usb`
   feature of wdk-sys; bindgen names of WDF unions (`Settings.Parallel`,
   `Types.MultiInterface`, `Types.Interface`, `WDF_MEMORY_DESCRIPTOR.u`,
   `WDF_USB_CONTROL_SETUP_PACKET.Generic`); URB structure field names;
   `GET_ISO_URB_SIZE`; the GUID static
   `GUID_USB_CAPABILITY_DEVICE_CONNECTION_SUPER_SPEED_COMPATIBLE`;
   `KeQueryInterruptTime`; `WdfObjectReferenceActual`; the context-info
   static that points at itself; `USBD_STATUS_*` values.
2. **`ISOCH_CONTINUE`**: WinUSB fails a continued transfer that cannot
   follow the previous one; with the ASAP flag the USB stack schedules it
   anyway. Check SCO audio on a full-speed and a high-speed adapter.
3. **`WdfIoTargetStop(CancelSentIo)`** is expected to wait for sent requests;
   the drain loops are a safety net. Check that they never wait.
4. **A failed `WdfUsbInterfaceSelectSetting`** is assumed to keep the old
   pipe objects.
5. **`CONTROL_RAW`** with reserved type or recipient bits: whether the USB
   stack sends such SETUP packets unchanged.
6. **`RESET_PIPE`** is sent without aborting first; check whether the USB
   stack refuses it with transfers pending.
7. **D0 exit** stops the pipes without `ops` if an operation holds it for
   more than 10 s; that path races a setting change.
8. **Interfaces**: at most 16, claims by table index below 32; at most 4
   configurations are read at start.

## First hardware bring-up

On the test PC, with Driver Verifier (standard settings plus I/O
verification) and a kernel debugger attached:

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
