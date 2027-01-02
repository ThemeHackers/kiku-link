# bluecaster-lea-probe: the LE Audio probe

`bluecaster-lea-probe` poses as LE Audio headphones and records what a phone, a
PC or a USB dongle sets up and sends. Use it to see how another source
configures LE Audio, including vendor codecs, and to compare BlueCaster with it.
The probe presents the services of real headphones, so sources treat it like
real headphones.

The probe needs a Bluetooth adapter that supports LE Audio (LE isochronous
channels). While the probe runs, nothing else can use that adapter.

## Building

```bash
cargo build --release -p bluecaster-lea-probe
```

The program is then in `target/release`.

## Running

```bash
bluecaster-lea-probe --transport usb:<vendor>:<product>
```

Wait for the line "waiting for a source", then pair the source with **LEA
Probe** and play audio. Press Ctrl+C to stop the probe.

`--transport` selects the adapter:

| Adapter | System | Needs |
|:--|:--|:--|
| `usb:<vendor>:<product>` or `usb:<n>` | Windows, Linux | The probe accesses the adapter directly over USB. On Windows, the adapter needs the WinUSB driver, as for BlueCaster. On Linux, the probe needs root or access to the USB device. |
| `hci<n>` | Linux | An adapter that Linux controls. The probe needs root. Linux gets the adapter back when the probe exits. |
| `tcp:<host>:<port>` | All | A virtual adapter of `bluecaster-emu` |

Only one program can use a USB adapter at a time, so quit BlueCaster first if it
uses the same adapter. Some adapters need firmware. The probe looks for the
firmware in BlueCaster's firmware folder, or in the folder given with
`--firmware-dir`.

| Option | Description |
|:-------|:------------|
| `--firmware-dir <folder>` | Firmware for the USB adapter |
| `--profile <name>` | The headphones to pose as. There is one so far: `earfun-air-pro-4`. |
| `--name <name>` | Bluetooth name (default: `LEA Probe`) |
| `--out <folder>` | Folder for the records (default: `lea_probe` next to the program) |
| `--keys <file>` | File for the pairings (default: `lea_probe_keys.json` next to the program) |
| `--save-sdus <n>` | Saves the first *n* SDUs of each stream (default 2000; 0 saves none) |
| `--no-mic` | Leaves out the microphone |
| `--mic-fill <byte>` | Sends microphone data that consists of this byte only, for example `0` or `0xFF` |
| `--no-classic` | Hides the probe from classic Bluetooth |
| `--adv-interval <ms>` | Advertising interval (default 100) |
| `--stats-every <seconds>` | How often to log statistics (default 5) |
| `--preferred-framing <n>`, `--preferred-rtn <n>`, `--preferred-latency <ms>` | The QoS settings the probe asks for (default 0, 2 and 20) |
| `--play <output>` | Also plays LC3 audio on this output: a number from `--list-audio`, or part of a name |
| `--play-volume <percent>` | Playback volume (default 50) |
| `--play-buffer <ms>` | Playback buffer (default 40) |
| `--list-audio` | Lists the audio outputs |

On Linux, `--play` needs the library `libasound.so.2` (package `libasound2t64` or
`libasound2`). On macOS, the output must run at 48 kHz.

If a source still shows the services of an earlier run, for example after you
add `--no-mic`, remove the probe from that source and pair again. Usually this
is not necessary: the probe tells known sources that its services changed.

## What is recorded

Each run overwrites the earlier records, except for the SDU files. The
records contain Bluetooth addresses, and `hci.pklg` also contains pairing keys.

| File | Content |
|:--|:--|
| `probe.log` | What is also shown on screen: connections, pairing, every write to the headphones as raw data and decoded, codec and QoS settings, stream timing, and statistics |
| `hci.pklg` | All HCI traffic (PacketLogger format, for Wireshark) |
| `sdus-<time>-<handle>-rx.bin` | The first SDUs of a stream. Each one is stored as its length (2 bytes), its timestamp in microseconds (4 bytes) and its data, all little-endian. |

BlueCaster can send recorded Game Mode SDUs to real headphones. Name the files
of both earbuds, left first:

```bash
bluecaster-core --cli --le-audio -d <address> --le-replay sdus-…-0002-rx.bin --le-replay sdus-…-0003-rx.bin
```

## Limits

- The probe accepts vendor codecs and records their data, but plays only LC3.
- The microphone never sends audio. With `--mic-fill`, it sends a fixed byte.
- Sources must support LE Secure Connections.
- On USB adapters from MediaTek, streams use a separate USB interface. On all
  other USB adapters, the probe expects streams on the same endpoints as other
  data. No USB adapter has been tested with the Rust version yet.

### Pairings from the Python version

The probe used to be a Python script in `tools/lea_probe`. To keep its pairings,
pass its key file with `--keys`.

## Testing without Bluetooth hardware

```bash
cargo build --release -p bluecaster-core-exe -p bluecaster-emu -p bluecaster-lea-probe -p bluecaster-emu-test
target/release/bluecaster-emu-test "le-probe/*"
```

BlueCaster streams to the probe on virtual adapters, and the recorded SDUs must
be the ones that BlueCaster sent. See
[the test runner](../../docs/emu-test-dev.md#le-probe).
