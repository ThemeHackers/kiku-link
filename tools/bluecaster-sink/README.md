# bluecaster-sink: the measuring receiver

`bluecaster-sink` turns a second PC running Linux into Bluetooth headphones that
measure instead of play. BlueCaster streams to it as it does to real headphones.
The receiver checks every audio packet that arrives and sends its statistics
back to BlueCaster over the network, so you can compare both sides. BlueCaster
finds the receiver on the local network automatically.

```mermaid
flowchart LR
    pc1["PC 1: BlueCaster<br>+ Bluetooth adapter"] -->|"A2DP"| pc2["PC 2: Linux,<br>bluecaster-sink"]
    pc1 <-->|"LAN, port 51201:<br>discovery (UDP),<br>statistics (TCP)"| pc2
```

Any ordinary Bluetooth adapter works, including a built-in one. While the
receiver runs, it controls the adapter directly, and that PC cannot use the
adapter for anything else. Linux gets the adapter back when the receiver exits.
Direct control is needed for LDAC: Linux's own Bluetooth service accepts at most
672 bytes per packet, and LDAC needs 679.

## Setup (once)

On the Linux PC (Ubuntu or Debian):

```bash
git clone --depth 1 https://github.com/SeiyaFunaokaJP/BlueCaster
cd BlueCaster/tools/bluecaster-sink
sh setup.sh
```

The script installs Rust, a C linker and the decoder libraries if they are
missing, then builds the receiver. It asks for your sudo password if it has to
install something. After you update the repository, run the script
again.

On other distributions, install [Rust](https://rustup.rs), `gcc` and, if you
want the audio decoded, the libraries below. Then run the script.

To use the receiver on a PC without Rust, copy the program `bluecaster-sink`
from another PC that runs the same or an older version of the distribution. It needs no other files.

| Library | Decodes |
|:--|:--|
| `libsbc1` | SBC, SBC XQ, FastStream |
| `libfreeaptx0` | aptX, aptX HD, aptX LL |
| `libfdk-aac2` | AAC. In Ubuntu, this package is in multiverse. |
| `libopus0` | Opus |

Without a library, the receiver still measures the stream but checks only the
headers. This is always the case for LDAC.

## Running

```bash
sudo ./bluecaster-sink [options]
```

The receiver needs root to take over the adapter. It appears as "BlueCaster Sink
(&lt;host name&gt;)" in Bluetooth searches and accepts pairing without
confirmation.

On the PC with BlueCaster, on the same network:

- **Command line**: quit BlueCaster (tray > **Exit**), then run
  `bluecaster-core.exe --cli --remote-sink auto --test-tone`. BlueCaster finds
  the receiver, streams a test tone to it, and prints the receiver's statistics
  every 5 seconds and at the end. `-c`, `-q`, `--rate` and `--bits` set the codec
  and its quality. Without `--test-tone`, BlueCaster streams the system audio.
  `-d` streams to another device.
- **Window**: turn on **Settings > Advanced > Developer mode**, then **Peer
  Receiver Test** under **Tools > Choose tools**. Open **Tools > Peer Receiver
  Test**.

If the Linux PC has a firewall, open port 51201 for UDP and TCP
(`sudo ufw allow 51201`). If BlueCaster does not find the receiver, for example
across routers, enter its address: `--remote-sink 192.168.1.20`.

While BlueCaster streams, the receiver prints one line per second. When the
stream ends, it prints a summary. Press Ctrl+C to stop the receiver.

| Option | Description |
|:-------|:------------|
| `--adapter hci1` | Adapter to use (default: the first one) |
| `--mtu <bytes>` | L2CAP MTU for audio (default 1005; 672 is what Linux itself uses, 679 is the minimum for LDAC) |
| `--codecs ldac aptxhd aptxll aptx opus aac sbcxq sbc faststream` | Codecs to offer (default: all). Without `sbcxq`, the receiver refuses SBC in dual channel mode, which BlueCaster uses for SBC XQ. |
| `--packet-types all\|br` | `br` allows only basic rate packets, no EDR (default: `all`) |
| `--sbc-max-bitpool <n>` | Highest SBC bitpool (default 53, as in most headphones; SBC XQ needs 43) |
| `--buffer <ms>` | Playout buffer of the modelled headphones (default 200) |
| `--port <n>`, `--bind <address>` | Network port and address (default `0.0.0.0:51201`) |
| `--csv <file>` | Adds a row of statistics to the file every second |
| `--wav <prefix>` | Writes the decoded audio to `<prefix>_<stream>_<codec>.wav` |
| `--capture <file.pklg>` | Records the HCI traffic for `bluecaster_decode --received`. The file contains addresses and pairing keys. |
| `--name <name>` | Bluetooth name |
| `--no-discoverable` | Hides the receiver from Bluetooth searches |
| `--keys <file>` | File for the pairings (default: `bluecaster_sink_keys.json` next to the program) |
| `--transport tcp:<host>:<port>` | Uses a virtual adapter of `bluecaster-emu` (testing) |
| `--verbose` | Also shows Bluetooth problems |

### Pairings from the Python version

The receiver used to be a Python script in `tools/linux_sink`. To keep its
pairings, copy `bluecaster_sink_keys.json` (or the older
`a2dpwb_sink_keys.json`) from that folder to this one.

## What is measured

| | |
|:--|:--|
| Packets, bytes, bitrate | Per second and in total |
| Lost and late packets | Gaps and steps back in the RTP sequence numbers. aptX, aptX LL and FastStream have none, so their lost packets show only as missing audio (dropouts). |
| Jitter | Interarrival jitter as in RFC 3550, against the audio received |
| Gaps | The longest time between two packets, and the number of gaps over 40 ms (`long_gaps`). Use this number to compare AFH settings. |
| Dropouts, skips | Counted in a model of headphones that buffer `--buffer` ms. A **dropout** means that the buffer ran dry. A **skip** means that a burst filled the buffer to more than twice its size, and audio was thrown away. |
| Pauses | BlueCaster sent nothing for more than 3 s, for example because the PC was silent. Pauses do not count as dropouts. |
| Stream errors | RTP timestamps, frame headers of SBC, FastStream and LDAC, packet headers of Opus, aptX synchronization, decoding errors |
| RSSI | Read from the adapter every second, relative to the range it receives best (about -60 to -40 dBm). 0 is within that range, -30 is 30 dB too weak. |

The playback clock of the model follows the sender's within ±500 ppm, so clock
drift does not count. Lost packets are not concealed and shorten the audio.

The numbers describe what the receiver's adapter delivers. Retransmissions
happen inside the adapters and show only as delays and gaps.

## Statistics protocol

**Discovery**: the receiver answers the UDP datagram
`{"type":"discover","version":1}` on port 51201 (broadcast or unicast) with:

```json
{"type":"announce","version":1,"tool":"a2dpwb_sink","host":"lab-pc","port":51201,
 "bt_address":"00:1A:7D:DA:71:13","bt_name":"BlueCaster Sink (lab-pc)",
 "codecs":["LDAC","aptX HD","aptX LL","aptX","Opus","AAC","SBC XQ","SBC","FastStream"],
 "mtu":1005,"buffer_ms":200,...}
```

**Statistics**: one JSON object per line over TCP. The first line is `hello`, with
the same fields as `announce`. A `stats` line follows every second:

```json
{"type":"stats","version":1,"time":1790000000.0,"connected":true,"device":"00:A2:D0:00:00:01",
 "streaming":true,"buffer_target_ms":200,"mtu":1005,"rssi":-5,
 "stream":{"id":3,"codec":"SBC","config":"SBC 48000 Hz, joint stereo, ...","packets":1480,
           "bytes":545000,"lost":0,"late":0,"ts_errors":0,"frame_errors":0,"decode_errors":0,
           "underruns":0,"underrun_ms":0.0,"overflows":0,"overflow_ms":0.0,"jitter_ms":6.8,
           "max_gap_ms":24.0,"buffer_ms":196.0,
           "interval":{"packets":100,"bytes":36800,"max_gap_ms":19.0},...},...}
```

The counters in `stream` belong to the stream `id`. A new configuration starts
a new stream. `interval` covers the time since the previous line.

**Settings**: a client may send `{"type":"configure","mtu":679,"buffer_ms":300,
"codecs":["LDAC","SBC"]}` with any of these keys. The settings apply from the
next Bluetooth connection and appear in the next `stats` line.

## Testing without Bluetooth hardware

```bash
cargo build --release -p bluecaster-core-exe -p bluecaster-emu -p bluecaster-sink -p bluecaster-emu-test
target/release/bluecaster-emu-test "receiver/*"
```

These cases stream from BlueCaster to the receiver on virtual adapters and
compare the numbers of both sides. They need no root and run on Windows too, but
`receiver-auto` needs Linux. The case `hci-receiver` covers taking over a system
adapter. See [the test runner](../../docs/emu-test-dev.md#linux-own-bluetooth).

To see losses and stalls, let the virtual adapters cause them:

```bash
target/release/bluecaster-emu --controller 127.0.0.1:9001 00:A2:D0:00:00:01 \
    --controller 127.0.0.1:9002 00:A2:D0:00:00:03 --drop 2 --stall 400/6
target/release/bluecaster-sink --transport tcp:127.0.0.1:9002
target/release/bluecaster-core --cli --hci-tcp 127.0.0.1:9001 --remote-sink 127.0.0.1 -c ldac --test-tone
```

`--drop` discards that percentage of the audio packets. `--stall 400/6` holds the
packets back for 400 ms every 6 seconds. With `--controller vhci`,
`bluecaster-emu` gives a virtual adapter to Linux itself. See
[Virtual Bluetooth controllers](../../docs/virtual-controller-dev.md#vhci).
