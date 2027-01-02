---
title: Debug peer (developer note)
layout: default
nav_exclude: true
english_only: true
---

# Debug peer (developer note)

The debug peer lets you test **Share with Windows** and BlueCaster's own
keyboard and mouse support without any Bluetooth hardware. You control both
ends with commands:

- The **device** acts as a keyboard, a mouse or a file transfer partner.
- The **stand-in for Windows** replaces Windows' Bluetooth stack. It finds the
  device, pairs with it and uses it through BlueCaster.

`bluecaster-emu-peer` plays both ends. The virtual adapters come from
[`bluecaster-emu`](virtual-controller-dev.md).

Both ends log every message with a timestamp. BlueCaster's broker shares the
adapter between BlueCaster and Windows, and logs where each packet went. If
input gets lost, the three logs show where.

{: .warning }
Everything here has been tested on the virtual link only. The peer has not run
on a real adapter or a second PC yet.

## Testing Share with Windows

```mermaid
flowchart LR
    dev["Device<br>(debug peer)"] <--> ad["Emulated<br>adapter"]
    ad <--> core["BlueCaster<br>(broker)"]
    core <--> vc["Virtual<br>controller"]
    vc <--> win["Stand-in for Windows<br>(debug peer)"]
```

Build the programs. `--shared-radio-emu` works only in debug builds, so build
BlueCaster without `--release`:

```
cargo build -p bluecaster-core-exe -p bluecaster-emu -p bluecaster-emu-headset -p bluecaster-emu-peer -p bluecaster-emu-test
```

Then run the tests:

```
target/debug/bluecaster-emu-test "share-*" --bluecaster target/debug/bluecaster-core.exe
```

To try things by hand, run the programs in `target/debug`:

1. Start two virtual adapters, one for BlueCaster and one for the device:

   ```
   bluecaster-emu --controller 9001 00:A2:D0:00:00:01 --le --controller 9003 00:A2:D0:00:00:20 --le
   ```

2. Start the device:

   ```
   bluecaster-emu-peer --transport tcp:127.0.0.1:9003 --pc 00:A2:D0:00:00:01
   ```

3. Create a folder with this `settings.json`. The adapter ID can be any value,
   because BlueCaster never opens that adapter in this setup.

   ```json
   {"debug_mode": true, "dev_features": {"peripherals": true}, "shared_radio_enabled": true,
    "shared_radio_adapter": "1209:0001",
    "shared_radio_peers": [{"address": "00:A2:D0:00:00:20", "name": ""}]}
   ```

4. Set `BLUECASTER_CONFIG_DIR` to that folder and start BlueCaster:

   ```
   bluecaster-core --cli --hci-tcp 127.0.0.1:9001 --shared-radio-emu 9002 --shared-radio-trace broker.jsonl --scan 600
   ```

5. Start the stand-in for Windows:

   ```
   bluecaster-emu-peer --transport usbip:127.0.0.1:9002 --control-port 9022 --broker-trace broker.jsonl
   ```

6. Run a scenario:

   ```
   bluecaster-emu-scenario --connect device=127.0.0.1:9021 --connect windows=127.0.0.1:9022 tools/emu/peer/scenarios/share-typing.json
   ```

This setup does not affect Windows on your PC. BlueCaster offers the virtual
controller only to the stand-in and never attaches it to Windows.
`--shared-radio-emu` works only in debug builds and requires `--hci-tcp`. On Linux,
`--shared-radio-emu system` gives the virtual controller to the system itself
(see [the sharing note](shared-radio-dev.md#linux)). With a
real adapter, still only Windows' driver can use the virtual controller.

To test voice links, add `--sco-buffers 60 8` to each adapter of `bluecaster-emu` and
choose one of these connections:

- **As on Windows:** set `"shared_radio_voice": true` in `settings.json`. Voice then
  goes through the isochronous interface of the virtual USB controller.
- **As on Linux:** start BlueCaster with `--shared-radio-emu packets:9002` and the
  stand-in with `--transport packets:127.0.0.1:9002`. The two then exchange whole
  Bluetooth packets, as with `/dev/vhci`.

### The broker's log

The `broker` command shows what the broker did with each packet:

```
bluecaster-emu-scenario --connect 127.0.0.1:9022 --command '{"cmd": "broker", "source": "windows", "limit": 20}'
```

| Field | Meaning |
| --- | --- |
| `from` | Who sent the packet: `windows`, `bluecaster` or `controller`. `broker` means the broker acted on its own. |
| `out` | What the broker sent in response, and to whom |
| `virtual_controller` | The packet stopped at the virtual controller, which `answered` or gave `no answer` |

An entry can also have `decisions`: what the broker decided on its own, such as
shortening a search. In data confirmations, `completed` lists each handle and
the number of packets sent on it.

The reply also includes the number of packets per direction, refused commands
and unanswered commands. The log contains command and event codes, handles,
status codes and lengths, but never addresses, keys or packet contents.

### What works in emulation

- The stand-in's scan finds a listed LE device with both the legacy and the
  extended scan commands.
- The stand-in can connect, pair without a number and read the keyboard's
  description.
- Every key, mouse and media report arrives unchanged and in order. Keyboard
  light changes reach the device.
- After being switched off, a device reconnects through the accept list with the
  keys from its first pairing.
- Devices with a public or a static random address work.
- The stand-in finds a classic keyboard and mouse with an inquiry, pairs with it
  and receives every report unchanged. It can connect again after the link
  drops.
- The stand-in sends files of up to 400 kB to a classic device, and they arrive
  unchanged. The stand-in never uses more than its share of the adapter's buffers.
- LE input, classic input and file transfers also work while BlueCaster streams
  SBC to a headset. The stream does not restart.
- The stand-in cannot connect to the headset that BlueCaster uses. It gets status
  0x0F, and the stream continues.
- A classic device can connect by itself. A keyboard paired with the stand-in
  reaches the stand-in, and its reports arrive. A device that nobody knows
  reaches BlueCaster, or the stand-in while that can be found by an inquiry.
  BlueCaster's own headset always reaches BlueCaster.
- An inquiry finds the PC while the stand-in is discoverable, under BlueCaster's
  name and with the services of both. The device can then send a file to the
  stand-in.
- Voice links work in both directions, over `packets:` or, with `shared_radio_voice` on, over USB/IP. The stand-in
  can open a voice link to a hands-free headset, and a phone can open one to the stand-in.
  No sound is lost in either direction, even while BlueCaster streams to another headset.
- BlueCaster and the stand-in cannot use voice at the same time. The broker refuses
  whichever asks second. The first voice link and BlueCaster's stream continue.

The basic path through the broker therefore works. If a device fails
on a real PC, first check what the emulation leaves out: Windows' own Bluetooth
driver, usbip-win2, the adapter's firmware and radio timing.

### What does not work, and why

**Voice on a real PC.** Voice links with a real adapter are off by default and have only
been tested in the emulator (see [Voice links](shared-radio-dev.md#voice-links)).

Windows sees LE devices that aren't on BlueCaster's list only when **Let Windows see all
nearby peripherals** is on (`shared_radio_all` in the settings).

### Commands the virtual controller does not support

A host that gets no answer waits until the command times out. An unanswered
Inquiry caused #983. The virtual controller therefore answers every command, and
`share-gaps` checks some of these answers. The one exception is Host Number Of
Completed Packets (0x0C35), which the Bluetooth specification leaves unanswered.

- Commands the controller does not support get the error Unknown HCI Command
  (0x01). BlueCaster's log then says `is not supported`.
- The list of supported commands no longer includes 0x0420, 0x2014, 0x201D,
  0x201E, 0x201F, 0x2033 and 0x2034. They used to be listed, but were never
  answered.
- An error for a command about a link or a device also names the connection handle or
  address. Windows discards a shorter answer and logs BTHUSB event 5.

On the one PC tested so far (#983), Windows sent only one unsupported command: Write
Automatic Flush Timeout (0x0C28), for a classic link. The virtual controller now supports
it.

## Testing BlueCaster's own keyboard and mouse support

In this setup, BlueCaster acts as the PC that uses the keyboard. The test also works
on Linux and macOS, because BlueCaster only decodes and counts the input here. Using
a real keyboard or mouse still requires Windows.

Start the virtual adapters and the device as in steps 1 and 2 above. The device
prints `READY` and waits. Run a scenario in another terminal. The scenario waits
up to 30 seconds for BlueCaster:

```
bluecaster-emu-scenario tools/emu/peer/scenarios/typing.json
```

Then start BlueCaster:

```
bluecaster-core --cli --hci-tcp 127.0.0.1:9001 --hid-test 20 --hid-device 00:A2:D0:00:00:20
```

You can also send a single command:

```
bluecaster-emu-scenario --command '{"cmd": "state"}'
```

On the virtual link, the peer never types on your PC. With `--hci-tcp`,
BlueCaster only decodes and counts the input, even if keyboards and mice are
turned on in the settings.

### `bluecaster-emu-peer` options

| Option | Meaning |
| --- | --- |
| `--transport SPEC` | `tcp:HOST:PORT` for an adapter of `bluecaster-emu`, `usbip:HOST:PORT` for the stand-in for Windows, `packets:HOST:PORT` for a stand-in without USB, as on Linux, or `usb:ADAPTER` for a [real adapter](#using-a-real-adapter-or-a-second-pc) |
| `--firmware-dir DIR` | Folder with the [firmware](#adapter-firmware) for a real adapter (default: BlueCaster's own firmware folder) |
| `--pc` | Bluetooth address of the PC under test. Commands without an `address` use it. |
| `--name`, `--le-name` | The names other devices see, over classic Bluetooth and over LE |
| `--pairing` | `just-works` (default), `keyboard`, or `passkey` for a keyboard on which you type a number |
| `--control-port` | Port for commands (default 9021, `0` picks a free port) |
| `--listen` | Address for commands (default `127.0.0.1`). Any other address needs a token. |
| `--token` | The token clients must send. The variable `BLUECASTER_PEER_TOKEN` does the same. |
| `--files DIR` | The only folder the peer reads files from and saves files to (default `tools/emu/out/debug-peer`) |
| `--keys FILE` | Keeps the pairing keys in a file, so the peer stays paired after a restart |
| `--capture FILE` | Records the peer's Bluetooth traffic |
| `--broker-trace FILE` | The file BlueCaster writes with `--shared-radio-trace`, for the `broker` command |

The peer gets its Bluetooth address from the adapter.

## Commands

Send one JSON object per line over TCP. Every request gets one reply with the
same `id`. Events can arrive at any time between replies.

```
-> {"id": 1, "cmd": "type", "text": "Hi"}
<- {"id": 1, "ok": true, "result": {"role": "hid", "reports": ["01 02 00 0b 00 00 00 00 00", ...]}}
<- {"event": "disconnected", "seq": 9, "time": 1798076170.01, "address": "...", "transport": "classic", "reason": "0x13"}
```

A command that fails returns `"ok": false` and an `error` message. The peer runs
input commands one at a time. Other commands can run in parallel, so you can
send `drop` while the peer is typing a long text.

| Command | Arguments | What it does |
| --- | --- | --- |
| `start_role` | `role`, `le_address` | Starts a role: `hid` (classic keyboard and mouse), `hogp` (LE keyboard and
mouse), `gamepad` (classic) or `le-gamepad`. The LE address is `public`, `static` or `private` (changes each time). |
| `stop_role` | `role` | Stops that role |
| `crowd` | `devices`, `seconds` | Advertises `devices` LE devices in turn, as fast as possible. The event `crowd_done` marks the end. |
| `connect` | `address`, `encrypt`, `connect_timeout` | Connects the classic device to a PC. An LE keyboard waits for the PC instead. The peer encrypts the link first if possible. With `encrypt` set to `true`, the
command fails if the link is not encrypted. |
| `disconnect` | `address`, `transport`, `may_be_gone` | Closes the channels, then the link. With `may_be_gone`, it is not an error if no link is left. |
| `drop` | `address`, `transport`, `stay_away` | Ends the link immediately, even with keys held. With `stay_away`, the peer cannot be reached until the next `start_role`. |
| `type` | `text` or `keys`, `gap` | Presses and releases each key |
| `key_down`, `key_up` | `key` | Holds or releases a key. `key_up` without a key releases all of them. |
| `mouse_move` | `dx`, `dy`, `steps`, `gap` | Moves the pointer |
| `mouse_button` | `button`, `action` | `left`, `right`, `middle`, `back` or `forward`; `click`, `down` or `up` |
| `mouse_wheel` | `delta` | Turns the wheel. Positive values scroll up. |
| `consumer` | `key`, `action` | `volume_up`, `volume_down`, `mute` or `play_pause` |
| `gamepad` | `buttons`, `hat`, `left`, `right`, `triggers` | Sets the state of the gamepad. Anything left out is released. |
| `enter_passkey` | `passkey` | Types the number BlueCaster shows. The peer sends the event `passkey_wanted` first. |
| `report` | `hex` | Sends any input report, starting with the report ID |
| `serve` | `dir`, `max_size`, `max_packet` | Starts receiving files |
| `stop_serve` | | Stops receiving files |
| `set_scan` | `connectable`, `discoverable` | Sets whether the peer accepts classic connections and can be found. Without arguments, both follow the roles and `serve`. |
| `push` | `address`, `name`, `type`, and one of `path`, `text`, `base64`, `size`; `abort_after` | Sends a file. `size` sends generated data of that many bytes. `abort_after` cancels the transfer after that many bytes. |
| `files` | | Lists the received files with size and SHA-256 |
| `state` | | Shows the roles, the links, the keys held and the next private LE address (`private_address`) |
| `log` | `since`, `dir`, `kind`, `limit` | Returns everything the peer sent, received and noticed |
| `received` | `since` | Returns only what the peer received |
| `scan` | `seconds`, `legacy` | Lists the LE devices nearby |
| `set_resolving` | `on` | Gives the virtual controller the keys of paired LE devices, so that it recognizes them when their address changes. Off by default: the stand-in then recognizes the devices itself |
| `inquire` | `seconds` | Lists the classic devices nearby, with their class and services |
| `open_classic_hid` | `address`, `connect_timeout` | Connects to a classic keyboard or mouse, pairs with it and receives its input. From then on, a keyboard or mouse can also start the connection. |
| `le_connect` | `address`, `address_type`, `accept_list`, `connect_timeout` | Connects to an LE device. With `accept_list`, waits for the device as Windows waits for a paired one. |
| `pair`, `encrypt` | `address` | Pairs with an LE device, or encrypts the link with the keys of an earlier pairing |
| `open_hid` | `address` | Reads the description of an LE keyboard or mouse and turns on its reports |
| `set_lights` | `address`, `lights` | Sets the keyboard lights, for example `["caps_lock"]` |
| `voice_take` | `on`, `tone` | Accepts voice links from other devices and sends them a tone |
| `voice_open` | `address`, `tone`, `connect_timeout` | Opens a voice link and sends a tone. Connects to the device and pairs first if needed. |
| `voice_listen` | `tone`, `seconds` | Listens to the voice link and reports whether the tone arrives (`tone_ok`). Also returns the number of packets received, damaged and sent. |
| `voice_close` | | Ends the voice link. The classic link stays connected. |
| `broker` | `since`, `source`, `opcode`, `limit`, `count_only` | Shows the broker's log |
| `broker_wait` | `to`, `event`, `opcode`, `status`, `count`, `seconds` | Waits until the broker has sent `count` matching packets, counted from the start of the log |
| `hci` | `hex`, `answer_timeout` | Sends a raw command to the virtual controller |
| `help` | | Lists every command with its arguments |
| `quit` | | Shuts down the peer |

Notes on the arguments:

- Input commands also accept `role`, required only when two roles are ready.
- `hid` and `gamepad` cannot run at the same time.
- A gamepad has 16 buttons. `hat` is a direction from 0 (up) clockwise to 7.
  `left` and `right` are the sticks.
  Each takes two values from -127 to 127. `triggers` takes two values from 0 to 255.
- A key is a character, a name such as `enter` or `f5`, a combination such as
  `ctrl+shift+a`, or a usage number such as `0x04`.
- The peer types like a US keyboard. If Windows uses another layout, some
  characters come out differently.
- `tone` is a frequency in Hz, a multiple of 50 from 100 to 3950. The default is 1000.
  Voice links use CVSD. The peer sends no Hands-Free commands.
- Every input command returns the exact reports sent, so a test can compare
  them with what BlueCaster passed on.
- The other file options are `max_packet`, `encrypt`, `channel` and
  `connect_timeout`.

### Events

| Event | When |
| --- | --- |
| `connected`, `disconnected` | A link starts or ends |
| `encrypted`, `paired`, `pairing_failed` | The security of a link changes |
| `ready` | The PC can receive input from this role |
| `output_report` | The PC sent a report, such as the keyboard lights |
| `input_report` | A report arrived at the stand-in for Windows |
| `file_received` | A file arrived completely |
| `file_refused`, `file_aborted`, `obex_error` | A file did not arrive, with the reason |
| `file_sent`, `file_not_sent` | A `push` ended |
| `voice_asked` | Another device requested a voice link. `taken` shows whether the peer accepted the link. |
| `voice_up`, `voice_down`, `voice_failed` | A voice link started, ended or could not be opened |

{: .note }
When the peer opens the connection, BlueCaster reads the peer's description
after `ready`. Wait two seconds before sending input, or the input is lost.

### Received files

- The peer keeps only the last part of a file name and replaces characters
  that Windows does not allow.
- The peer never overwrites an existing file. The new file is named `name (1)`.
- The peer deletes incomplete files.
- The peer refuses files over `max_size` (64 MB by default).

## Scenarios

A scenario is a JSON file with a list of steps. The scenario stops at the first
step that fails. `tools/emu/peer/scenarios/` has examples.

```json
{
  "description": "Types a line and checks the keyboard lights",
  "steps": [
    {"do": "start_role", "role": "hid"},
    {"do": "connect", "connect_timeout": 30},
    {"wait": "ready", "timeout": 10},
    {"sleep": 2},
    {"do": "type", "text": "hello\n", "save": "typed"},
    {"do": "key_down", "key": "capslock", "expect": {"reports": ["01 00 00 39 00 00 00 00 00"]}},
    {"do": "key_up"},
    {"wait": "output_report", "match": {"lights": ["caps_lock"]}, "timeout": 5}
  ]
}
```

In this example, the last step needs a PC that really receives the input. On
the virtual link, Caps Lock never changes.

| Step | What it does |
| --- | --- |
| `do` | Runs a command. `expect` lists what the result must contain. `expect_error` is part of the error the command must return. |
| `wait` | Waits for an event. `match` lists what the event must contain. An event that arrived earlier counts too, but only once. |
| `sleep` | Waits a number of seconds |

- `save` stores a result for later steps, for example `"${typed.role}"`.
- `timeout` sets how many seconds to wait for a command or an event.
- To use several peers, list their names in `peers` and add `peer` to each step.
  See `push.json`.

## File transfer between two peers

BlueCaster cannot transfer files yet. For now, two peers can test each other.
The second peer takes BlueCaster's place on the virtual link:

```
bluecaster-emu --controller 9001 00:A2:D0:00:00:01 --le --controller 9003 00:A2:D0:00:00:20 --le
bluecaster-emu-peer --transport tcp:127.0.0.1:9003 --control-port 9021
bluecaster-emu-peer --transport tcp:127.0.0.1:9001 --control-port 9022
bluecaster-emu-scenario --connect receiver=127.0.0.1:9021 --connect sender=127.0.0.1:9022 tools/emu/peer/scenarios/push.json
```

The peers use the Object Push Profile, the standard way to send a file over
classic Bluetooth.

## Using a real adapter or a second PC

With `--transport usb:0`, the peer uses the first Bluetooth adapter on USB. The
second adapter is `usb:1`. You can also give the adapter's USB ID, for example
`usb:0a12:0001`. Many adapters need firmware, which the peer
[loads itself](#adapter-firmware).

{: .warning }
These steps are untested. The USB transport and the firmware download have only
been tested with an emulated USB adapter on Linux.

1. On the second PC, install the WinUSB driver for a spare Bluetooth adapter.
   Windows can no longer use that adapter afterwards.
2. Choose a random token of at least 12 characters and set it on both PCs:

   ```
   $env:BLUECASTER_PEER_TOKEN = '<token>'
   ```

3. Start the peer on the second PC, using that PC's IP address:

   ```
   bluecaster-emu-peer --transport usb:0 --listen 192.168.1.20 --keys peer-keys.json
   ```

   If the adapter needs firmware, copy the files to the second PC first and add
   `--firmware-dir`.

4. Allow the control port through the second PC's firewall.
5. Send commands from the PC you are testing:

   ```
   bluecaster-emu-scenario --connect 192.168.1.20:9021 my-scenario.json
   ```

In this setup, set `address` in `connect` and `push` to the Bluetooth address of
the PC you are testing.

{: .warning }
On a real adapter, BlueCaster passes the peer's input to Windows. The peer then
really types and clicks on the PC you are testing.

The token stops other people on the network from sending commands. The
connection is not encrypted, so use the peer only on a network you trust.

### Adapter firmware

Many adapters lose their firmware when they lose power. The peer uses the same
firmware loaders as BlueCaster and loads the firmware before it starts. If the
firmware is already running, the peer skips this step.

The peer never downloads files from the internet. It looks for them in this order:

1. The folder in `--firmware-dir`, or its subfolder for the chip's maker. Without
   the option, the peer uses BlueCaster's firmware folder:
   `%APPDATA%\BlueCaster\firmware` on Windows, `~/.config/bluecaster/firmware` on
   Linux.
2. On Windows, the chip maker's Bluetooth driver, if it is installed.
3. On Linux, `/lib/firmware`, including compressed files (`.zst`, `.xz`).

If BlueCaster runs as a service, its firmware folder is
`%ProgramData%\BlueCaster\firmware`. In that case, specify the folder with
`--firmware-dir`.

| Chip | Firmware files | Subfolder |
| --- | --- | --- |
| Realtek, such as RTL8761B | `rtl8761bu_fw.bin` and `rtl8761bu_config.bin`. Other chips use different file names. | `rtl_bt` |
| Realtek RTL8852BD, and on Windows also RTL8922A and RTL8852BT | The files from Realtek's Windows driver, such as `rtl8922a_mp_chip_new.dat` | `realtek` |
| Intel | `ibt-*.sfi` and `ibt-*.ddc` | `intel` |
| MediaTek MT79xx | `BT_RAM_CODE_*.bin` | `mediatek` |
| Qualcomm QCA61x4, QCA9377, WCN6855, WCN785x | `rampatch_usb_*.bin` and `nvm_usb_*.bin` | `qca` |
| Qualcomm Atheros AR30xx | `AthrBT_0x*.dfu` and `ramps_0x*.dfu` | `qca` |
| Broadcom | The `.hex` file from Broadcom's Windows driver. If the file is missing, the adapter runs unpatched. The peer does not read `.hcd` files. | `brcm` |

[Adding Chip Support](chip-support.md) lists the supported chips.

These adapters do not get firmware from the peer:

- CSR, Barrot and Actions chips and the RTL8761C do not need any.
- The RTL8922D, the RTL8822E and older MediaTek chips have no loader in BlueCaster.
  The peer shows a warning and tries to start anyway.
- On Marvell chips, the Wi-Fi driver loads the firmware.

If a required file is missing, the peer stops and names the file:

```
usb:0: Realtek firmware: rtl8761bu_fw.bin is missing. Put rtl8761bu_fw.bin from linux-firmware (rtl_bt/) in the firmware folder (--firmware-dir)
```

Some adapters disconnect from USB when their firmware starts. The peer waits up to
15 seconds and reopens the adapter on the same USB port. On Windows, this
requires WinUSB for the reconnected adapter too, even if its USB ID has changed.

### Checking an adapter

Use a spare USB adapter, with BlueCaster closed or using a different adapter.

1. Unplug the adapter and plug it back in, so that it starts without firmware.
2. Start the peer with an empty folder:

   ```
   bluecaster-emu-peer --transport usb:0 --firmware-dir empty
   ```

   The peer should name the missing file. If the firmware loads instead, the
   file came from an installed driver or from `/lib/firmware`.
3. Put the file in a folder and start the peer with that folder. The output should
   end like this:

   ```
   adapter: Realtek firmware: rtl8761bu_fw.bin loaded
   READY usb:0 control=127.0.0.1:9021 address=...
   ```

4. Send `quit` and start the peer again. The output should now say `already running`.
5. Pair the peer with another device and [send some input or a file](#commands).
   This shows that the firmware works.
6. If a step fails, unplug the adapter before you try again. Note the adapter's USB
   ID and every line that starts with `adapter:`.

On Linux, the kernel driver usually loads the firmware first, so the peer
reports `already running`. To test the download, unload the `btusb` module before
you plug in the adapter.

## Tests

```
target/debug/bluecaster-emu-test "peer/*" "hid/*" --bluecaster target/debug/bluecaster-core.exe
```

The suite `hid` covers BlueCaster's own keyboard and mouse support: pairing,
reconnecting, releasing a device, keyboard lights and checking a new device.
The suite `peer` has these cases:

| Case | What it checks | Needs |
| --- | --- | --- |
| `peer-push` | Files between two peers arrive unchanged | |
| `peer-gamepad` | Every report of the gamepad arrives unchanged | |
| `peer-gamepad-usb`, `peer-gamepad-usb-le` | BlueCaster passes on the gamepad's input reports, and sends feature and output reports back to the gamepad. A recorder takes the place of Windows. | a debug build |
| `peer-typing`, `peer-typing-le` | BlueCaster passes on exactly the input the peer sent | Windows, a debug build |
| `peer-lights` | The keyboard lights arrive (test values from `--hid-leds`) | BlueCaster |
| `share-typing` | A keyboard and mouse reach the stand-in for Windows, report by report | a debug build |
| `share-reconnect` | A device is switched off and reconnects | a debug build |
| `share-private` | A device that changes its address pairs, and reconnects by its identity | a debug build |
| `share-attached-again` | The stand-in disconnects from the virtual controller, and a new stand-in attaches the controller while BlueCaster streams to a headset. The paired device reconnects. | a debug build |
| `share-windows-reset` | The stand-in resets its controller while a device is connected, then reconnects to the device immediately | a debug build |
| `share-reset-repeated` | `share-typing` with an adapter that does not answer the first HCI Reset | a debug build |
| `share-command-unanswered` | `share-reconnect` with an adapter that leaves one of the broker's own commands unanswered | a debug build |
| `share-audio` | `share-typing` while BlueCaster streams to a headset | a debug build |
| `share-classic-keyboard` | The stand-in finds, pairs and uses a classic keyboard and mouse, report by report | a debug build |
| `share-classic-push` | Files from the stand-in arrive unchanged, in reasonable time and within Windows' share of the buffers | a debug build |
| `share-classic-audio` | Both classic tests while BlueCaster streams to a headset. The stand-in cannot connect to the headset. | a debug build |
| `share-incoming` | A classic device that connects by itself reaches BlueCaster at first, and the stand-in once they are paired | a debug build |
| `share-incoming-push` | A classic device finds the PC and sends files to the stand-in | a debug build |
| `share-incoming-audio` | `share-incoming` and `share-incoming-push` while BlueCaster streams to a headset | a debug build |
| `share-incoming-headset` | BlueCaster's headset connects by itself and plays, while the stand-in can be found | a debug build |
| `share-unlisted` | The stand-in neither finds nor connects to an LE device that is not on the list | a debug build |
| `share-discover` | With all peripherals visible, the stand-in finds, pairs and uses an unlisted LE device | a debug build |
| `share-discover-audio` | `share-discover` after 200 LE devices advertise at once, while BlueCaster streams to a headset | a debug build |
| `share-voice` | The stand-in opens voice links to a hands-free headset, and a tone arrives in each direction | a debug build |
| `share-voice-incoming` | An unknown phone connects and opens voice links to the stand-in. Either side can end them. | a debug build |
| `share-voice-audio` | Voice links in both directions while BlueCaster streams to a headset | a debug build |
| `share-voice-conflict` | BlueCaster's own headset microphone and the stand-in's voice links take turns. Whichever starts second is refused, and the stream continues. | a debug build |
| `share-voice-usb`, `share-voice-usb-incoming`, `share-voice-usb-audio`, `share-voice-usb-conflict` | The same four over the virtual USB controller, as on Windows | a debug build |
| `share-gaps` | Commands that the virtual controller does not support get an answer | a debug build |
| `peer-dry-run` | With `--hci-tcp`, the settings cannot send input to Windows | BlueCaster |

For the exact comparison, `--hid-helper-record-file` writes the input to a file
instead of passing it to Windows. The option works only in debug builds and only
together with `--hci-tcp`.

## Not tested yet

- Windows' own Bluetooth driver and usbip-win2. The stand-in sends its own
  sequence of commands, not the one Windows sends.
- Voice links with a real adapter, with Windows, or with a codec other than CVSD
- Several shared devices at once, and switching between them
- A real adapter, including its firmware download, a second PC and commands over the network
- A classic and an LE role at the same time
- The gamepad with Windows
- File transfer with a phone or with Windows
