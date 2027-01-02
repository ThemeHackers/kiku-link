---
title: Virtual Bluetooth controllers (developer note)
layout: default
nav_exclude: true
english_only: true
---

# Virtual Bluetooth controllers (developer note)

`bluecaster-emu` provides Bluetooth adapters that exist only in software. Each
adapter listens on a TCP port and speaks H4, the serial form of HCI. All
adapters in the same process can reach each other over a virtual link. Tests use
them to run BlueCaster without Bluetooth hardware, on Windows, Linux and macOS.

The controllers support BR/EDR (classic Bluetooth) and, on request, Bluetooth LE.

| Part | Contents |
|---|---|
| `tools/bt-virtual-controller` | The controllers and the link, as a library. It has no threads, sockets or clock: the caller supplies the current time. |
| `tools/bluecaster-emu` | The program: TCP ports, HCI captures and the control channel. |

The library shares no code, not even constants, with BTstack or BlueCaster's
own stack. A mistake in a stack therefore cannot hide behind the same
mistake in the emulator. The program uses `bt-hci`, but only to write captures.

## Running it

```
cargo run -p bluecaster-emu -- \
    --controller 9001 00:A2:D0:00:00:01 --capture first.pklg --le \
    --controller 9002 00:A2:D0:00:00:04 --le \
    --control 9100
```

The program prints `READY` followed by the addresses in use. Port 0 picks a
free port. These options apply to the preceding `--controller`:

| Option | Effect |
|---|---|
| `--capture FILE` | Writes the adapter's HCI traffic to a file. |
| `--secure-connections` | The adapter supports Secure Connections on BR/EDR. |
| `--le` | The adapter also supports Bluetooth LE, including extended advertising. |
| `--le-legacy` | Like `--le`, but without extended advertising, as on adapters older than Bluetooth 5.0. |
| `--le-buffers BYTES PACKETS` | Sets the adapter's buffers for LE data. The default is `251 8`. With `0 0`, LE and BR/EDR share the same buffers. |
| `--le-iso-buffers BYTES PACKETS` | The adapter supports LE Audio streams and has these buffers for their data. Without this option, the adapter does not support LE Audio streams. |
| `--le-iso-delay MS` | How long a buffer for LE Audio data stays occupied after the data is sent. The default is 0. The flush timeout that the adapter reports includes this delay. |
| `--sco-buffers BYTES PACKETS` | The adapter supports voice connections (SCO and eSCO) and has these buffers for their data. Without this option, the adapter does not support voice. |
| `--sco-clock-ppm N` | Voice data moves faster than the PC's clock by this many millionths, or slower if N is negative. The default is 0. |
| `--company ID` | Sets the maker of the adapter's chip, as a Bluetooth company ID. The default is `0xFFFF`. |
| `--link-quality N` | Sets the link quality that the adapter reports, from 0 to 255. The default is 255. |
| `--first-answer-delay MS` | Delays the adapter's answer to the first command after a program connects, in milliseconds. Commands that arrive during the delay are answered afterwards, in order. Use this option to test an adapter that is slow to answer HCI Reset. The default is 0. |
| `--drop PERCENT` | Drops this percentage of the media packets that the adapter receives. |
| `--stall MS/SECONDS` | Holds received media packets back for MS milliseconds, once every SECONDS seconds. Then they all arrive at once. |
| `--silent-links N` | The first N connections go silent right after they come up. |
| `--detach-after SECONDS` | Ends the first connection that carries media after SECONDS seconds of media. Only the sender is notified. |
| `--incoming-rate N` | Lets the host send only N packets per second on connections that the other side opened. |

Connect BlueCaster with `--hci-tcp 127.0.0.1:9001`. When a host disconnects, its
adapter behaves as if it had been unplugged.

### An adapter for Linux itself {#vhci}

On Linux, use `vhci` in place of the port to give the adapter to the system. BlueZ and
`tools/bluecaster-sink` can then use it like a real one. This needs root and the kernel
module `hci_vhci`:

```
sudo bluecaster-emu --controller 0.0.0.0:9001 00:A2:D0:00:00:01 --le --controller vhci 00:A2:D0:00:00:03 --le
```

In this example, BlueCaster runs on another PC and connects to port 9001.
A port without an address accepts connections only from the same PC. The
`READY` line names the system's adapter, for example `hci0`.

[`bluecaster-emu-test`](emu-test-dev.md) runs two copies of BlueCaster against
each other on these controllers.

## Control channel

The control channel carries one JSON object per line over TCP, like that of the
[debug peer](debug-peer.md#commands):

```
-> {"id": 1, "cmd": "install", "controller": 0, "kind": "refused", "opcode": "0x0405", "status": 11, "times": 1}
<- {"id": 1, "ok": true, "result": {"fault": 1}}
<- {"event": "fault", "seq": 7, "time": 1.25, "controller": 0, "fault": 1, "kind": "refused"}
```

The channel listens on 127.0.0.1 unless you give another address. Any other
address requires a token (`--token` or `BLUECASTER_EMU_TOKEN`). With a token,
the first line must be `{"id": 0, "cmd": "auth", "token": "..."}`.

| Command | Arguments | Result |
|---|---|---|
| `controllers` | | The state and counters of every controller |
| `state` | `controller` | The same for one controller |
| `install` | `controller`, `kind`, the fault's own arguments, `times`, `lasts` | The number of the new fault rule |
| `remove` | `fault` | Whether the rule was still active |
| `faults` | | The active rules |
| `subscribe`, `unsubscribe` | | Turns events on or off for this client |

The `le` field in the state of a controller is `null` without LE. Otherwise
it lists the LE connections and LE Audio streams, and shows whether the
controller is advertising, scanning or connecting.

The `voice` field lists the voice connections, with their type, air mode,
interval in slots and used buffers. The events `sync_up` and `sync_down` report
when a voice connection starts and ends.

`controller` is a number, starting at 0, or a Bluetooth address. Times are in
seconds. `times` limits how many times a rule applies, and `lasts` limits how
long the rule stays active.

| Fault | Arguments | Effect |
|---|---|---|
| `no_answer` | `opcode` | The command gets no answer. |
| `no_outcome` | `opcode` | The command is accepted, but its result never arrives. Example: a role switch that never happens. |
| `late_answer` | `opcode`, `by` | The command is carried out and answered late. |
| `late_outcome` | `opcode`, `by` | The command is accepted at once and carried out late. Example: a slow disconnect. |
| `refused` | `opcode`, `status` | The command fails with this error code. |
| `late_event` | `event`, `by` | An event arrives after the packets that follow it. Example: data before Encryption Change. |
| `pages_unanswered` | `reported_after` (optional) | The controller ignores pages, like headphones that are restarting. |
| `authentication_collision` | `peer` (optional) | Authentication fails with error 0x2A. |
| `encryption_collision` | `peer`, `peer_encrypts_after` (both optional) | Encryption fails with error 0x2A. The peer can encrypt the link later. |
| `late_le_event` | `subevent`, `by` | The same as `late_event`, for one kind of LE event. Example: a connection that succeeds just before the host cancels it. |
| `le_connects_unheard` | | The controller advertises but misses connection requests, so the other side keeps trying. |
| `le_connection_lost` | `after`, `reason` | A new LE connection drops after the given time. |
| `le_encryption_fails` | `reason`, `ends_link` (optional) | LE encryption started by this host fails, or the connection drops instead. |
| `le_update_refused` | `status` | New LE connection parameters requested by this host are refused. |
| `le_stream_refused` | `stream`, `status` | One stream of an LE Create CIS command fails with this error code. The first stream is 0. |
| `le_stream_told_late` | `by` | An LE Audio stream is established, but this host is notified late. |
| `le_stream_never_completes` | `stream` | One stream of an LE Create CIS command keeps its buffers occupied until the stream ends. |
| `hang` | `lasts`, `ends_links` (optional) | The controller neither sends nor receives. |

The faults for commands also work for LE commands. Example: `late_outcome` with
opcode `0x2019` delays LE encryption.

## What is modelled

A test in `tools/bt-virtual-controller/tests` covers each of these:

| Area | Tests |
|---|---|
| The startup sequences of both stacks and of another LE host, settings, event mask, unknown and malformed commands | `init.rs` |
| Inquiry, remote names, paging, crossed pages, accept, reject, cancel and timeouts | `connection.rs` |
| Data in both directions, role switch, sniff mode, link policy, supervision timeout, link quality, remote features and version | `connection.rs` |
| Just Works, numeric comparison, passkey entry, link keys, encryption and key size, Secure Connections | `security.rs` |
| Every BR/EDR fault, full buffers and flushing | `faults.rs` |
| Voice: the original and the enhanced commands, SCO and eSCO, negotiation, refusal, collisions and timeouts, changed connections, data in both directions, both kinds of flow control, the end of a connection and of its link | `voice.rs` |
| LE advertising and scanning, legacy and extended: every advertising type, scan responses, data in several reports, duplicate filter, accept list, time limits | `le_advertising.rs` |
| LE connections: every combination of advertising and initiating commands, accept list, cancel, connection parameters, data length, PHYs, separate and shared buffers, both transports at once | `le_connection.rs` |
| Private addresses that the controller creates and resolves, network and device privacy | `le_connection.rs` |
| LE encryption with the right key, a wrong key and no key, and every LE fault for connections | `le_faults.rs` |
| Connected isochronous streams (CIS): both ways to set a group, accept, reject, cancel and timeouts, data paths, data in one or several packets, one SDU per interval, late SDUs, full buffers, TX sync, the end of a stream and of its connection, and every fault for streams | `le_streams.rs` |
| Broadcasts: periodic advertising, gaining and losing synchronization with it, broadcast isochronous groups (BIG) with and without encryption, joining some or all of their streams, and the end of a group from either side | `le_broadcasts.rs` |

A host must not mix legacy and extended advertising commands between two
resets. The controllers reject whichever kind comes second with "Command
Disallowed", as some real adapters do.

### Voice

A voice connection uses a packet type, interval and retransmission window that
both hosts allow. With the parameter sets of the Hands-Free Profile, S4 and T2
result in a 2-EV3 connection with 60 bytes every 7.5 ms.

The controller sends voice data at that pace, counted in bytes. For CVSD, the
host sends 16-bit samples, so one interval carries 120 bytes of samples. After
a stall of more than 100 ms, the controller does not catch up.

If the host turned on synchronous flow control, the controller sends it Number
Of Completed Packets events. One packet too many causes a Data Buffer Overflow
event. Otherwise, when the buffers are full, the controller drops the oldest
packet and counts it in `sco_dropped`.

### LE Audio data

Each SDU waits for its SDU interval and arrives at the start of that interval,
so the controller sets the pace as a real one does. The first interval starts
2 ms after the first SDU arrives. All streams of a controller share these
intervals and their timestamps.

An SDU that reaches the controller more than 2 ms after its interval started
is late. A real controller would have had nothing to send in that interval.
The virtual controller still delivers the SDU, counts it in `iso_late` and
sends an `le_sdu_late` event. If the host falls behind by more than 30 ms or
the transport latency of the stream, whichever is longer, its next SDU moves
to a later interval.

Time when the emulator itself was not running does not count toward lateness.
On Windows, the emulator uses a separate thread to wake up on time, because
ordinary waits can end up to 16 ms late.

## What is simplified or missing

- **Cryptography.** The controllers make up link keys and compare them
  directly. LE keys come from the hosts and are compared as well. Data is not
  encrypted. Only LE Encrypt and private addresses use real AES.
- **Radio.** There is no packet loss, no bandwidth limit and no air time. A
  buffer is free as soon as the peer has the packet. Sniff mode changes the
  reported mode, but not the timing.
- **Voice.** Data always arrives without errors. If a host sends nothing, its
  peer receives nothing. A real controller would deliver silence instead. The
  controllers do not convert audio, so both hosts must use the same format. Two
  controllers can have only one voice connection with each other. A-law, µ-law,
  different data rates per direction and the PCM interface are not supported.
- **LE timing.** A scanning controller hears every advertisement, whatever its
  scan window. Advertisements are sent exactly at the shortest interval the
  host allows. New connection parameters, data lengths and PHYs apply at once.
  They do not affect data speed.
- **LE Audio streams.** Every SDU arrives, on the first try. The controllers
  report retransmissions, sub-events, bursts and flush timeouts but do not
  simulate them. Packing, framing and clock accuracy have no effect, and data
  paths always carry data to and from the host.
- **BR/EDR channels.** Adaptive frequency hopping is always on. Read AFH Channel
  Map returns the channels that the host allows. The channel assessment mode is
  stored and reported, but has no effect.
- **LE channels.** The channel map is stored and reported, but has no effect.
- **LE connections per pair.** Two controllers can have only one LE connection
  with each other, in addition to their BR/EDR connection.
- **Lost links.** When a host disconnects or sends a reset, its peers lose the
  link at once. Real peers notice only at the supervision timeout.
- **Crossed pages.** When both sides page each other, the page from the higher
  address always wins. In reality, chance decides.
- **Quality of service.** QoS Setup accepts any values and has no effect. Flow
  Specification is not implemented.
- **Not implemented:** PIN pairing, out-of-band pairing, stored link keys,
  flow control from controller to host, and vendor commands.
- **Not implemented in LE:** the periodic advertiser list, periodic
  advertising sync transfer, the ISO test modes, the coded PHY,
  anonymous advertising, scans that repeat periodically, the extended scanner filter
  policies, and the controller commands for P-256 keys. The controllers do not
  report these features as supported, and they reject parameters that request
  them.

Unknown commands get Command Complete with "Unknown HCI Command".
