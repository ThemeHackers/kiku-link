---
title: Chip bring-up and probing (developer note)
layout: default
nav_exclude: true
english_only: true
---

# Chip bring-up and probing - developer note

{: .note }
**Status: the foundation is done (items 1 to 4 below), and the loaders in
`bt-chips` use it.** Several of them have not run on hardware yet. The
procedure for a new chip is in [Adding Chip Support](chip-support).

BlueCaster drives the adapter directly, so every chip family that needs a firmware
download needs its own loader.

| Loader | Chips | Run on real adapters |
|:--|:--|:--|
| `intel.rs` | Intel | Yes |
| `mediatek.rs` | MediaTek MT79xx | MT7925 (#86), MT7921 (PR #432), MT7922 (#674, #983). Not confirmed: MT7927 (#692), MT7920, MT7902 |
| `mediatek/mt7663.rs` | MediaTek MT7663 | No |
| `qualcomm.rs` | Qualcomm QCA61x4, QCA9377, WCN6855, WCN785x | WCN785x (FastConnect 7800, #979). Not confirmed: the others |
| `atheros.rs` | Qualcomm Atheros AR30xx | No |
| `broadcom.rs` | Broadcom PatchRAM | The adapters work on their ROM firmware. The patch download has not run on hardware |
| `realtek_btnic.rs` | Realtek RTL8922A, RTL8852BD, RTL8852BT | RTL8922A (#662, #686). Not confirmed: RTL8852BD (#374), RTL8852BT |
| `realtek_common.rs` | The other Realtek chips, on BlueCaster's own Rust stack (Linux, macOS) | No |

On Windows, BTstack loads the other Realtek chips. The chips that still have no
loader are listed in [Adding Chip Support](chip-support).

Anyone who wants to add a loader needs to see what the chip says, and the
maintainers do not have every chip. So BlueCaster provides the tools:

1. a **common loader interface**, so a new vendor is a state machine plus
   tests, not changes across the stack (#282);
2. a **chip probe** that any adapter on WinUSB can run; the probe only reads, and
   records everything it sends and receives (#287);
3. **USB control transfers** for loaders, the USB descriptors in the probe,
   and a **sample loader** with tests to start from (#292);
4. developer-mode **tools**: a report button after the probe, **chip
   scripts** (a console and step files), and a loader's **progress** on the
   Adapters screen.

## What it builds on

| Piece | Where | Used for |
|:--|:--|:--|
| Raw mode: packets go to the app before `hci_init` | `Stack::raw_begin` / `raw_send` / `raw_end` (`btstack-sys`) | probe and loaders |
| Raw packets in the HCI capture | `log_packet` in `btstack-sys/src/callbacks.rs` | probe and loader traffic in `.pklg` |
| Flight recorder and diagnostic bundle | `bt-hci/src/capture.rs`, `app/src/core/src/bundle.rs` | carry the probe reports |
| Bootloader mode (events on bulk IN, no HCI Reset on close) | `hci-transport/src/usb.rs` | `Action::Bootloader` |
| Vendor detection | `bt-chips/src/chips.rs` (`ChipVendor`) | picks the loader |

## 1. Common loader interface

A new loader implements one trait, `ChipLoader`. The runner does all I/O.
The trait and the loaders are in `bt-chips`, which has no Bluetooth stack in it. The runner is in `bt-host`. BlueCaster's own
Rust stack has a runner of its own (`bt-stack/src/loader.rs`).

```mermaid
sequenceDiagram
    participant A as Adapter
    participant R as Runner (bt-host)
    participant L as ChipLoader
    R->>L: start()
    L-->>R: actions
    loop Until Action::Done
        alt The controller sends an event
            A-->>R: HCI event
            R->>L: on_event()
        else The action was UsbControl
            R->>A: control transfer
            R->>L: on_control(), before the next action
        else The loader's timer fires
            R->>L: on_timeout()
        end
        L-->>R: actions
        R->>A: commands
    end
```

| Piece | Where | What it does |
|:--|:--|:--|
| `Action`, `Outcome`, `LoadError`, `ChipLoader` trait (`vendor`, `start`, `on_event`, `on_control`, `on_timeout`, `missing_file_hint`, `missing_files`, `take_report`, `step`, `progress`) | `bt-chips/src/bringup.rs` | the interface |
| `HostApp::start_loader` / `run_loader` | `bt-host/src/app.rs` | carry out the actions for any loader |
| the loaders in the table above | `bt-chips/src/` | implement the trait |
| `hci_command` / `parse_event` | `bringup.rs` | helpers |
| simulated controller | `bringup/sim.rs` | runs a loader with the runner's rules (the timer, `UsbControl` before the next action), so loader tests need no driver of their own |
| sample loader | `bringup/sample.rs` | a complete loader for a made-up chip, with tests against a simulated controller; compiled only for tests |

### USB control transfers

- `Action::UsbControl` is the only action with an immediate result. The runner
  performs the transfer (`HciBackend::control`, on the USB transport only; H4
  refuses it) and passes the result to `on_control` before the next action.
- Control transfers are not HCI packets. `Stack::raw_control` writes each
  transfer and its result to the HCI capture as a log line, which keeps the
  whole sequence in order there.

### Which chips count as supported

Support is decided per chip:

- `chips::LOADER_CHIPS` lists the MediaTek and Qualcomm chips that have a loader,
  by VID:PID. `chips::QUALCOMM_AR30XX` lists the AR30xx adapters. OEM vendor IDs
  such as 0x13D3 (AzureWave) and 0x0489 (Foxconn) appear on modules of several
  makers, so the vendor ID alone does not name the chip.
- A Realtek chip in `REALTEK_OTHER_CHIPS` is supported only if it has built-in firmware.
- `chip_supported` / `chip_support_tag` control:
  - the name tag
  - the adapter note (and with it WinUSB on the Adapters screen)
  - the unsupported-adapter warning

## 2. Chip probe

`bt-chips/src/probe.rs` is a `ChipLoader` that never writes to the chip.

- The probe runs in place of HCI init, on both stacks: BTstack
  (`BtHost::run_tool`) and BlueCaster's own (`bt_stack::run_tool`). The shared
  code is in `bt-chips/src/tool.rs`.
- It runs on any adapter BlueCaster can open, including vendors marked
  unsupported. On Windows, the adapter needs WinUSB. On Linux, the probe takes
  the USB device over from the system's driver while it runs.
- It also runs over TCP on the emulator's controller.
- It sends no HCI Reset, not even when the adapter is closed afterwards (the
  probe turns on bootloader mode), because a bootloader may not accept a reset.

### Steps

Each step is answered, times out (1 s) or fails; then the next step runs.

1. **HCI**: Read Local Version, Read BD_ADDR, Read Local Supported Commands /
   Features, Read Buffer Size, Read Local Name, LE Read Local Supported
   Features, LE Read Buffer Size. Events that answer no step (such as a
   bootloader's vendor events) are kept too.
2. **USB** (standard GET_DESCRIPTOR on the default pipe): the device descriptor,
   then the manufacturer and product strings it references.
3. **Stored descriptors**: the runner adds the descriptors the system keeps
   (`HciBackend::usb_descriptors`): one line per interface setting and the raw
   configuration descriptors.

The probe sends no vendor commands:

- Which vendor commands are harmless differs per chip.
- Whoever writes the chip's loader should work that out from captures (see the guide).
- A vendor's read steps belong in its loader.

### Output

- File: `logs\probe\probe-<time>.json`; the newest 10 are kept.
- Contents:
  - a decoded summary: company, HCI / LMP version, address, name, buffers, USB IDs and strings
  - every request in hex as sent and received (HCI: command and event; USB:
    SETUP packet and the bytes read)
- The diagnostic bundle includes the reports only together with the HCI
  captures, because the reports contain the adapter's address.

### How to run it

- **App**: in developer mode, turn on **Chip tools and unsupported adapters**
  under **Tools > Choose tools**. Then open Adapters and click **Read chip info**
  on an adapter with WinUSB. The same switch offers WinUSB for an unsupported adapter.
- **CLI**: `bluecaster-core --cli -u <adapter> --probe`
- **Emulator**: add `--hci-tcp` ([virtual adapters](virtual-controller-dev.md)).
  The `chip-probe` and `chip-script` cases of the `stack` suite do this.

## 3. Tools in developer mode

### Report button

After **Read chip info**, the adapter's card keeps the summary and opens a
prefilled `chip_report.yml` issue (`chip_report_url` in `crates/app/ui-model/src/links.rs`).

- The issue gets the summary, the version and the Windows build.
- The report itself goes into the issue as a JSON block (`ProbeResult.report`).
- If the report is too long for the URL, the required field stays empty. The app
  copies the report to the clipboard for pasting, and Explorer shows the file for
  attaching (#498, #518).

### Chip scripts

`bt-chips/src/script.rs`: plain text, one request per line.

- Requests: `hci`, `bulk`, `usb in/out`, `wait`, `expect`, `bootloader`,
  `upload`, `upload-bulk`.
- Parsed with line numbers and run by `ScriptLoader`, a `ChipLoader`, in the same
  way as the probe (`run_tool` of each stack).
- The window checks the script as you type (`adapter.check_script`) and runs it
  (`adapter.run_script`).
- The report, which includes the script, is saved as `script-<time>.json`
  beside the probe reports.

Scripts are the only way to send writes from outside the code, so:

- `Step::reads_only` lists what runs freely:
  - HCI OGF 0x04
  - OGF 0x05 except Reset Failed Contact Counter
  - a few reads of OGF 0x03 / 0x08
  - standard GET_STATUS / GET_DESCRIPTOR / GET_CONFIGURATION / GET_INTERFACE
  - `wait`, `expect`, `bootloader`
- Anything else needs `allow_writes` (the window's switch, `--allow-writes`),
  which the core checks.
- Opcodes in `chips::denied_opcodes(vendor)` never run, whatever is allowed. These are
  vendor commands that write memory that persists across a power cycle (so far,
  CSR BCCMD).
- Uploads read only from the firmware folder.
- The script stops at its first failure.
- Bootloader mode is on from the start (no HCI Reset on close).

### Loader progress

- `ChipLoader::step` / `progress` are reported after each batch of actions
  through `HostConfig::on_loader`, into `ServiceEvent::Loader` and
  `AdapterState::loader`.
- `on_loader` is a hook because the loader runs inside `BtHost::start`, before
  the core has the stack's handle.
- Every loader reports its steps and how much of the download is done. The probe
  and chip scripts do not report progress.

## Open question

Should the probe also run once automatically on an unsupported adapter that is
already on WinUSB? For now the probe runs only on request.
