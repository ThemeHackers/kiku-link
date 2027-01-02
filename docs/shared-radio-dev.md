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
   eight). Or turn on **Let Windows see all nearby peripherals**: then none has to be
   on the list (see [Unlisted peripherals](#unlisted-peripherals)).
3. Turn on **Share BLE peripherals with Windows**.
4. To use calls and headset microphones while sharing, turn on **Allow calls and
   headset microphones** (off by default, see [Voice links](#voice-links)).
5. Start a new classic connection and pair the peripherals in Windows Settings.

Windows can have up to three connections at a time, LE and classic combined
(`MAX_LINKS` in `hci-transport/src/shared/broker.rs`). Classic devices don't need to be
on the list: Windows finds and connects to them as usual (see
[Classic devices](#classic-devices)).

- **Turning the switch off** returns to ordinary audio, including LE Audio, on the
  next connection.
- **Turning developer mode off** turns sharing off and hides the section. The list
  and the switch are kept for when developer mode is on again.

The scan (`shared_radio.scan`) is a plain LE scan on the running stack, independent of
LE Audio. Beside a stream, it uses a short scan window. Peripherals with a
non-resolvable private address cannot be added: nothing tells whose it is. For
resolvable ones, see [Private addresses](#private-addresses).

### Effect on other features

- **LE Audio and hearing aids** stay off while sharing is set up (developer mode,
  sharing on, and peripherals listed or all of them visible to Windows).
  BlueCaster then runs a classic-only stack.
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
  kernel driver configuration. Version 0.9.8.0 or later is recommended. With these
  versions, BlueCaster attaches the controller in low-latency receive mode, because the
  default receive mode in 0.9.8.1 can cause a blue screen when a Bluetooth adapter is
  attached. Older versions also work, but have only one receive mode. While usbip-win2 is
  missing, **Install** below the switch downloads version 0.9.8.1 from its GitHub release,
  checks the file's SHA-256 and runs the setup silently (`app/src/core/src/usbip.rs`).
  Only the driver and the client are installed, and Windows asks for administrator rights first.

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
  loopback port (`shared/usbip.rs`). Once the adapter's public address
  is known and the adapter has passed the sharing check, BlueCaster runs
  `usbip.exe attach` to attach the controller in low-latency receive mode.
- **After a detach** (`shared/presenter/keep.rs`). Windows can detach the controller, for
  example when its driver restarts or when you run `usbip detach`. BlueCaster then attaches
  the controller again after 1 second. If Windows keeps detaching it, the pause doubles each time, up to 1 minute.
  Audio keeps playing in the meantime. To keep the controller detached, turn off sharing in
  BlueCaster.
- **Windows' commands.** The virtual controller answers Windows' initialization and
  settings itself (`shared/vhci.rs`). The broker sends everything that goes to the air to the adapter.
- **ACL buffers.** The broker keeps some of the adapter's data buffers for Windows (see
  [Data buffers](#data-buffers)).
- **LE connections** (`shared/broker/le.rs`). Windows asks for a connection to one
  peripheral, or to any on its accept list, and waits as long as it takes. The broker
  keeps the request and goes on scanning. When one of those peripherals advertises, the
  broker pauses the scan and has the adapter connect to the address it just heard. If
  that takes longer than 10 seconds (`ATTEMPT_MAX`), the broker cancels it and scans
  again. Windows sees one connection attempt.
- **When Windows resets or detaches the controller**, the broker ends Windows' links and
  connection attempts. Windows gets no further events about them, because a controller has no
  links after a reset. A new connection to the same device waits until the old link has ended.
- **Commands without an answer.** The broker sends the adapter only one command
  at a time, whether it comes from Windows or BlueCaster.
  - If an adapter does not answer a command within 3 seconds, the broker logs a warning and
    sends the next one. If the unanswered command came from Windows,
    Windows gets an error.
  - If BlueCaster's own stack repeats its HCI Reset, the broker sends the repeat to the
    adapter at once.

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

## Bluetooth stacks

Sharing works with both of BlueCaster's Bluetooth stacks: BTstack, the default on Windows, and BlueCaster's own Rust stack, which `BLUECASTER_STACK=rust` selects (see [the driver method note](driver-method-dev.md#direction)). The broker, the virtual controller and USB/IP are in `hci-transport`, below both stacks, so both use the same code. Each stack handles only three tasks itself:

| Task | BTstack (`bt-host`) | Own stack |
|:--|:--|:--|
| Run the firmware loader before the shared transport opens the adapter | `launch` in `lib.rs` | `load_alone` in `bt-stack/src/run.rs` |
| Turn on LE, and keep an LE scan running for Windows | `on_working` in `app.rs` | `scan_for_windows` in `bt-stack-host/src/le.rs` |
| Decide whether the chip needs any setup | `Controller` in `bt-hci/src/source.rs` | The same |

## Private addresses

Many LE peripherals change their address every few minutes. Only a device that has the
peripheral's identity key, which it hands over during pairing, can tell whose address it
is. `shared/broker/identities.rs` does this for Windows:

- Windows gives its controller the identity address and the key with LE Add Device To
  Resolving List (0x2027). The broker takes the command and recognizes the addresses in
  software. The adapter's own resolving list stays unused.
- From then on, all addresses made with that key are the same peripheral: on the list,
  on Windows' accept list and for connections. This also works after a restart, for a
  peripheral that was added by an address it no longer uses.
- While Windows has address resolution on (0x202D), it gets the identity address in
  advertising reports and connection events, marked as resolved where the format allows
  it. Otherwise it gets the address on the air.
- The keys stay in memory for as long as Windows keeps the device in its list. They are
  never written to a file, the log or the trace.

Nobody has checked yet whether Windows sends 0x2027 to this controller. The trace shows
it, by opcode only. If Windows doesn't send it, the broker cannot recognize a listed
peripheral once its address changes.

## Unlisted peripherals

By default, Windows sees only the LE peripherals on the list. With **Let Windows see all
nearby peripherals** on (`shared_radio_all` in the settings), it sees every LE device
that isn't BlueCaster's and can connect to it. The limit of three connections stays.
`shared/broker/nearby.rs` does this:

- **Reports.** A busy room can produce over a thousand advertising reports a second.
  Windows gets a new device's report at once, a known one's once a second, and at most
  50 a second in total (up to 100 in the first second of a scan). New devices have
  priority. The limit doesn't apply to listed peripherals. While Windows isn't scanning,
  it gets no reports of unlisted devices.
- **BlueCaster's devices** stay hidden: its audio devices, the ones it is connected to,
  and those it has a link key for that Windows doesn't. Windows' attempt to connect to one
  gets Unacceptable BD_ADDR (0x0F). BlueCaster's device is recognized by its public
  address only. If it advertises with a private address, Windows can see it.
- **Changing addresses** work even if Windows doesn't send 0x2027: Windows then gets the
  addresses on the air and can recognize its devices itself.
- **Diagnostics > Sharing** shows an unlisted device while it is connected.

In the emulator, about 1,400 reports a second beside an SBC stream left no gap of more
than 11 ms between audio packets. That measures the broker, not a real adapter's radio
time.

## Which adapters can share

This does not depend on a list of vendors. BlueCaster runs the same chip setup as for ordinary audio, then checks what the adapter reports.

### Chip setup

`service.rs` in the core fills in the chip settings for the shared adapter as if BlueCaster had that adapter to itself. The active Bluetooth stack then picks the firmware loader: BTstack in `bt-host/src/chip_setup.rs`, BlueCaster's own stack in `stack.rs` in the core. There are two cases:

- **A loader runs before HCI starts.** The loader opens the adapter directly, on the same link (WinUSB or BlueCaster's driver). When the loader is done, the adapter is closed and the shared transport opens it. If the loader fails, sharing does not start, and the error is the same as for ordinary audio.
- **The setup is part of HCI initialization** (BTstack only). The shared transport opens the adapter at once, and the setup commands go through the broker. BlueCaster's own stack has a loader for these chips too, so the first case applies to every chip that needs firmware.

An adapter that has just restarted with new firmware may be missing from USB for a moment. The shared transport keeps looking for the adapter for up to two seconds, but only if BlueCaster had it open before.

The table below applies to BTstack. All hardware tests so far used BTstack.

| Adapter family | What runs before sharing | Tested on hardware? |
|:--|:--|:--|
| Intel | Intel's firmware loader | Not tested on hardware |
| MediaTek MT79xx, MT7663 | MediaTek's firmware loader | Only the MT7922 (AMD RZ616, 0E8D:0616), with 3.2.0-beta.1.alpha.2 (2026-12-31, #983). See [Results on hardware](#results-on-hardware) |
| Qualcomm QCA61x4, QCA9377, WCN6855, WCN785x | Qualcomm's firmware loader | Not tested on hardware |
| Qualcomm Atheros AR30xx | The AR30xx firmware loader | Not tested on hardware |
| Realtek chips with firmware only in Realtek's Windows driver (RTL8852BD, RTL8852BT, RTL8922A) | The loader for those driver files | Not tested on hardware |
| Other Realtek chips (RTL8761B, RTL8852B and others) | Nothing. The firmware is loaded during HCI initialization, through the broker | Not tested on hardware |
| Broadcom with a patch in Broadcom's Windows driver | Broadcom's patch loader | Not tested on hardware |
| Broadcom with a `.hcd` file in the firmware folder | Nothing. The patch is loaded during HCI initialization, through the broker | Not tested on hardware |
| CSR, Barrot, Actions, Marvell | Nothing. These chips run the firmware already on them | Not tested on hardware |

"Not tested" means that this repository has no record of a sharing test on that family.

Workarounds for single chips also apply while sharing:

| Workaround | Where |
|:--|:--|
| MediaTek: running USB pipes are not cleared, ISO data uses interface 2 | `usb.rs`, which opens the adapter for the shared transport |
| No HCI Reset on close while a chip is in its bootloader | `usb.rs` |
| MediaTek: the ISO setup command after HCI initialization | `on_working` in `bt-host/src/app.rs` |
| Realtek: the check that the firmware is actually running | BTstack: `on_working` in `bt-host/src/app.rs`. Own stack: the loader, or `StackHost::start` if no loader ran |
| CSR8510 and ATS2851: commands that they list but do not support | BTstack: `btstack-sys/src/transport.rs`. Own stack: `start_engine` in `bt-stack/src/run.rs`. Both hide the commands from BlueCaster's stack only. The virtual controller tells Windows its own fixed list of commands |
| Channel map (AFH) and link policy | `bt-host` or `bt-stack-host`, above the transport |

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

### Results on hardware

A user tested a MediaTek MT7922 (AMD RZ616) on 2026-12-31 (#983), with BlueCaster
3.2.0-beta.1.alpha.2, WinUSB, Windows 11 Pro 26H2 (build 26300) and usbip-win2 0.9.8.1:

| What | Result |
| --- | --- |
| Windows accepts the shared adapter | Yes. Bluetooth is on, and **Add a device** searches |
| LDAC 990 kbps while sharing | Played for more than 10 minutes without dropped packets or send errors |
| Windows finds devices | Yes. A speaker in pairing mode appeared in **Add a device** |
| Windows connects to a classic device | The link came up once, but Windows ended it after half a minute. Windows logged one BTHUSB event 50, most likely for this link |
| Pairing, input from a peripheral, file transfer, voice links | Not tested |

With the earlier 3.2.0-beta.1, Windows did not accept the radio, because the virtual
controller left Inquiry unanswered.

**BTHUSB events** in Windows' System log:

- **Event 3** (a command timed out): the virtual controller left a command unanswered.
- **Event 5** (an HCI event of the wrong size): an answer was too short or too long. In the
  test above, the likely cause was Write Automatic Flush Timeout (0x0C28): the virtual
  controller answered with an error that lacked the connection handle.
- **Event 50** (a legacy connection refused): as far as we can tell, Windows refuses a device
  whose saved pairing does not count as Secure Simple Pairing (Windows policy
  `AllowLegacyCombinationLinkKeys`). Removing the device from Windows and pairing it again
  may help. Nobody has tried that yet.

**A device that Windows doesn't list.** In the same test, **Add a device** did not show the
speaker until it was in pairing mode, although the speaker was on the list. The capture shows
LE advertisements from the speaker all along, but they mark the speaker as not discoverable
(AD flags 0x00). The broker passes on every advertisement of a listed device while Windows scans,
and Windows decides what to show. In pairing mode, Windows probably found the speaker as a
classic device.

### Hardware checklist

For each adapter family:

1. Unplug the adapter and plug it in again, so that the chip loses its firmware. Turn sharing on and start classic audio.
2. Check in the log that the loader finished (or, for Realtek and `.hcd` files, that the firmware is running) before the section shows **Ready**.
3. Pair an LE mouse or keyboard in Windows. Use it for ten minutes while audio plays. Then send a file to a phone.
4. Stop and start audio again without unplugging the adapter. The loader should report that the firmware is already running.
5. Turn sharing off and check that ordinary audio works.

Also check these:

- **Qualcomm, AR30xx, Broadcom and Realtek driver files**: whether the adapter disconnects from USB after its loader runs, and whether the shared transport finds the adapter again.
- **Realtek RTL8761B and similar**: a cold start. With BTstack, the whole firmware goes through the broker. With BlueCaster's own stack, a loader runs first, and the adapter is then closed and opened again.
- **BlueCaster's own stack** (`BLUECASTER_STACK=rust`): the same steps again. This stack has never shared a real adapter.
- **CSR and older Broadcom**: which message appears on an adapter without LE. For adapters with LE, note the buffer counts in the log (`shared_radio`, "the adapter can be shared").
- **BlueCaster's own driver**: the same steps again, once a signed driver exists.

**With Allow calls and headset microphones off:**

1. Pair a headset with Windows through the shared adapter. Windows may show it as a call device. Opening its microphone must fail without disturbing the stream or the other devices.
2. Call a paired phone and choose the PC for the call audio, if the option is available. The audio must stay on the phone.

**With Allow calls and headset microphones on.** Save your work first. The usbip-win2 driver runs in the Windows kernel, so a driver error during a call can cause a blue screen. Check the usbip-win2 page for known problems with Bluetooth adapters, and run the tests above before these:

1. **BlueCaster alone:** turn on the microphone of BlueCaster's headset while Windows has no voice link. The log must show that the USB voice pipes start when the voice link opens and stop after it closes.
2. **Both directions:** a ten-minute call with a headset that Windows owns, first alone and then during BlueCaster's stream. Listen for gaps in the call and in the music. Test one headset with CVSD and one with mSBC.
3. **A call from the device:** a phone that opens the voice link itself.
4. **Conflicts:** turn on the microphone of BlueCaster's headset during a call in Windows, then try the reverse order. The first voice link must continue, and the second must work after the first has ended.
5. **Interruptions:** during a call, detach the virtual controller, turn off sharing or unplug the adapter. Try each one.
6. **Older adapters**, such as those from CSR: sharing must start, and the sound must play at the right speed.
7. **What Windows asks for:** capture the USB traffic of the virtual controller with USBPcap. Note the alternate setting that Windows selects for CVSD and for mSBC, the number and size of the packets in a request, and how many requests are pending at a time. Compare them with the values assumed in `shared/usbip/iso.rs`.

## Classic devices

Windows can search for classic devices, connect to them, pair with them and exchange data. The code is in `shared/broker/classic.rs`. The emulator tests it with a keyboard and mouse and with file transfers, both when Windows connects and when the device does. With Windows and a real adapter, only a single connection has been seen (see [Results on hardware](#results-on-hardware)).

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

**Connections that a device starts.** A paired keyboard connects by itself when a key is pressed, and a phone does so to send a file. `shared/broker/incoming.rs` decides who gets the Connection Request before either side hears of it. The first rule that fits applies:

| Device | Goes to |
| --- | --- |
| BlueCaster is connected or connecting to it, or it is a saved audio device | BlueCaster |
| Windows paired with it through the shared adapter, is connecting to it, or it is on the list of shared peripherals | Windows |
| BlueCaster has a link key for it | BlueCaster |
| Unknown, while Windows is both connectable and discoverable, as while its user adds a device | Windows |
| Any other | BlueCaster, as without sharing |

- The device's name and class play no part.
- The broker recognizes a pairing with Windows by the Link Key Notification that it passes on. It keeps up to 64 addresses in `devices\shared_radio_paired.txt`, without names or keys. It forgets a device when BlueCaster pairs with it, or when Windows says that it has no key for it.
- The broker turns a device of Windows' away while Windows takes no connections or has three already. BlueCaster doesn't get the device instead: it has no key for it, and the device might then delete its own.
- If the owner doesn't answer within 3 seconds, the broker turns the device away. The adapter would give up after about 5 seconds.
- The adapter stays the central of these links, whatever role Windows asks for. As a peripheral, it would have to follow the device's clock beside the audio's.
- Everything after the answer (role changes, pairing, encryption) goes by owner, as for connections that Windows starts.

**What other devices see.** The adapter has one set of these settings, and both sides write them. `shared/broker/on_air.rs` merges them. Windows always reads back its own values.

| Setting | On the air |
| --- | --- |
| Name | BlueCaster's |
| Class of device | BlueCaster's, with the service bits of both |
| Extended inquiry response | BlueCaster's, with the service UUIDs of Windows' that fit |
| Page scan, inquiry scan | On while either side wants them |
| Scan intervals, windows and types | The more responsive of the sides that scan, within the limits below |
| Service records (SDP) | Each side answers for itself, over its own links |

Windows' scans take airtime from audio, so they have limits. BlueCaster's own values are never changed.

| | Interval | Window | Interlaced |
| --- | --- | --- | --- |
| Nothing plays | 640 ms or longer | up to 22.5 ms | allowed |
| BlueCaster streams | 1.28 s or longer for page scan, 2.56 s for inquiry scan | up to 11.25 ms | no |

**Other settings that both sides write.**

- The automatic flush timeout (0x0C28) belongs to a single link. Windows can set it for its own classic links only, so BlueCaster's audio keeps its own value.
- The adapter's event masks (general and LE) also include the events that Windows' links need.
- The adapter's inquiry mode follows the side that is searching.
- Windows' event filter never reaches the adapter, where it would apply to BlueCaster's connections too. The virtual controller doesn't support it.
- Pairing uses the Secure Simple Pairing and Secure Connections settings that BlueCaster gave the adapter. Until Windows turns on Secure Connections, the broker reports keys and encryption as they would be without it.

## Voice links

A call needs a voice link (SCO or eSCO) in addition to the ordinary link to a headset or phone. With **Allow calls and headset microphones** on (`shared_radio_voice` in the settings), Windows and BlueCaster can both use voice links while sharing. The option is off by default because it has **only been tested in the emulator**, never with a real adapter or usbip-win2:

| Setup | Voice while sharing |
| --- | --- |
| Emulator, stand-in connected with `packets:` | Works in both directions, with the option on or off |
| Emulator, stand-in connected with `usbip:` | Works in both directions with the option on. With the option off, only BlueCaster can use voice |
| Windows with a real adapter, option on | Not tested yet. See [Voice over USB](#voice-over-usb) |
| Windows with a real adapter, option off | None. The broker tells Windows that the adapter has no voice buffers, and refuses voice links from Windows' devices |
| Linux with a real adapter | None. The connection to the real adapter carries no voice while sharing |

The rules are in `shared/broker/voice.rs`:

- **The owner of the device owns its voice link.** Only the owner is notified of the link, exchanges sound over it and can end it.
- **Only one side can use voice at a time.** The first side keeps voice until its last voice link ends. If the other side tries to open or accept a voice link, the broker returns status 0x0D, Limited Resources. If one of the other side's devices requests a voice link, the broker refuses it for the same reason.
- **Neither side can interrupt the other's call.** When the broker refuses BlueCaster, the headset stays in music mode and the stream continues.
- **A voice link that is still being set up counts too.** If no result arrives within 20 seconds, the broker stops waiting.
- **When Windows disconnects or resets its controller**, the broker ends Windows' voice links. BlueCaster can use voice once those links have ended.

Allowing one side at a time keeps the design simple. Voice links reserve airtime that the music needs. An adapter often has only a few voice buffers and supports only one voice format at a time over USB.

**Settings and buffers:**

- The adapter holds BlueCaster's voice setting. Windows reads back the setting it wrote. Each voice link opens with its own setting, so the two settings never conflict.
- In the emulator, the broker turns on voice flow control when BlueCaster starts, because this setting cannot be changed while a voice link is open. With a real adapter, the broker leaves the setting off, and the USB transport counts the packets instead. In both cases, the broker reports sent voice packets only to a side that turned on flow control itself.
- Voice has its own buffers in the adapter and does not use Windows' share of the [data buffers](#data-buffers). The broker drops voice packets from Windows that are too long, or that arrive while the voice buffers are full.
- The virtual controller does not support the Enhanced Setup and Accept commands. These commands could route the sound past the host.

### Voice over USB

USB carries sound in isochronous transfers: one packet for each 1 ms frame of the bus. With a real adapter, a call from Windows crosses USB twice, once at the virtual controller and once at the adapter.

**To the adapter** (`shared/voice_pipe.rs`, `usb.rs`):

- The shared radio opens the adapter with its isochronous interface. When a voice link starts or ends, the shared radio selects the alternate setting for the number of links and their format. This happens before either side is told about the link. The transfers themselves are the same as without sharing.
- The voice data of both sides is split into packets that fill three frames: 48 bytes for 16-bit samples, 24 bytes for mSBC.
- Up to eight voice packets can wait for the adapter. USB reports when a packet has been sent, and the shared radio then tells the packet's owner.
- Voice is not available on an adapter whose voice buffers are smaller than 48 bytes.

**To Windows** (`shared/usbip/iso.rs`):

- USB/IP has no clock. Windows sends its next request when it gets an answer, so the answers set the pace. The virtual controller keeps a steady 1 ms clock for each direction, and a late answer does not shift that clock.
- The clock for outgoing sound follows the adapter. It runs up to 1% faster when few packets wait at the adapter, and up to 1% slower when many do.
- A frame without voice data is answered with an empty packet, as on a real bus.
- The virtual controller refuses a request that has a wrong length or too many packets, but keeps the connection open. The connection ends only when the start of the next request cannot be found.

**Still unknown:** how usbip-win2 and Windows' Bluetooth driver time these transfers. The [hardware checklist](#hardware-checklist) lists what to check.

## Data buffers

The adapter has a fixed number of buffers for outgoing data (ACL). `shared/broker/credits.rs` splits them so that Windows' data cannot hold up audio:

- Windows' share is a quarter of the buffers, at least one and at most three. BlueCaster is told that the adapter has only the rest. With 8 buffers, Windows gets 2 and BlueCaster 6.
- An adapter with one buffer leaves none for Windows, so Windows cannot connect.
- A separate pool for LE (MediaTek) is split too: Windows gets one buffer of it.
- Windows never has more packets in the adapter than its share. The rest wait in the broker until the adapter reports a packet as sent, or the link ends.

Windows is told of four classic buffers of the adapter's own size, up to 1021 bytes. This keeps the next packets ready in the broker.

## Known limits

- The headset microphone and calls work while sharing only if **Allow calls and headset microphones** is on. This option has not been tested with a real adapter yet (see [Voice links](#voice-links)).
- Sharing starts only when an LE peripheral is listed or Windows may see all of them, even if only classic devices are used.
- Any program on this PC can connect to the USB/IP port and see that a virtual controller is there. Only the usbip-win2 driver can attach the controller. BlueCaster refuses all other programs.
- On Windows, BlueCaster attaches the virtual controller again after Windows detaches it. This has been tested only in the emulator, not with usbip-win2. On Linux, the controller comes back only when BlueCaster restarts its Bluetooth stack.
- The virtual controller's list of LE features and commands is fixed. An older adapter may refuse a request that Windows makes because of that list. Windows then gets the adapter's error.
- Outside the tested configuration: LE Audio sharing, and multiple physical adapters with identical USB IDs.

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

- **Kernel modules:** `hci_vhci` for the virtual controller, and `uhid` for LE keyboards and mice. On Ubuntu, both are in the package `linux-modules-extra`. If `/dev/vhci` is missing, run `sudo modprobe hci_vhci`. To load `hci_vhci` at every startup, copy `packaging/linux/modules-load-bluecaster.conf` to `/etc/modules-load.d/bluecaster.conf`.
- **Bluetooth service:** BlueZ must be running, and Bluetooth must be turned on. If the service does not use the virtual controller within 15 seconds, BlueCaster shows a message. The audio keeps playing.
- **Permission:** Only root can open `/dev/vhci`. Install BlueCaster's helper with the option `--share`:

  ```bash
  sudo sh packaging/linux/install-helper.sh --share
  ```

  If you installed the `bluecaster-core` Debian package, run this command instead. Run it again after each update.

  ```bash
  sudo sh /usr/libexec/bluecaster/allow-helper.sh --share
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

On Linux, the BlueCaster window has no settings for sharing yet. Quit BlueCaster, add these lines to `settings.json`, then start BlueCaster again:

```json
"debug_mode": true,
"dev_features": { "peripherals": true },
"shared_radio_enabled": true,
"shared_radio_adapter": "0A12:0001",
"shared_radio_peers": [{ "address": "XX:XX:XX:XX:XX:XX", "name": "Keyboard" }]
```

With `"shared_radio_all": true`, the system sees all LE peripherals nearby, and the list may be empty.

`shared_radio_adapter` is the adapter's USB ID or the name of its controller, such as `hci0`. After BlueCaster connects to the headphones, pair the peripherals in the system's Bluetooth settings.

### End-to-end test

The `share-linux` suite of [`bluecaster-emu-test`](emu-test-dev.md#linux-own-bluetooth) tests sharing with the real kernel and BlueZ. BlueCaster streams SBC to an emulated headset. Meanwhile, BlueZ pairs an emulated LE keyboard through the virtual controller. The test then compares the kernel's input events with the reports that the keyboard sent. Other cases cover a classic keyboard, a keyboard that reconnects, both ways to reach an adapter, a crash, and each missing requirement.

Run the suite in a virtual machine with `share_linux_test.sh`, because it starts its own Bluetooth service. This also works in WSL, even though the WSL kernel has no `hci_vhci` or `uhid`. You need root, `/dev/kvm`, QEMU, debug builds of `bluecaster-core` and `bluecaster-hci-open`, and release builds of the emulator:

```bash
cargo build -p bluecaster-core-exe -p bluecaster-hci-open
cargo build --release -p bluecaster-emu -p bluecaster-emu-headset -p bluecaster-emu-peer -p bluecaster-emu-test
sudo env ROOT=/path/to/system BUILD_DIR=/path/to/decoder tools/emu/share_linux_test.sh
```

`ROOT` is a folder with the files of a Linux system, including its kernel, modules and BlueZ. The default is the running system. You can also use an Ubuntu desktop image without installing it. Mount the image and its three `minimal*.squashfs` layers read-only, then combine the layers with a read-only overlay. The last run used Ubuntu 24.04.4 with kernel 6.17 and BlueZ 5.72.

Several cases also list which commands Linux sent to the virtual controller and whether any of them are unknown.

## macOS

BlueCaster cannot share its adapter with macOS, and no code for this exists yet. On macOS, the shared radio refuses to open with a real adapter. Two things are missing:

1. **Permission from Apple.** Only a program with an entitlement that Apple grants can create a virtual USB controller.
2. **A Bluetooth service that uses the virtual adapter.** In our tests on virtual Macs, macOS detected the USB device, but its Bluetooth service never opened it.

The second point matters most: without such a service, the entitlement would not help. Only a test on a real Mac can show whether one exists.

### Ways to present the adapter

| Method | What it requires | Result |
| --- | --- | --- |
| Virtual USB controller ([`IOUSBHostControllerInterface`](https://developer.apple.com/documentation/iousbhost/iousbhostcontrollerinterface), macOS 10.15 or later) | The entitlement `com.apple.developer.usb.host-controller-interface`, according to Apple's header. Without it: root, with System Integrity Protection (SIP) turned off | Creates the USB device, but Bluetooth does not use it (see [Test results](#macos-test-results)) |
| USB/IP client by another developer, such as [usbip-macos](https://github.com/karstx/usbip-macos) or [MacUSBIP](https://github.com/tarekwasfy01/MacUSBIP) | Nothing from Apple: their developers say that the signed releases have the entitlement. Using one would match how BlueCaster uses usbip-win2 on Windows | Uses the same Apple interface, so the same Bluetooth problem is expected. Not tried |
| DriverKit | [Entitlements from Apple](https://developer.apple.com/documentation/driverkit/requesting-entitlements-for-driverkit-development) | Not suitable. [USBDriverKit](https://developer.apple.com/documentation/usbdriverkit) is for drivers of USB devices. It has no class for a USB controller |
| Kernel extension | On Apple silicon, the user must [lower the security level in Recovery mode](https://developer.apple.com/documentation/apple-silicon/installing-a-custom-kernel-extension) | Ruled out: this is too much to ask of users |

### Test results {#macos-test-results}

On 2026-12-27, a temporary test program presented a USB Bluetooth adapter on GitHub's virtual Macs: macOS 15.8.3 and 26.7.3, each on Intel and Apple silicon. SIP is off on these machines. The program is not in the repository.

| Test | Result on all four |
| --- | --- |
| Create the controller as an ordinary user | Refused |
| Claim the entitlement without Apple's approval | macOS ends the program at launch |
| Create the controller as root | Works. The adapter appears in the list of USB devices |
| Restart the Bluetooth service (`bluetoothd`) with the adapter present | The service logs "HCI Transport is set to PCIE Skywalk". It sends no HCI command to the adapter |
| The same with a CSR ID (0A12:0001) or a Broadcom ID (0A5C:21E8) and the NVRAM setting below set to `always` | The same, but tested only on Intel (both macOS versions) |

**What this does not show:** a virtual Mac has no Bluetooth hardware, so a real Mac may behave differently. On Apple silicon, the service chose PCIe because it found no board ID. We expect the same on real Apple silicon Macs, but have not checked.

**Signs that external adapters may still work on some Macs:**

- macOS still seems to support external adapters from Broadcom (0A5C) and CSR (0A12). The virtual adapter would then need an ID that macOS accepts, not BlueCaster's own (1209:BC03).
- Sonnet's [manual](https://www.sonnettech.com/support/downloads/manuals/bt4m.pdf) for its CSR adapter lists macOS 10.12 to 14 and says "not compatible with macOS 15+".

### Keeping the real adapter

macOS uses one Bluetooth adapter at a time. According to Apple's retired [TN2295](https://developer.apple.com/library/archive/technotes/tn2295/_index.html) from 2012, macOS switches to an external adapter when one is plugged in. This command prevents the switch:

```bash
sudo nvram bluetoothHostControllerSwitchBehavior="never"
```

The setting applies to every external adapter, so it should also keep macOS from using the virtual one. Without the setting, macOS could take the real adapter before BlueCaster does, if macOS accepts the adapter's ID. Adapters with other IDs should stay free for BlueCaster. None of this has been tested on a real Mac.

If macOS did switch to the virtual adapter, it would stop using the Mac's built-in Bluetooth. Devices paired with the built-in adapter may then need to be paired again.

### Passing on input instead of the adapter

BlueCaster could connect to a keyboard or mouse itself and pass only its input to macOS:

| Method | What it requires | What works | What is lost |
| --- | --- | --- | --- |
| Virtual HID device ([Core HID](https://developer.apple.com/documentation/corehid/hidvirtualdevice), macOS 15 or later, or `IOHIDUserDevice`) | The entitlement `com.apple.developer.hid.virtual.device` from Apple | Keyboards, mice and other HID devices | File transfer, phones and all other Bluetooth features |
| [Karabiner's virtual keyboard and mouse](https://github.com/pqrs-org/Karabiner-DriverKit-VirtualHIDDevice) | Its driver, approved by the user, and a BlueCaster process that runs as root | Keyboards and mice | All of the above, plus game controllers |
| Input events ([`CGEvent`](https://developer.apple.com/documentation/coregraphics/cgevent/post(tap:))) | The user's permission under **Privacy & Security > Accessibility** | Keyboards and mice while the user is signed in | All of the above, and probably input on the sign-in screen |

None of these replaces sharing: macOS does not see a Bluetooth device, and pairing takes place in BlueCaster. Input events need no approval from Apple. They would fit BlueCaster's own keyboard and mouse support better than the shared radio. That support passes input only to Windows so far.

### Next test on a real Mac

This test needs a Mac with macOS 14 or later and a CSR adapter (0A12:0001). It needs no BlueCaster code, and SIP stays on.

1. Note the chipset and transport under **System Information > Bluetooth**.
2. Plug in the adapter and restart the Mac.
3. Check **System Information > Bluetooth** again. If nothing has changed, run `sudo nvram bluetoothHostControllerSwitchBehavior=always`, restart and check once more.
4. Remove the setting with `sudo nvram -d bluetoothHostControllerSwitchBehavior`.

If macOS never uses the real adapter, it is unlikely to use a virtual one, so sharing is not worth pursuing on that Mac. If macOS does use it, share the same adapter from a Linux computer with `usbipd` and attach it with one of the USB/IP clients above. If that works too, a `Presenter` for macOS is worth writing.

## Other operating systems

The emulated setup of the [debug peer](debug-peer.md) works on every system. To support another system, add a `Presenter` in `shared/presenter.rs`.

## Build and test

Sharing is part of the core and needs no build option.

**Without hardware:**

- The [debug peer](debug-peer.md) plays both the device (LE or classic) and Windows, and
  shows where the broker sent each packet. Its page also explains what sharing does
  not support yet.
- `cargo test -p hci-transport` covers the broker's routing, the virtual controller's
  answers, the USB/IP framing and the shared transport's open on both USB links.
- `cargo test -p bt-stack-host shared` runs BlueCaster's own stack on an in-memory
  shared USB adapter. The tests cover a loader, a stream and a call.
- To test sharing with BlueCaster's own stack on Windows, set `BLUECASTER_STACK=rust` and
  run the `peer` suite of [`bluecaster-emu-test`](emu-test-dev.md).

**On hardware**, you need:

- a controller on WinUSB (or on BlueCaster's own driver, once a signed driver exists)
- firmware for the controller
- a classic audio receiver, a BLE peripheral and a classic keyboard or phone

Verify the chosen audio codec in BlueCaster, read actual peripheral input in Windows
and send a file to the phone. Validate cold startup, disconnect/reconnect and disabling
sharing separately.
