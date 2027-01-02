---
title: Architecture
layout: default
nav_order: 5
---

# Architecture
{: .no_toc }

## Table of contents
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## Overview

BlueCaster brings high-quality Bluetooth codecs to Windows. By default, BlueCaster uses the WinUSB driver that comes with Windows, so you don't need to install a separate kernel driver.

- **Codecs**: LHDC V5, LDAC, aptX Adaptive, aptX HD, aptX Low Latency, aptX, Opus, AAC, SBC XQ and SBC, plus LC3 over LE Audio.
- **Windows' own Bluetooth stack**: supports only SBC, classic aptX and AAC (Windows 11 only) for A2DP. BlueCaster adds the others.
- **Transport**: **BTstack + WinUSB** by default. All of BlueCaster's code then runs in user mode, so no driver signing is needed.
  - BlueCaster's own kernel driver for the adapter is in development as an experimental developer-mode option. This driver replaces WinUSB. See the [developer note](driver-method-dev).
- **Language**: BlueCaster has been written in Rust since version 2.0.
  - The C libraries that cannot be replaced (BTstack and the codec encoders) are compiled from source and called through small FFI crates.
  - Everything else is Rust, the SBC encoder included.

## Processes

BlueCaster runs as up to three programs:

| Program | Runs | Does |
|:--------|:-----|:-----|
| `bluecaster-core.exe` | While BlueCaster is running (started by the window, the Start menu or **Start with Windows**) | Bluetooth, audio capture and encoding, profiles and settings, the tray icon and its menu, the IPC server. `--cli` runs the same core from a console instead |
| `bluecaster.exe` | Only while a window is open (exits 3 minutes after the last one was closed) | The main window and the tray flyout (Rust, GPUI). Holds no state of its own |
| `bluecaster-driver.exe` | Briefly, with administrator rights (UAC), for a driver change or key import | Assigns WinUSB (or BlueCaster's own driver, experimental) to an adapter, restores the adapter's previous driver, or reads the link keys that Windows' Bluetooth stores for an adapter (`windows-keys`), then exits. Also manages the cables of BlueCaster's own virtual audio driver ([`audio-cable`](virtual-audio-driver-dev#commands-of-bluecasters-helper), experimental) |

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
    ui["bluecaster.exe:<br>window and tray flyout<br>(GPUI)"]
    src["Windows audio:<br>system loopback / virtual device /<br>one app"]
    subgraph core["bluecaster-core.exe"]
        ctl["Tray menu / IPC server /<br>CLI (--cli)"] --> svc["Core service: connection<br>state machine, codec selection,<br>profiles, reconnect"]
        svc --> cap["WASAPI capture"]
        cap -- PCM --> enc["Encoder pipeline"]
        enc --> bt["BTstack"]
    end
    ui <-->|"per-user named pipe"| ctl
    src --> cap
    bt -->|"WinUSB (nusb)"| usb["USB Bluetooth adapter<br>(WinUSB driver)"]
    usb -. Bluetooth .-> hp["Headphones / speakers"]
    svc -->|UAC| drv["bluecaster-driver.exe (elevated):<br>assign / restore the adapter's driver,<br>read Windows' link keys"]
    drv -->|SetupAPI| usb
```

- **The core is not a Windows service.**
  - The core runs as an ordinary process of the signed-in user, because WASAPI loopback captures that user's session audio.
  - A per-session mutex allows only one instance. Starting the core again opens the window.
  - The exception is the [BlueCaster service](integration#the-service-pipe), a developer-mode prototype for Bluetooth keyboards and mice on the sign-in screen. The service runs the core, and a session agent in the user's session captures and plays the audio.
- **The tray belongs to the core.**
  - The tray icon's right-click menu (open, devices, stream and adapter actions, exit) opens instantly, without starting the window.
  - A left click opens the flyout or the main window, depending on Settings.
- **The window only displays state.**
  - The window receives a snapshot of the core's state, then each change.
  - Closing the window, or a window crash, does not stop the audio.
  - Closing only hides the window, so reopening it from the tray is instant.
- **Linux and macOS differ from Windows.**
  - On Linux, the core shows its tray icon only if the desktop has a system tray. Clicking the icon opens the window. Neither the icon nor the window has been tested on a real Linux desktop.
  - On Wayland, the desktop decides whether a window may come to the front. When you click the tray icon, the core passes the desktop's permission (an activation token) to the window. If the desktop does not provide a token, the window may stay behind other windows.
  - On macOS, BlueCaster has a menu bar item instead of a tray icon. Quitting the app also stops the core.
  - On macOS, the window process shows the core's notifications and registers the shortcut keys, because macOS offers both only to apps. Start at sign-in, notifications and shortcut keys have not been tested on a Mac yet.
  - `bluecaster-core` without `--cli` keeps running, and other programs control the core over its socket.
  - Only one core can own the socket. Starting a second core reports that BlueCaster is already running.
  - `bluecaster-core --quit`, Ctrl+C and `SIGTERM` stop the stream, release the adapter and remove the socket.
- **The command line uses the same core.** `bluecaster-core.exe --cli` runs the core without the tray or IPC. The emulator test uses this mode.

## Transport: BTstack + WinUSB

BlueCaster bypasses the Windows Bluetooth stack entirely and talks directly to a USB Bluetooth adapter.

- **WinUSB**: Microsoft's signed generic USB driver.
- **BTstack**: a source-available Bluetooth stack (non-commercial license). BTstack implements HCI, L2CAP, AVDTP and A2DP in user mode.

**Advantages**:
- No driver signing cost
- No test signing mode required
- No Secure Boot disabling
- All code runs in user-mode (easier debugging)

**Trade-offs**:
- Requires a dedicated USB Bluetooth adapter (separate from Windows' built-in Bluetooth)
- While the adapter uses WinUSB, Windows' own Bluetooth cannot use it, except through [Share with Windows](shared-radio-dev) (experimental, developer mode)
- The USB adapter finds devices with a scan (GAP inquiry), or the user enters a device's address manually

**How it works**:
1. The user assigns WinUSB to a USB Bluetooth adapter, in the app (**Adapters > Replace with WinUSB driver**, see [Driver Assignment](#driver-assignment)) or with Zadig
2. The `hci-transport` crate opens the adapter through WinUSB with `nusb` and connects it to BTstack as its HCI transport

```mermaid
sequenceDiagram
    participant App as BlueCaster (BTstack)
    participant Ad as USB adapter
    participant Sink as Headphones
    App->>Ad: Open via WinUSB, HCI reset / init
    opt Adapter needs firmware
        App->>Ad: Firmware upload
    end
    App->>Sink: ACL connection
    Note over App,Sink: SSP Just Works on first connect<br>(link key saved)
    App->>Sink: L2CAP channel, PSM 0x0019<br>(AVDTP signaling)
    App->>Sink: AVDTP DISCOVER / GET_CAPABILITIES
    Sink-->>App: Stream endpoints and codecs
    App->>Sink: SET_CONFIGURATION<br>(selected codec), OPEN, START
    loop While streaming
        App->>Sink: AVDTP media packets over L2CAP
    end
```

### USB recovery steps

The USB transport keeps the recovery steps that real adapters needed in v1, so the next session finds an idle controller:

- Resets the event and ACL pipes when it opens the adapter
- Retries a failed event read
- Times out HCI commands
- Sends HCI Reset when it closes the adapter, except to a controller still in its bootloader

### BlueCaster's own stack on USB

BlueCaster's own stack (`bt-stack-host`) uses the same USB transport. It is the only stack outside Windows. On Windows, the environment variable `BLUECASTER_STACK=rust` selects this stack for development.

- **Linux**: The transport takes the adapter over from the kernel's Bluetooth driver through usbfs, and returns the adapter to that driver on close. The headset microphone uses isochronous transfers. BlueCaster's copy of `nusb` adds support for them.
- **macOS**: The transport accesses the adapter through IOKit. The headset microphone uses isochronous transfers, as on Linux. The microphone has not been tested with an adapter yet.
- **Firmware**: `bt-stack` runs the chip loaders of `bt-chips` before it sets up the controller. `realtek_common` covers most Realtek chips (RTL8761B and others). `bt-stack` refuses Realtek chips that have no loader.
- **Packet order**: Events and ACL data arrive on different USB endpoints, so they can arrive out of order. `bt-engine` holds data for a new link until the event that announces the link arrives.
- **LE Audio**: `bt-stack-host` also plays LE Audio, Auracast broadcasts and hearing aids (ASHA). The LE Audio sink tool also runs on this stack. This part has run only against the emulator so far. `bt-engine` recognizes received ISO data on the bulk pipe by its stream handle.

### BlueCaster's own stack over the kernel's Bluetooth driver (Linux)

On this path, the kernel's Bluetooth driver keeps the adapter and loads its firmware. BlueCaster exchanges HCI packets with the controller over a raw HCI socket in user-channel mode, which gives one program exclusive use of the controller.

- **Helper**: Opening the channel requires `CAP_NET_ADMIN`. Only `bluecaster-hci-open` has this capability. The core starts the helper with one end of a socket pair as its standard input. The helper turns the controller off, opens the channel, drops the capability, passes the socket to the core and exits. `hci-open-proto` defines the helper's arguments and its replies to the core.
- **Firmware**: `bt-stack` skips the chip loaders, so Realtek chips work too.
- **Packets**: Each read and write carries one whole packet. The socket refuses ACL packets with more than 1023 bytes of data, so `bt-engine` keeps packets within that limit.
- **Not supported**: Voice links. The kernel accepts the packets but does not send them to the adapter.
- **Return**: When the socket closes, even after a crash, the kernel gives the controller back to the system, turned off. On a normal exit, BlueCaster resets the controller first. After a crash, connected headphones stay connected until the controller is turned on again.

The `hci-socket` suite of `bluecaster-emu-test` tests this path with a virtual USB adapter in the kernel. The `usb` suite uses the same virtual adapter to test voice links over usbfs.

### Choosing between the two paths (Linux)

`adapter_way` in `bluecaster-core` lists each physical adapter once and decides how to open it. It matches a kernel controller to its USB device by instance ID. A built-in controller that is not on USB can only use the kernel's driver.

- **Automatic**: BlueCaster opens the adapter directly if the USB device is accessible and the chip needs no firmware. If the chip needs firmware, BlueCaster uses the kernel's driver, which has already loaded the firmware. BlueCaster's own loaders have not been tested on real hardware yet. If only one path works, BlueCaster uses that path.
- **Forced**: The setting `adapter_way` (`direct` or `system`) or the option `--adapter-way` selects one path. `--hci-socket hci0` skips this choice and opens that controller through the kernel's driver.
- **Neither path works**: The adapter list shows the reason, and starting a stream fails with the same message.
- **Replug**: BlueCaster chooses again whenever the stack starts. It remembers the adapter by instance ID, because the kernel may give the controller a different number.
- **Failed firmware download**: BlueCaster checks for the firmware files before it chooses a path. If the download then fails, BlueCaster does not switch to the other path.

## Crate Structure

The code is one Cargo workspace (`Cargo.toml` at the repository root).

- **Libraries**: `crates/<layer>/<crate>`, one folder per layer.
- **Programs**: `app/src/core`, `app/src/ui`, `app/src/driver` and `app/src/hci-open`.
- The vendored `aptx-adaptive` crate is a path dependency of `codec-aptx-adaptive` and stays out of the workspace.
- Only the `*-sys` crates (including `win-sys`) and the third-party crates in `crates/vendored` may contain `unsafe` code. CI checks this rule.

Audio passes through the layers in this order: audio → codecs → processing → profiles → stack → transport. `cargo tree` confirms these rules today:

- The transport crates do not depend on the stack (`btstack-sys`, `bt-host`).
- The processing crates do not depend on the stack either.
- `vendor-control` does not depend on the stack either. It talks to a connected device only through the traits in `link-api`, which both stacks implement.
- `bluecaster-core` also calls the running stack only through `bt-api`. `bt-config` holds the configuration that a stack starts with. Only `stack.rs` names a stack: `bt-host` on Windows, or BlueCaster's own `bt-stack-host`. The key files come from `bt-store` and the HCI capture from `bt-hci`.
- The stack does not depend on the encoders and knows no codec. A stack gets its stream endpoints and each configuration through `bt-api` as raw codec information, and passes a device's capabilities up the same way.
- The stack does not depend on any crate that calls the operating system, not even indirectly. The core gives the stack its transport at start, as the `TransportSource` trait from `bt-hci`.

Solid arrows point from a crate to the crates it uses.

```mermaid
flowchart LR
    core["bluecaster-core"] --> api["bt-api / link-api<br>(traits)"]
    vendor["vendor-control"] --> api
    host["bt-host<br>(BTstack)"] -.->|"implements"| api
    own["bt-stack-host<br>(own stack)"] -.->|"implements"| api
    own --> run["bt-stack"]
    run --> eng["bt-engine"] --> proto["bt-proto"]
    host --> mq["media-queue"]
    run --> mq
    pipe["pipeline"] --> mq
    host --> hci["bt-hci<br>(TransportSource)"]
    run --> hci
    usb["hci-transport"] -.->|"implements"| hci
```

Other dependencies do not follow this order yet. For example, `auracast` uses `bt-api` from `stack`.

Code that calls the operating system stays in the layer that owns it:

- the platform layer
- the audio layer's device crates (`audio-capture`, `audio-render`, `audio-devices`)
- `pcm-link`, the memory that two processes share for audio
- `hci-transport`, the connection to the adapter
- `input-helper`, which passes keyboard and mouse input to Windows
- the programs in `app/src`, and `ui-host`, which belongs to the window's program

Every other crate takes what it needs from the operating system through a hook or a trait. A crate that owns that part of the system fills it in. At start, `bluecaster-core.exe` passes the core an implementation of `os-api`, and the core uses it to set most of the hooks (`os_hooks`).

`python tools/check_layers.py` checks these rules, and CI runs the script. The script lists every exception with its reason.

| Folder | Crate | Does |
|:--|:--|:--|
| `crates/audio` | `audio-capture` | WASAPI capture (`wasapi` crate): system loopback, virtual device, one application (process loopback), BlueCaster's own virtual cable; on Linux, PipeWire capture (`pipewire` crate): default output device, BlueCaster's own output device, one application; on macOS, Core Audio capture (`cpal` crate): an output or input device, one application; app list, test tone, reopening a source that stopped (`supervise`) |
| `crates/audio` | `audio-render` | Playback: the headset microphone and the A2DP sink tool's music played on an output device (WASAPI, Core Audio or PipeWire), WAV files, test signals on a second output |
| `crates/audio` | `audio-devices` | The system's audio devices: device lists, the default device, output volume, per-app volume (Volume Mixer, Windows and Linux), BlueCaster's own microphone on Linux |
| `crates/audio` | `audio-driver-proto` | The messages between the app and BlueCaster's own virtual audio driver |
| `crates/audio` | `pcm-link` | PCM between two processes: a lock-free ring in shared memory and a wake event |
| `crates/audio` | `resample` | Converts the sample rate of streaming audio on systems whose audio API does not. Band-limited, and safe to run in an audio callback |
| `crates/audio` | `test-signal` | Test signals for measurements (tone, sweep, noise, clicks) and WAV files of them |
| `crates/codecs` | `ldac-sys`, `openaptx-sys`, `fdkaac-sys`, `lhdcv5-sys`, `opus-sys`, `ssc-sys`, `lc3-sys` | Build the C encoders and expose them; one crate per library, so each license stays separate |
| `crates/codecs` | `ldacdec-sys`, `lhdcv5-dec-sys` | Build the LDAC and LHDC V5 decoders of the A2DP sink tool and expose them |
| `crates/codecs` | `sbc-voice-sys` | Builds BTstack's codecs separately from the stack: the SBC decoder, the mSBC encoder and decoder, CVSD packet loss concealment |
| `crates/codecs` | `a2dp-caps` | A2DP codec identities and the types of the negotiation, without encoders: the codec table (`CodecKind`), the layout of SBC's and AAC's Codec Information, the `Negotiate` trait and the `Offer` it reads, the configuration types, the developer overrides |
| `crates/codecs` | `codec-api` | The encoder contract: the `Encoder` trait with its configuration and error types, and the `Codec` descriptor trait; nothing specific to one codec |
| `crates/codecs` | `codec-sbc`, `codec-aac`, `codec-aptx`, `codec-aptx-adaptive`, `codec-ldac`, `codec-lhdcv5`, `codec-opus`, `codec-ssc`, `codec-lc3`, `codec-g722` | One crate per codec family, with the family's encoder. An A2DP family's crate also holds the code that reads the family's Codec Information (always built) and the descriptors of the family's codecs (`Codec`). The SBC encoder is a Rust port of Bluedroid's, also for SBC XQ and FastStream; G.722 is in Rust; the other encoders are safe wrappers |
| `crates/codecs` | `codec` | The registry: hands out each codec's negotiation and descriptor (`codec::negotiation`, `codec::descriptor`), builds its encoder, holds what a device offers (`codec::caps::RemoteCaps`) and chooses the codec. Each codec family has a feature that builds the family's encoder in. With the feature off, BlueCaster still recognises the codec in a device's offers but never uses it |
| `crates/codecs` | `aptx-adaptive` | The aptX Adaptive encoder in Rust (vendored from AKS-Logic/aptx-adaptive-linux, MIT) |
| `crates/codecs` | `le-game-codec` | Game Mode: the game codec of LE Audio gaming dongles, an encoder and a decoder |
| `crates/codecs` | `a2dp-sink` | The A2DP sink tool's receive side: depacketizes and decodes what a source sends |
| `crates/processing` | `pipeline` | PCM rings, format conversion, downmix, encoding, media payloads, pacing, ABR |
| `crates/processing` | `media-queue` | Carries encoded audio from the encode threads to the stack: the media packet ring, the LE Audio SDU queues, the link statistics |
| `crates/processing` | `le-stream` | Shared by the encode threads and the LE Audio code: the configuration of a stream (its channels, codec and timing) and the queue of encoded audio in between |
| `crates/processing` | `multi-output` | Sends one capture to several outputs: the delays that keep the outputs in sync, a pair with one output for each ear, the bit rate the outputs share |
| `crates/processing` | `chain-api` | The contract for audio processing modules: one trait for spatial processing before the audio is split between the outputs, one for the processing of a single output, and a way to change a module's settings while audio plays |
| `crates/processing` | `spatial-matrix` | The matrix mixer (developer mode), the first spatial module: mixes the source's channels for each output and applies the output's delay, polarity, EQ and crossover |
| `crates/processing` | `dsp`, `speaker-layout` | EQ, noise gate and limiter; the speaker of each channel and the stereo downmix |
| `crates/profiles` | `le-audio` | LE Audio: the logic without BTstack or Windows (assigned numbers, LTV, PACS / ASCS PDUs, presets, the CSIP / VCP / MCP / CCP models) |
| `crates/profiles` | `auracast` | Auracast broadcasts: a broadcast's configuration and volume, 5.1 sent from two adapters, the assistant that tells receivers to play the broadcast |
| `crates/profiles` | `voice-link` | The headset microphone's audio: the capture downmixed for the uplink, and the CVSD / mSBC / LC3-SWB voice codecs over SCO payloads. `audio-render` plays the microphone on the chosen output device, or offers it to apps as an input device on Linux |
| `crates/profiles` | `lan-audio` | PC audio link: PCM from one PC to another over the local network, paired and encrypted |
| `crates/profiles` | `hid-types`, `hid-input`, `hid-bridge`, `input-helper` | Keyboards and mice: HID reports decoded into key and mouse events, which a helper process in the user's session passes to Windows. `hid-types` holds the input types that `bt-api` uses. `hid-bridge` shows game controllers and touchpads to Windows as USB devices. |
| `crates/profiles` | `link-api` | How the code above the stack talks to a connected device: RFCOMM, L2CAP, GATT and SDP as one trait each, and their data types. `bt-api` includes all of it |
| `crates/profiles` | `vendor-control` | The headphone makers' own control protocols (noise control, EQ, multipoint, battery, codec settings) over RFCOMM, classic L2CAP and GATT |
| `crates/stack` | `btstack-sys` | Builds BTstack with `cc` (MSVC), hand-written FFI declarations and safe wrappers, `btstack_config.h`. BTstack may only be called on its run loop thread, which the `!Send` `Stack` token enforces |
| `crates/stack` | `bt-host` | Runs BTstack on its own thread, driven by commands and typed events: GAP, A2DP Source, AVRCP, SDP, RFCOMM channels for the passthrough (`rfcomm.*`), a device's SDP services, AFH, running the chip loaders, the chip probe and chip scripts of `bt-chips`, LE Audio (`le/`) |
| `crates/stack` | `bt-config` | What a stack is started with, without the stack: `HostConfig`, the adapter's name, the AFH channel policy, the media flush timeout |
| `crates/stack` | `bt-api` | The stack-neutral API for code above the stack: one trait per role (the A2DP stream, volume and buttons, the voice link, LE Audio, broadcasts, hearing aids, keyboards and mice, pairing, device discovery, RFCOMM, L2CAP, GATT, SDP), their data types, and the A2DP stream endpoints as raw codec information. `bt-host` (`BtHost`) and `bt-stack-host` (`StackHost`) implement the traits |
| `crates/stack` | `bt-store` | The pairing files: link keys, LE bonds, LE keys taken from Windows, coordinated sets, the GATT cache and HID descriptors. The stack uses them while it runs, and the core changes them while the stack is stopped |
| `crates/stack` | `bt-stack-host` | BlueCaster's own stack behind `bt-api`: the connection policy, link keys, events and log lines |
| `crates/stack` | `bt-stack` | Runs `bt-engine` on its own thread, with the transport, the HCI capture, the timers and the media queue. Runs the chip loaders of `bt-chips` first. Also runs the chip probe and chip scripts |
| `crates/stack` | `bt-engine` | The state machines of BlueCaster's own stack, without I/O, threads or a clock: HCI, ACL links, L2CAP, SDP, AVDTP source and sink, AVRCP, RFCOMM, HFP, HID host, and LE with a GATT client, pairing and ISO streams |
| `crates/stack` | `bt-proto` | Encodes and parses the Bluetooth packets for `bt-engine`: HCI, L2CAP, SDP, AVDTP, AVRCP, RFCOMM, HFP, ATT, SMP, RTP. Holds no state |
| `crates/transport` | `bt-hci` | The contract between the stack and its HCI transports: packets, USB control requests, the way back into the stack; the HCI capture (`.pklg`) |
| `crates/transport` | `hci-transport` | HCI over USB ("H2") with `nusb` (WinUSB, IOKit on macOS, usbfs on Linux) or through BlueCaster's own Windows driver, H4 over TCP to a virtual controller (`tools/bluecaster-emu`), and, on Linux, HCI over the raw socket that `bluecaster-hci-open` opens. Also shares an adapter with the system's own Bluetooth stack (`shared`, experimental) |
| `crates/transport` | `bt-chips` | Controller bring-up before HCI init: the chip loaders (`bringup`), firmware lookup, the chip probe and chip scripts, chip detection |
| `crates/transport` | `hci-socket-sys` | The Linux system calls that take over a controller from the kernel's Bluetooth driver: open the socket, turn the controller off, bind. Used by `bluecaster-hci-open` and by the test receiver `bluecaster-sink` |
| `crates/transport` | `hci-open-proto` | The arguments the core passes to `bluecaster-hci-open`, and the helper's replies |
| `crates/transport` | `driver-proto` | The messages between the app and BlueCaster's own USB driver |
| `crates/transport` | `driver-logic` | What BlueCaster's own USB driver decides without calling Windows, so it can be tested without the driver kit. Only the driver uses it |
| `crates/transport` | `driver-info` | What Windows says about a USB adapter and its driver, as plain data: the device with its IDs and status, driver package INFs, packages that a tool such as Zadig generated, the installed driver. `win-sys` reads it; `bt-chips` and the core use it |
| `crates/platform` | `win-sys` | Win32 APIs without a Rust library: MMCSS, the default audio device (IPolicyConfig), the WLAN API (AFH), power notifications, the Run key, media keys, the pipe's DACL, elevation, the WinUSB driver assignment (SetupAPI), and Windows' own Bluetooth (its radios, paired devices and link keys) |
| `crates/platform` | `mac-sys` | macOS APIs without a safe Rust library: the scheduling of the audio threads, how an audio device is connected, its volume, the default device, notifications when the devices change, the shared clock, sleep and wake, the power source, the macOS version, the CPU time and threads of the process, its App Nap opt-out, the Wi-Fi channels, the item in the menu bar, the accent color, which apps are recording, taps that record what an app or a device plays, the app's notifications, shortcut keys that work in every app, and pressing media keys. Empty on other systems |
| `crates/platform` | `linux-sys` | Linux services without a safe Rust library: raises the priority of the audio threads (through RealtimeKit over D-Bus, or by calling the kernel directly), and uses D-Bus for sleep and wake, the devices paired with the system, media players, desktop notifications, the tray icon, shortcut keys (from the desktop portal) and the Wi-Fi frequencies (from NetworkManager). Empty on other systems |
| `crates/platform` | `os-api` | What the core needs from the operating system, as one trait per role (encrypted files, USB adapters, Windows' own Bluetooth, Wi-Fi, power, system information, the process, input, names), and their data types |
| `crates/platform` | `os-host` | Implements the `os-api` traits: with `win-sys` on Windows, with `mac-sys` on macOS, and with `linux-sys`, the kernel and D-Bus on Linux |
| `crates/platform` | `ipc` | The protocol types shared by core and window (serde; TypeScript types generated with `ts-rs`), the message framing, and the Unix domain socket for Linux and macOS |
| `crates/platform` | `service-trust` | Asks Windows about the BlueCaster service and checks that a pipe really belongs to the service |
| `crates/platform` | `session-host` | Runs the session-bound work (device lists, capture, playback) behind one facade, `SessionHost`, either in the core's process or in the session agent (`--session-agent`) over a named pipe |
| `crates/platform` | `extern-version` | Checks at build time that each library in `extern/` is at the commit listed in `extern/versions.txt` |
| `crates/app` | `bluecaster-core` (directory `core`) | The state machine, reconnects, sleep / resume, profiles, settings and the v1 migration, volume sync, the output mute, update check, Realtek firmware download, the receiver test client, statistics |
| `crates/app` | `ui-model` | The window's logic without the window: the core's state as the window sees it, translations, formatting and the screens' rules; plain `cargo test` covers all of it |
| `crates/app` | `ui-host` | The window process's non-UI work: the connection to the core, in-app updates (signatures checked with `minisign-verify`), the service add-on, single-instance handling and the log. Off Windows, there is no service add-on, and updates are announced but not installed |
| `crates/vendored` | `nusb`, `gpui-pre-windows`, `accesskit-windows` | Third-party crates with BlueCaster's changes, used in place of their crates.io versions |
| `app/src` | `bluecaster-core-exe` (`app/src/core`) | `bluecaster-core.exe`: core, tray (`tray-icon` on a `tao` event loop, D-Bus on Linux), IPC server, `--cli` |
| `app/src` | `bluecaster-ui` (`app/src/ui`) | `bluecaster.exe`: the screens, controls and theme, built on GPUI (`gpui-kit`), and the tray flyout window. On macOS, the window has a menu bar item (`os/macos`) and no flyout; `os/windows` and `os/portable` hold the code that differs |
| `app/src` | `bluecaster-driver` (`app/src/driver`) | `bluecaster-driver.exe`: the elevated helper. Its `audio-cable` commands use the crate `audio-cables` from the audio driver's workspace (`drivers/bluecaster-audio/cables`) |
| `app/src` | `bluecaster-hci-open` (`app/src/hci-open`) | The Linux helper that takes over a controller from the kernel's Bluetooth driver for the core. For a shared adapter, the helper also opens the kernel's device node for virtual controllers |

## Audio Path and Threads

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    out["System audio output (loopback / virtual device / one app)"]
    out --> cap["capture thread:<br>WASAPI, event-driven (usually float32, 44.1–96 kHz)"]
    cap -->|"lock-free ring (PCM)"| enc["encode thread:<br>conversion, downmix, encoder,<br>media payload + RTP header, ABR"]
    enc -->|"lock-free ring (packets)"| stack["bt-runloop thread: BTstack → AVDTP → L2CAP → HCI"]
    stack --> usb["hci-transport → WinUSB → USB Bluetooth adapter → radio"]
    usb -.-> hp["Headphones / speakers"]
```

| Thread | Priority | Work |
|:-------|:---------|:-----|
| capture | MMCSS "Audio" | Reads WASAPI; fills silent stretches with silence |
| encode | MMCSS "Pro Audio" | Converts PCM to the encoder's input format, encodes whole encoder blocks (the remainder waits for the next round) and packs frames into media payloads, in rounds of about 10 ms so packets go out evenly |
| bt-runloop | -- | BTstack's run loop; sends a queued packet whenever L2CAP can send. Each time a packet is queued, the send queue (64 packets) drops packets that have waited 100 ms (350 ms when the adapter does not drop packets), oldest first. Only the media channel's packets are flushable: the adapter drops one it could not deliver within 100 ms |
| USB | -- | WinUSB transfers: three reads in flight on each IN pipe (events, ACL data), a writer for commands and one for ACL data (up to 8 transfers in flight) |
| core | Normal | State machine, IPC (tokio; the RFCOMM passthrough's queues per connection), settings, statistics (4 Hz), update check |

- **No allocation, no locks**: once a stream runs, the audio path allocates no memory and takes no lock.
- **Statistics**: atomic counters that the core reads four times a second.
- **BTstack access**: BTstack is not thread-safe, so other threads send it commands that run on the bt-runloop thread.

### Thread priority on Linux

The table above shows the priorities on Windows. On Linux, each audio thread asks for a higher priority when it starts. `linux-sys` tries these methods in order and uses the first one that works:

1. A real-time priority from RealtimeKit, a system service that most desktops include. RealtimeKit works only for users who are logged in at the computer, not over SSH.
2. A real-time priority set directly. This works for root, and for users whose limit (`ulimit -r`) allows it.
3. A nice level of -11 from RealtimeKit.
4. The same nice level set directly, if the user's limit (`ulimit -e`) allows it.

If every method fails, the thread keeps its normal priority. The log shows each result once.

| Threads | Real-time priority |
|:--------|:-------------------|
| Encode, Bluetooth stack, USB transfers, HCI socket | 20 |
| Capture (only fills silent stretches), test tone, sound received from another PC | 15 |
| Network threads of the PC audio link | None, only a nice level |

- **Captured sound** arrives on a PipeWire thread. PipeWire sets that thread's priority.
- **Runaway threads**: if a real-time thread uses the CPU for 150 ms without a pause, `linux-sys` returns all of BlueCaster's audio threads to normal priority. The sound continues, and the rest of the system stays responsive.

## Core and IPC

The window talks to the core over the user's named pipe `\\.\pipe\bluecaster-<user SID>`. The pipe's DACL admits only that user. Messages are length-prefixed JSON frames.

On Linux and macOS, the core serves the same messages over a Unix domain socket that only the user can open. See [Integration (IPC)](integration#socket) for the path.

### Connection sequence

The window connects like any other client. See [Integration (IPC)](integration#handshake) for the handshake, events and requests.

- If the core answers `reject`, the window reports that the two programs are from different versions.
- If the window misses a revision, the window fetches a new snapshot.

### Errors, subscriptions and other clients

- **Other programs** use the same pipe or socket; see [Integration (IPC)](integration).
- **Errors** are codes with parameters (for example `adapter.driver_missing`), not text. The window translates them and shows the fix next to the message.
- **High-rate data** (link quality, the log) is sent only while a screen subscribes to it.

### Connection state machine

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Connecting: Start
    Connecting --> Streaming: stream started
    Connecting --> Idle: stopped
    Connecting --> Error: init / connect /<br>codec failure
    Streaming --> Reconnecting: connection lost
    Reconnecting --> Streaming: reconnected
    Reconnecting --> Error: reconnect failed
    Reconnecting --> Idle: Stop
    Streaming --> Idle: Stop
    Error --> Connecting: Start again
```

| Situation | Attempts |
|:----------|:---------|
| Failed connection | Up to 3 |
| Lost link: headphones out of range | 3 right away, then 10 more over about 9 minutes. A developer-mode setting changes the later attempts |
| Lost link: headphones that were turned off and connected again | Up to 3 |
| Lost link after a stack restart (after sleep, or after an adapter stopped working) | Up to 10 |

BlueCaster does not try to reach headphones that were turned off or switched to another device, because that could take the headphones away from a phone. Instead, BlueCaster waits for the headphones to reconnect.

When the PC goes to sleep, the core stops BTstack without counting the lost link as a failure. The core reconnects after the PC resumes.

## Driver Assignment {#driver-assignment}

Windows 8 and later include the Microsoft-signed WinUSB driver (`winusb.inf`). `bluecaster-driver.exe` does what Device Manager's "Update driver > Let me pick > WinUsb Device" does, through SetupAPI:

1. Open the adapter by its device instance ID.
2. Write a `DeviceInterfaceGUIDs` value to its `Device Parameters`, so that WinUSB registers a device interface for it.
3. Select the "WinUsb Device" model of `%SystemRoot%\INF\winusb.inf` and install it with `DiInstallDevice`.
   - The inbox driver is signed, so no certificate is installed.
   - Zadig / libwdi, by contrast, sign a generated INF with a self-signed certificate.
4. **Restore**: remove the device (`DiUninstallDevice`) and re-enumerate it.
   - Windows then picks the best-ranked driver again (normally `BthUSB` or the vendor's driver).
   - The adapter's previous driver is recorded in the settings folder (`adapters\driver\`) and checked against the result after the restore.
   - `restore --records <folder>` restores every recorded adapter in one elevated run. The uninstaller uses it after asking the user.

**Elevation**:
- The core never runs as administrator.
- For an assignment or a restore, the core starts the helper with a UAC prompt (`ShellExecuteEx` "runas") and reads the helper's JSON result.
- Listing adapters and their drivers needs no elevation.

**BlueCaster's own driver** (experimental, developer mode):
- `assign --method driver` installs BlueCaster's own driver on the adapter instead of WinUSB. Without `--method`, the helper assigns WinUSB.
- The driver package must be in the `driver` folder next to `bluecaster-driver.exe`. No release includes the package yet, so the assignment fails with `driver_package_missing`.
- **Restore** works the same way for both drivers.
- The [developer note](driver-method-dev) describes the driver and its current state.

```mermaid
sequenceDiagram
    participant Core as bluecaster-core
    participant Drv as bluecaster-driver (elevated)
    participant Win as Windows (SetupAPI)
    Core->>Drv: start with a UAC prompt
    alt Assign
        Drv->>Win: DeviceInterfaceGUIDs<br>in Device Parameters
        Drv->>Win: install winusb.inf (WinUsb Device)
    else Restore
        Drv->>Win: remove the device and re-enumerate
        Win->>Win: picks its best driver again
    end
    Drv-->>Core: result (JSON)
```

## Key Modules

### Codec choice (`codec::caps`)

`codec::caps` reads what the remote offers and decides which codec, sample rate and quality to stream.

```mermaid
flowchart TD
    mode{"Codec in the profile"} -->|"Auto"| pick["Stream with Auto's pick"]
    mode -->|"One codec"| offers{"Does the device<br>offer the codec?"}
    offers -->|"Yes"| use["Stream with the chosen codec"]
    offers -->|"No"| forced{"Chosen on its card anyway?<br>(codec_forced)"}
    forced -->|"Yes"| use
    forced -->|"No (profile or --fallback)"| pick
    forced -->|"No (command line)"| err["Report an error"]
```

- **Remote capabilities**: parses the standard SBC and AAC elements and the vendor codecs.
  - aptX LL is recognized under both vendor IDs.
  - aptX Adaptive is recognized for R1 and R2 sinks, and is usable only with 48 kHz stereo.
- **Picking the codec**: Auto takes the codec with the highest sound quality that the remote offers.
  - A codec chosen on its card although the remote does not offer it (the profile's `codec_forced`) is requested anyway, with no fallback (`RemoteCaps::forcing`).
  - A codec whose card offers more than the remote lists (`unlisted_options`) is configured from `RemoteCaps::unlisted`.
- **Auto-select setting** (`auto_codec`, Codecs > Auto-select the codec with the highest quality): while the setting is on, every A2DP profile streams as Auto with Auto's default settings.
  - One setting for all devices since schema 5.
  - The device's profile keeps its chosen codec for when the setting is turned off.
- **Codec order**: follows the order the user set by dragging the device's cards (the profile's `codec_order`; `codec::AutoOrder`, empty for highest sound quality first).
  - The order applies to Auto's pick and to a chosen codec's fallback, including under Auto-select.
  - FastStream, Opus 05 and SSC are never Auto's pick or a fallback.
- **aptX-family sample rate**: 44.1 or 48 kHz, from the rates the remote advertises. WASAPI resamples the capture.
  - aptX Adaptive uses 48 kHz. It uses 96 kHz when 96 kHz is chosen, the quality is High, and the sink is R2 and lists 96 kHz.
- **Sample rate set to Auto** (also under Auto-select): requests 48 kHz. If the sink does not list 48 kHz, each codec's picker takes the best rate the sink lists (issue #86: not the highest listed rate, nor the Windows mix rate).
- **Quality**: the profile's quality maps to the levels the codec offers (`Quality::for_codec`, issue #86):

  | Codec | Qualities |
  |:------|:----------|
  | LDAC | High / Medium (`sq`) / Low (`mq`) |
  | LHDC V5 | High / Medium-High (`mhq`) / Medium (`sq`) / Low (`mq`) |
  | aptX Adaptive | High / Low Latency |
  | Every other codec | High (the highest bit rate the device accepts) |

  A quality the codec no longer has (aptX Adaptive's Standard / Mobile, AAC's lower levels) runs as High.
- **Recorded capabilities**: for each codec the device offered, `codec::caps` records what the device lists (`KnownCodecs.caps`: sample rates, bit depths, maximum bit rate; `RemoteCaps::listed_*`). The codec settings then offer only those values. SBC's bitpool range was already recorded.

<details markdown="1">
<summary>Upgrading from the 2.0.2 betas</summary>

The 2.0.2 betas had one codec order for all devices, `auto_order` in settings.json. That setting is now ignored.

</details>

### Bluetooth host (`bt-host`)

**Responsibilities**:

- **Stack**
  - Run BTstack with the USB (or TCP) HCI transport on its own thread
  - Register stream endpoints: vendor codecs (LDAC, aptX HD, aptX, aptX LL, LHDC V5, FastStream, Opus, Opus 05, aptX Adaptive, SSC) plus SBC (also used by SBC XQ) and AAC: 12 in all. BTstack's limit (`MAX_NR_AVDTP_STREAM_ENDPOINTS`) is higher, for the A2DP sink tool and more headphones at the same time
  - Register SDP records: A2DP Source, AVRCP Controller, AVRCP Target, and HFP Audio Gateway (for the battery level only, while that setting is on)
- **Connections**
  - Manage SSP pairing (Just Works, General Bonding; link keys persisted)
  - Tear down a half-open connection after a connect timeout so retries work
  - Retry a failed connection (up to 3 attempts) and tell the causes apart: no answer, silent link, remote ended the link, authentication
  - Drop a link key the device no longer knows and pair again
  - GAP inquiry for the device scan
- **Audio control and link quality**
  - AVRCP absolute volume and the headphones' buttons
  - AFH host channel classification and RSSI / AFH readings for the link quality view
- **Firmware loading**
  - BTstack's chipset drivers load most Realtek chips, and a Broadcom `.hcd` file from the firmware folder
  - The loaders in `bt-chips` cover Intel, MediaTek, Qualcomm (AR30xx included), the patch from Broadcom's Windows driver, and Realtek chips whose firmware only Realtek's Windows driver has (`realtek_btnic`). `bt-host` runs them on its own thread
  - The Adapters screen shows the loading progress while the adapter starts
- **Developer mode**
  - The chip probe: what an adapter answers to standard read commands, as a JSON report in `logs\probe\`
  - Chip scripts: requests written as text, run on a WinUSB adapter
  - The SDP services a connected device lists
- **HCI capture** (`.pklg`), including the connection setup when the capture starts mid-connection

**Key BTstack APIs used**:
- `a2dp_source_create_stream_endpoint()` — Register codec endpoints
- `a2dp_source_establish_stream()` — Connect to A2DP sink
- `a2dp_source_set_config_other()` — Configure vendor-specific codec
- `a2dp_source_stream_send_media_payload_rtp()` — Send encoded audio with an RTP header (LDAC, aptX HD, AAC, SBC, SBC XQ, LHDC V5, Opus)
- `a2dp_source_stream_send_media_packet()` — Send raw media packets without an RTP header (aptX, aptX LL, FastStream), or with BlueCaster's own RTP header (aptX Adaptive)

### Audio capture (`audio-capture`)

On Windows, `audio-capture` uses the Windows Audio Session API:

- **Sources**: system loopback of the default output device, loopback of a chosen (virtual) device, or process loopback of one application and its child processes (Windows 10 build 19041 or later)
- **Format**: delivers the device's shared-mode mix format (usually float32). The pipeline converts it for the encoder.
- **Application mode**: waits for the application to start, and resumes capturing it after a restart
- **On macOS** (`src/macos/`), captures through Core Audio (`cpal` crate). Capturing an output device or an app requires macOS 14.6 or later.
  - Application mode records the sound of the app's processes through a Core Audio tap and follows them as they start and stop. The helper programs inside the app's bundle belong to the app.
  - An output device that also has an input is recorded through a tap from `mac-sys`, because `cpal` would record the microphone instead.
  - Neither kind of tap has been tested on a Mac yet.
- **On Linux** (`src/linux/`), captures through PipeWire (`pipewire` crate).
  - Application mode connects all of the app's PipeWire streams to the capture. The app keeps playing on its own output device.
  - System loopback records the default output device and follows when the default changes.
  - The virtual device is BlueCaster's own virtual audio device (speaker only). The device is the capture stream itself, so it exists only during a capture and needs no driver. The [Windows driver](virtual-audio-driver-dev) for the same purpose is in development.
  - PipeWire converts the sound to the requested rate, and delivers float32 on its real-time thread.
- **App volume** (`audio-devices`): sets an app's volume and mute on the default output, as Windows' volume mixer does. On Linux, sets the volume of the app's PipeWire streams on every output.
  - A session's volume applies to loopback capture.
  - This holds even while the core mutes that output during a System Loopback stream (`bluecaster-core::mute_output`).

### Audio playback (`audio-render`)

- **On Windows**, plays through WASAPI in shared mode. Windows converts the sample rate.
- **On macOS** (`src/macos/`), plays through Core Audio (`cpal` crate) at the device's current rate. BlueCaster converts the sample rate.
- **On Linux** (`src/linux/`), plays through PipeWire (`pipewire` crate), which converts the sample rate.
  - Without a chosen device, playback follows the default output device.
  - The headset microphone goes to an input device of its own, **BlueCaster Microphone**. The device is the playback stream itself, so it exists only while the microphone is on and needs no driver.
  - While no app records from that device, BlueCaster keeps reading the microphone's sound and discards it. An app that starts recording therefore gets current sound.
  - Playback has been tested only in a PipeWire session with silent devices, not yet on a desktop with a sound card.

### Vendor protocols (`vendor-control`) {#vendor-protocols-bluecaster-corevendor}

Some earbuds offer a codec or bit rate only after the vendor's app switches on a mode through the earbuds' own RFCOMM service. Each vendor module does the same over BlueCaster's link.

The modules are in the crate `vendor-control`, which `bluecaster-core` re-exports as `vendor`. The crate also has modules that switch no codec. These modules cover noise control, EQ, multipoint or battery level for AirPods, Samsung, Bose, Sennheiser, Pixel Buds, realme, Xiaomi, 1MORE, TOZO, Jabra, Jieli, Baseus, Haylou, Shokz, JBL and Bowers & Wilkins.

How a module recognizes its earbuds:

- **Device ID record**: the maker's ID in the record decides.
- **No record**: earbuds count as the vendor's when they list a service that only that vendor's earbuds offer.
- **Chip maker's ID in the record**: for vivo, Sony, Nothing, Soundcore, Edifier, Sennheiser, realme and Xiaomi, the vendor's own service counts whatever maker the Device ID names (`Vendor::service_over_device_id`, `Vendor::claim`). OPPO goes by the Device ID whenever there is one.
- **No known ID**: only **Always** on Developer > Stream > Vendors turns on the codec switch for SoundPEATS, QCY and Moondrop. Their modules then check the device's own answers before any write.
- **Probe**: when neither the Device ID nor a service names a maker, noise control asks some makers' modules in turn (`probe.rs`). Each module sends one read that changes nothing, and continues only if the answer is in its maker's format.
- **Never the device name**, because the user can change it.

The core logs the Device ID on every connection (`vendor::device_id_text`, which marks a chip maker's ID), along with the makers whose own services the device lists (`vendor::makers_by_service`). Developer mode shows the Device ID on the Radio tab's device card (`RemoteChip.device_id`), so that users can report IDs that are not known yet.

Every module from Sony down in the table:

- runs only in developer mode, and has not been tried with real headphones
- uses the generic codec switch described below the table

These modules and Huawei's run only for a codec chosen in the profile, never for Auto.

| Vendor | Runs when | What the module does |
|:-------|:----------|:---------------------|
| **Huawei / Honor** | A profile asks for LDAC and the earbuds do not list it | Turns on the earbuds' "sound quality first" mode and connects again. If LDAC still does not appear, the module turns the mode off again on earbuds that had it off |
| **OPPO** | LHDC V5 streams (chosen or by Auto) | Asks the earbuds for Hi-Res once and reconnects once to read what they then list. The result is recorded with the device's codecs (`device_codecs.json`) until `device.forget_codecs` clears it. If Hi-Res brings nothing, the module turns it off again on earbuds that had it off |
| **vivo / iQOO** | Before the [LE Audio check](#le-audio-check), when the adapter can stream LE Audio. vivo's own service counts even when the Device ID names another maker (the TWS 5 Pro's names its chip maker, Bestechnic) | Turns on game mode, because the earbuds offer LE Audio only with it. If the check finds no LE Audio, the module turns game mode off again on earbuds that had it off. If the earbuds use LE Audio in BlueCaster, the module keeps game mode on |
| **Sony** | A profile asks for LDAC and the headphones do not list it | Sets the connection mode to sound quality priority and connects again, for up to 15 s, as headphones may restart for the change. If LDAC still does not appear, the module sets the earlier mode back |
| **Nothing / CMF** | A profile asks for LDAC or LHDC V5 and the earbuds do not list it | Sets the hi-res codec setting to that codec and connects again, for up to 15 s, as the earbuds may restart for the change. Models known to lack the codec are left alone. If the codec still does not appear, the module sets the earlier value back |
| **Soundcore** | A profile asks for LDAC and the earbuds do not list it | Turns on the earbuds' LDAC setting and reconnects, like the Sony module. If LDAC still does not appear, the module turns the setting off again. The last digits of the service UUID differ per model, so the module matches only the UUID prefix and opens the UUID listed in the earbuds' SDP records |
| **EarFun** | A profile asks for LDAC, aptX, aptX HD or aptX Adaptive and the earbuds do not list it | Reads the earbuds' codec setting over their serial port service and writes the value that makes them offer that codec (LDAC, or the aptX family). The earbuds restart for the change. As for Sony, the stream connects again, and the module sets the earlier value back if the codec still does not appear. Many devices have a serial port service, so a device that does not answer the read in EarFun's format gets no write |
| **Technics** | A profile asks for LDAC and the earbuds do not list it | Reads the model the earbuds report and continues only for known Technics models. The control service belongs to their chip maker, and other makers' earbuds use the same commands for other things. Then sets the connection mode to one with LDAC. The multipoint setting is only read: with three devices allowed, the module writes nothing |
| **Edifier** | A profile asks for LDAC and the headphones do not list it | Turns on the LDAC setting over Edifier's own service (or the serial port service), in either of Edifier's two packet formats. The headphones may then accept only LDAC, so the module turns the setting off again if LDAC does not appear |
| **Audio-Technica** | A profile asks for LDAC and the headphones do not list it | Sets the codec preference to LDAC on models built on a Realtek chip. If LDAC still does not appear, the module restores the earlier preference. On models with other chips, the module only reads |
| **UGREEN** | A profile asks for LDAC and the headphones do not list it | Turns on the Hi-Res setting over the serial port service, but only after a state read with a valid checksum. When the module sets the setting back, it turns dual connection and game mode on again if the headphones turned them off |
| **Cambridge Audio** | A profile asks for LDAC and the earbuds do not list it | Adds LDAC to the earbuds' list of enabled codecs under Cambridge Audio's own GAIA vendor id, after reading the list. Never removes a codec. Turning LDAC on turns multipoint off on these earbuds; the module does not write multipoint. When LDAC does not appear, the module removes only LDAC again |
| **FiiO** | A profile asks for LDAC, aptX, aptX HD or AAC and the receiver does not list it | FiiO Control turns off every codec that is not ticked, so the module adds the codec to the receiver's codec list. It never removes a codec, and puts the earlier list back if the codec still does not appear. Only receivers whose device type the module knows are changed; others are only read |
| **SoundPEATS** | A profile asks for LDAC and the earbuds do not list it. No known ID: **Always** only | Turns on the LDAC setting over the serial port service, but only when the firmware string the earbuds report has SoundPEATS' form. With multipoint on, the module writes nothing |
| **QCY** | A profile asks for LDAC and the earbuds do not list it. No known ID: **Always** only. Needs the adapter's LE side (LE Audio or hearing aids on) | Finds the earbuds by their LE advertisement, which carries their classic address, and turns on the LDAC setting over GATT |
| **Moondrop** | A profile asks for LDAC and the earbuds do not list it. No known ID: **Always** only | Turns on LDAC with the app's codec setting, but only when the earbuds' feature list has Moondrop's codec feature |

Developer > Stream > Vendors sets when each module runs (Auto, Always, Never) and offers the vendor's own options.

Newer modules plug into one generic step instead of code of their own in the stream: a `Vendor` entry with a `CodecSwitch` (the codecs its setting brings, `ask`, `set_back`). The stream asks the first maker whose switch covers the codec the profile chose, and records a codec that the setting did not bring, or that it had already (`switch_asked` in `device_codecs.json`), so that the headphones are not asked on every connection. A module marked `untested` runs only in developer mode.

#### LE Audio check for classic devices (`le_gatt_check`) {#le-audio-check}

Some earbuds support LE Audio but do not advertise it. If a classic device's pairing also gave BlueCaster LE keys, BlueCaster looks for LE Audio before the first stream starts:

- BlueCaster connects over LE and reads the GATT services. A device that lists PACS and ASCS gets an LE Audio side, saved with the classic one as one device.
- The result is recorded in `device_codecs.json`, so the check runs only once per pairing. A failed check is repeated on later connections, up to 3 times in all.

When the chosen codec falls back and the Device ID or the maker's own service names a maker whose app may hide that codec (`vendor::APP_HINTS`), Home shows which app to check while that stream plays. On other pages, the codec's warning mark names the app. The hint needs no vendor protocol and works for every user.

### Pairings (`link_keys`, `win-sys::bt_keys`)

- **Link keys** are stored in `link_keys.txt`.
- **Import from Windows**: when devices are added, the core can import the keys that Windows' Bluetooth stack stored for the adapter BlueCaster now uses.
  - `bluecaster-driver.exe windows-keys` reads them (one UAC prompt).
  - Keys BlueCaster already has are kept.
  - Imported audio devices are saved under their Windows names.
- **Developer mode** shows a device's link key and the SDP services the device lists.

#### Key file encryption

- The key files in `pairing\` (link keys, LE bonds, coordinated sets, LE keys taken from Windows, Windows' replaced keys) are encrypted for the Windows user with DPAPI (`win-sys::dpapi`).
- Other users cannot read them, and neither can another PC if the files are copied there.
- Plain-text files from earlier versions are read and rewritten encrypted.
- On Linux and macOS, BlueCaster encrypts these files with a key stored in the desktop keyring or the macOS Keychain (`os-host::secret_store`). On a Linux system without a keyring, the files stay in plain text, but only the user can read them.
- A file that cannot be decrypted is kept as `<name>.undecryptable`, and its devices are paired again.
- BlueCaster keeps BTstack's LE TLV itself (the `TlvFile` of `bt-store`, with the content `btstack_tlv_windows` wrote).
- `keys_for_windows.json`, which the elevated helper reads during a restore, stays plain text, because the helper may run as another administrator. The file is deleted when the helper exits.

### Audio Encoders

| Encoder | Library | Bitrate | Features |
|---------|---------|---------|----------|
| LHDC V5 | lhdcv5-enc (C port of the AOSP encoder) | 400/500/900/1000 kbps (Low/Medium/Medium-High/High), at most the sink's listed maximum, ABR 160–400 kbps | 16/24-bit, 5 ms frames, 2-byte media payload header, RTP header; low latency where the sink lists it (encodes every 10 ms instead of 20; with ABR off, adds the queue guard below) |
| LDAC | libldac (AOSP) | 330/660/990 kbps | High/Medium/Low (HQ/SQ/MQ) modes, ABR |
| aptX Adaptive | aptx-adaptive (pure-Rust encoder of AKS-Logic/aptx-adaptive-linux, MIT) | 427 kbps High, 265 kbps Low Latency (R2 sinks: 270); ABR steps down to 364/318 (R2: 270/204) | 48 kHz stereo (96 kHz in High when chosen, to an R2 sink that lists it: 646/340/255 kbps), 24-bit; one codec packet per media packet behind BlueCaster's own RTP header; ABR in High; Auto takes it after LHDC V5 and LDAC |
| Opus | libopus 1.6.1 | 256 kbps (stereo; mono half) | Android's A2DP Opus: 48 kHz, 20 ms frames (10 ms if the sink has only that), constrained VBR capped to the media payload, one frame per packet, 1-byte media payload header, RTP header |
| SSC | ssc-enc (open-source SSC encoder, built on libopus 1.1's CELT) | 192 kbps (96 kHz: 584); ABR steps down to 128/88 (96 kHz: 291/152); at most 128 to a sink without the unlimited flag | Samsung Scalable / Seamless Codec: 44.1/48 kHz 16-bit, 48 kHz 24-bit, 96 kHz 24-bit, stereo; 864-sample frames with a 4-byte header that states the bit rate; one frame per packet (two at 291 and 152 kbps), no media payload header, RTP header whose timestamp counts packets |
| aptX HD | libopenaptx | 529/576 kbps | 24-bit input, fixed rate, RTP header |
| aptX | libopenaptx | 352/384 kbps (44.1/48 kHz) | 16-bit stereo, no RTP header |
| aptX LL | libopenaptx | 352/384 kbps | ~32 ms latency, no RTP header, packets ≤ ~7.5 ms |
| AAC | fdk-aac | up to 256 kbps (at most the sink's listed bit rate) | AAC-LC, LATM transport |
| SBC XQ | the same SBC encoder | ~385/505/552 kbps | Dual channel, bitpool 47 / 43 at 44.1 / 48 kHz (High); only when the sink's SBC allows dual channel and a bitpool of at least 29 (the bitpool is then capped at the sink's maximum, as PipeWire); shares SBC's stream endpoint, media payload header and RTP header |
| SBC | Rust port of the Bluedroid encoder | up to ~345 kbps | Mandatory A2DP baseline; bit-exact with the C encoder (tested over all configurations) |
| FastStream | the same SBC encoder | 198/216 kbps (44.1/48 kHz) | CSR vendor codec, music direction only (no voice backchannel): SBC joint stereo bitpool 29, frames padded to 72 bytes, 3 per packet, no media payload header and no RTP header (as PipeWire); never chosen by Auto |
| LC3 | liblc3 | 32–124 kbps per channel | LE Audio: 16/24/32/48 kHz, 16-bit, 7.5 or 10 ms frames, one frame per channel, sent over isochronous channels without an RTP header |
| LC3 LL | the same LC3 encoder | 64–124 kbps per channel | The low-latency presets at 32/48 kHz: GMAP's if the headset supports GMAP, otherwise BAP's |
| Game Mode | le-game-codec | 328 kbps stereo, or 138 kbps per earbud | LE Audio, 48 kHz: 5 ms stereo frames, or 6.25 ms frames for each earbud; developer mode only, never chosen by Auto |

#### LHDC V5 queue guard

Applies when low latency is on and ABR is off.

- **Start**: the encoder starts at 500 kbps and steps up one level after every 10 calm seconds, until the first step down.
- **Step down**: while the send queue averages 12 packets or more over a second, the encoder steps down one level (1000, 900, then 500 kbps), at least 2 s apart.
- **Step up**: after a step down, the encoder waits for 20 calm seconds, then steps back up one level.
- **Back-off**: if a step up does not hold for 30 s, the wait doubles, up to 10 minutes. Once a step up holds, the wait is 20 s again.

#### LHDC V5 ABR

- **Stages**: Android's stages, 160 to 400 kbps (256 to 400 at 96 and 192 kHz).
- **Drop**: same as Android. Every 4 packets sent, if the average send queue is above 0, the bit rate drops to the lowest stage.
- **Stream start**: in the first 3 s of a stream, the bit rate drops only when the queue averages 4 packets or more.
- **Climb**: BlueCaster's own. Android waits 3000 packets per stage (about a minute). BlueCaster climbs one stage per 5 s of an empty queue.
- **Retry**: a stage where the queue backed up is retried after the same wait as SBC's: 10 s, doubled for each new stall there, up to 2 minutes.

#### Extended ABR

Developer mode, `abr_extended`.

- **LHDC V5**:
  - Gets more stages above 400 kbps at the encoder's rates (480 / 500, 900, 1000 kbps), capped by the sink's maximum and the MTU.
  - ABR still starts at 400 kbps.
  - Above 400 kbps, a queue that averages 12 packets or more over a second drops one stage, and the next drop waits 1 s.
  - Above 400 kbps, a climb tolerates up to 3 queued packets.
  - Shorter bursts are normal at these rates and do not count as a stall.
  - At 400 kbps and below, Android's drop to the lowest stage still applies.
- **LDAC**: keeps libldac's ABR and adds its own climb.
  - One step up the ladder (MQ, 396, 492 kbps, SQ, HQ) for each second the queue stays drained.
  - Remembers stalls the same way as SBC.

#### Encoder interface

- All encoders implement the `codec::Encoder` trait. An encoder states the PCM format and the number of frames one call consumes, and returns codec frames. To add a codec, see the [developer note](codec-dev).
- libopenaptx expects groups of 4 stereo samples as packed 24-bit little-endian PCM.
  - The aptX wrappers convert the 16-bit or 32-bit samples into that format.
  - Mono input is duplicated to both channels.

## Vendor Codec Information Elements

Non-standard codecs are registered as Vendor Specific in AVDTP:

| Codec | Vendor ID | Codec ID |
|-------|-----------|----------|
| LHDC V5 | Savitech (0x0000053A) | 0x4C35 |
| LDAC | Sony (0x0000012D) | 0x00AA |
| aptX Adaptive | Qualcomm (0x000000D7) | 0x00AD |
| Opus | Google (0x000000E0) | 0x0001 |
| aptX HD | Qualcomm (0x000000D7) | 0x0024 |
| aptX | APT (0x0000004F) | 0x0001 |
| aptX Low Latency | CSR (0x0000000A) or Qualcomm (0x000000D7) | 0x0002 |
| FastStream | CSR (0x0000000A) | 0x0001 |
| Opus 05 | The Linux Foundation (0x000005F1, PipeWire) | 0x1005 |
| SSC | Samsung (0x00000075) | 0x0103 |

AAC and SBC use standard A2DP codec IDs defined in the A2DP specification.

### Element sizes and layout

Codec information element sizes (including the 6-byte vendor/codec ID):

- **aptX**: 7 bytes (byte 6 = sample rate / channel mode)
- **aptX HD**: 11 bytes (byte 6 as aptX, plus 4 reserved bytes); stereo is required
- **aptX LL**: 8 bytes, or 17 bytes when the sink sets the extended ("new caps") flag.
  - BlueCaster registers one aptX LL endpoint and configures the stream with the vendor ID the sink used.
- **LHDC V5**: 11 bytes (Android `a2dp_vendor_lhdcv5_constants.h`). Stereo only.
  - Byte 6: sample rates (0x20 44.1k, 0x10 48k, 0x04 96k, 0x01 192k)
  - Byte 7: bit depth (0x04 16-bit, 0x02 24-bit) and the sink's min/max bit rate limits
  - Byte 8: codec sub-version (0x01 = V5 ver.1) and 0x10 = 5 ms frames
  - Bytes 9-10: optional features (low latency, lossless, JAS, AR, META)
  - BlueCaster asks for low latency (byte 9, 0x40) when low latency is on in the LHDC V5 settings and the sink lists it. BlueCaster offers none of the other features.
  - The sink's bit rate limits are echoed back in the configuration and applied to the encoder, as Android does.
  - Media packets carry a 2-byte payload header: frame count << 2 (latency bits 0) and a sequence number.
- **FastStream**: 8 bytes (PipeWire `a2dp_faststream_t`).
  - Byte 6: direction (0x01 sink = music, 0x02 source = voice)
  - Byte 7: low nibble the sink rates (0x2 44.1k, 0x1 48k), high nibble the source rate (0x2 16k)
  - BlueCaster offers and configures the music direction only.
- **Opus**: 7 bytes (Android `a2dp_vendor_opus_constants.h`).
  - Byte 6: bits 2..0 channel mode (0x01 mono, 0x02 stereo, 0x04 dual mono), bits 4..3 frame duration (0x08 10 ms, 0x10 20 ms), bit 7 48 kHz
  - BlueCaster offers mono and stereo, 10 and 20 ms, and configures 20 ms stereo (mono only for mono input to a sink that has it).
  - Media packets carry one Opus packet behind a 1-byte payload header (frame count 1 in the low 4 bits).
- **aptX Adaptive**: 40 bytes.
  - BTstack's capability event cuts the sink's codec information to 30 bytes, which still hold everything BlueCaster uses.
  - SET_CONFIGURATION: 48 kHz with source type 2 (host encoder: the sink times playback itself), stereo.
  - An R1 sink gets its own target-latency bytes back, with LL0 raised to at least 80 ms and a zero HQ latency replaced by 200 ms.
  - An R2 sink gets the source's own R2 block.

### RTP header

**RTP vs no RTP**:

| RTP header | Codecs |
|:-----------|:-------|
| 12-byte RTP header | LDAC, aptX HD, AAC, SBC, SBC XQ, LHDC V5, Opus |
| **Without** an RTP header (as Android and PipeWire do), so the whole L2CAP MTU is available for aptX frames | aptX, aptX LL, FastStream |
| BlueCaster's own 12-byte RTP header (BTstack adds none) | aptX Adaptive |

**aptX Adaptive** sends one codec packet per media packet behind BlueCaster's own RTP header:

- Payload type 96
- Sequence number +1 per packet
- Timestamp = the samples per channel in the packet (not a clock)
- SSRC = the sink's latency mode (0x000000A3 HQ, 0x000000A1 LL)
- The payload is byte-swapped in 16-bit words.
- HQ packets are 656 bytes (12 ms), LL packets 348 bytes (10 ms).

## Settings and Files

Everything is stored in the settings folder: `%APPDATA%\BlueCaster` on Windows, `~/.config/bluecaster` on Linux (or `$XDG_CONFIG_HOME/bluecaster`) and `~/Library/Application Support/BlueCaster` on macOS. The `BLUECASTER_CONFIG_DIR` environment variable selects a different folder.

| Path | Contents |
|:-----|:---------|
| `settings.json` | App settings, with a `schema_version`; unknown keys are kept |
| `ui-state.json` | Window state kept between starts: the update put off with **Later**, the **Show only supported codecs** choice and a dismissed notice |
| `profiles.json` | Profiles |
| `eq_presets.json` | The equalizer's saved presets, shared by every device |
| `devices\devices.txt` | Known devices |
| `devices\le_audio_devices.txt` | LE Audio: the LE Audio entries of the device list |
| `devices\play_record.json` | How long each device played without trouble per codec and adapter model, for the device report question; kept on the PC |
| `devices\le_audio_sets.txt` | LE Audio: the coordinated sets of the saved devices (member addresses only; both earbuds of a pair are one device) |
| `devices\device_codecs.json` | What each classic device offered when it last connected (and whether OPPO earbuds were asked for Hi-Res, whether the device was checked for LE Audio, and which codecs a maker's setting did not bring) |
| `pairing\link_keys.txt` | Link keys: headphones paired with v1 or 2.0.x reconnect without pairing again |
| `pairing\le_audio_bonds.tlv`, `pairing\le_audio_csip.txt` | LE Audio: LE bonds (with the GATT server's persistent CCC values) and coordinated sets |
| `pairing\windows_le_keys.txt`, `pairing\replaced_windows_keys.json` | LE keys taken from Windows until a stack adds them; Windows' keys that **Restore original driver** replaced |
| `adapters\adapter_caps.json` | What the stack learned about each adapter (LE Audio support, address, HCI version, Windows' name for it and, on Linux and macOS, its USB serial number) |
| `adapters\driver\<instance id>.json` | The previous driver of each adapter whose driver BlueCaster changed |
| `firmware\` | Firmware files (`*.bin`, `*.hcd`, `ibt-*`; Intel's also in `firmware\intel\`, as linux-firmware lays them out); files earlier versions kept loose in the settings folder are moved there |
| `logs\<YYYY-MM-DD>\core.log`, `ui.log`, `driver.log` | The logs of the core, the window and the driver helper, one folder per day (UTC); not masked |
| `hci_<date>_<time>.pklg` | HCI captures you start yourself (Diagnostics). Diagnostic bundles include only masked captures: no audio, addresses, names, pairing keys, or keyboard and mouse input |
| `logs\hci\*.pklg` | HCI captures: the flight recorder's, written when a stream fails or a connection is lost (the newest 10) |
| `logs\probe\` | Chip probe and chip script reports (the newest 10) |
| `logs\crash\` | Crash reports: a text file per crash, on Windows also a minidump (`*.dmp`) (the newest 5 per program) |
| `logs\bundles\*.zip` | Diagnostic bundles (the newest 3) |
| `backup\v1\` | A copy of the v1 settings, made once at the first v2 start |
| `backup\v2\` | A copy of the 2.0.x settings and pairings, made once at the first 3.0.0 start |
| `backup\profiles-before-codecs.json` | `profiles.json` as it was before the Codecs screen folded several profiles of a device into one (written once) |

### Other folders

- **Program folder**: `%LOCALAPPDATA%\BlueCaster\`. Holds the three programs, the uninstaller and `licenses\` (`licenses\README.txt`, `licenses\bluecaster\LICENSE...`, `licenses\third-party\...`).
- **Firmware download cache**: `%TEMP%\bluecaster-cache`.

### Upgrading from earlier versions

- Files from v1 and 2.0.x keep their formats.
- 2.0.x used `%APPDATA%\A2DPWB`. 3.0.0 renames that folder on its first start and sorts the files into the folders above.

## Build System

- **Cargo** builds the programs; they need no CMake.
  - Each `-sys` crate compiles its C library from the git submodule in `extern/` with MSVC in `build.rs`.
  - Only the developer tool `tools/a2dp_decode` is built with CMake.
- **TypeScript types** for third-party tools: `cargo test -p ipc export_bindings` generates TypeScript types of the IPC protocol from the Rust types into `crates/platform/ipc/bindings`.
- **Language files** (`app/lang/*.json`): the window and the core's tray menu both use them.
- **Release**: `installer/build-release.ps1` makes the installer (Inno Setup, `installer/BlueCaster.iss`), the portable zip, the symbols zip and the updater manifest. On macOS, `packaging/macos/build-bundle.sh` makes the app bundle and the `.dmg`. On Linux, `packaging/linux/build-deb.sh` makes two Debian packages: `bluecaster-core` with the core and its helper, and `bluecaster` with the window. A computer without a desktop needs only `bluecaster-core`. See [Building](building).

## Important Considerations

- **Adapter compatibility**: Realtek (best tested), CSR, Intel, Broadcom, MediaTek and others ([Verified Hardware](hardware)).
  - Realtek adapters, and Intel adapters in bootloader mode, need a firmware upload at startup.
  - The firmware of some adapters limits the achievable bit rate.
  - USB Bluetooth 5.0+ adapters generally work well for LDAC.
- **Second adapter recommended**: Keep the built-in Bluetooth for Windows and use a dedicated USB adapter for BlueCaster.
- **Auto codec selection priority** (by sound quality, issue #86): LHDC V5 > LDAC > aptX Adaptive > Opus > aptX HD > aptX > aptX LL > AAC > SBC XQ > SBC.
  - FastStream, Opus 05 and SSC are used only when chosen.
