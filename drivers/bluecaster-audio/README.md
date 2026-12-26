# BlueCasterAudio: virtual audio cable (KMDF + ACX)

BlueCasterAudio sends the sound of one app to another. It adds a speaker and a
microphone to Windows. Whatever an app plays to the speaker, another app can
record from the microphone.

- **Free and open source**, without a limit on the number of cables.
- **Unchanged samples**, if both apps use exclusive mode and the same format.
- **44.1 to 96 kHz**, with 16, 24 or 32 bits.
- **Works without BlueCaster.** No other program has to run.

> [!IMPORTANT]
> **You cannot install it on a normal PC yet.** Windows only loads drivers that
> Microsoft has signed, and this one is not signed. There is no download.

> **Status for developers:** the cable works in a test VM on Windows 11, also
> with 64 cables. See [Test results](#test-results). Windows 10, ARM64 and a
> real PC are untested. BlueCaster does not use the driver yet.

It is a Windows kernel-mode driver written in Rust with Microsoft's
[windows-drivers-rs](https://github.com/microsoft/windows-drivers-rs), and
uses Microsoft's Audio Class Extensions (ACX).

The design, the planned stages and the question of signing are in
[docs/virtual-audio-driver-dev.md](../../docs/virtual-audio-driver-dev.md).

What the driver has today:

- any number of cables, each with a stereo speaker and a stereo microphone
- 44.1, 48, 88.2 and 96 kHz at both ends, each with 16-bit, 24-bit in 32-bit
  and 32-bit samples
- streams that run on the PC's clock. If a program is late, the cable waits
  for it. The microphone delivers silence while nothing plays
- a private device per cable that hands the audio to one program directly. The
  contract is in the crate
  [`audio-driver-proto`](../../crates/audio/audio-driver-proto).

Only SYSTEM and Administrators can open the private device.

**Both ends need the same sample rate.** The driver does not convert it. If the
rates differ, the recording is silent or does not start. You can limit a cable
to one rate, as described below.

**Copy-protected audio is silent** at both ends, as Microsoft's rules require. No
setting changes this.

The driver has no volume control, and no installer contains it.

## Managing cables

`audio-cable.exe` adds and removes cables. The driver package has to be in
Windows' driver store. Commands that change a cable need an elevated prompt.

| Command | What it does |
|---|---|
| `list` | Lists the cables with their number, name and sample rate |
| `add [<name>]` | Adds a cable |
| `remove <number>` | Removes a cable |
| `rename <number> <name>` | Renames a cable and restarts it |
| `rate <number> <Hz>\|all` | Limits both ends to one sample rate, or offers all of them again. Restarts the cable and gives it new endpoints |
| `status <number>` | Shows what plays and records, whether the audio is copy-protected, whether any was lost, and how long the cable waited for late programs |
| `remove-all` | Removes all cables and what Windows recorded about them |

A change to one cable does not interrupt the others. If a program is using the
cable, a new name or rate only takes effect after Windows restarts.

**After `rate` or a driver update, you may need to choose the cable again in some
apps.** Windows keeps the volume, but gives the speaker and the microphone new IDs.
Apps that remember the old IDs no longer find the devices. Windows 11 24H2 and newer
also have a stable ID, which does not change.

Other programs can use the same functions through the library `audio-cables`,
in `cables/`.

## Before you load it: read this

> [!CAUTION]
> **A bug in a kernel driver crashes Windows (blue screen), and can corrupt
> data on the disk.** Load this driver **only in a test VM or on a separate
> test PC** that holds nothing you would miss, never on the PC you develop on.
>
> - Test-signing mode (`bcdedit /set testsigning on`) lowers the security of
>   the whole PC. Turn it on only on the test machine, and turn it off again
>   when you are done (`bcdedit /set testsigning off`).
> - Run Driver Verifier on the driver during every test session.
> - Attach a kernel debugger (KDNET) so a crash leaves a usable trace.

## Building

The prerequisites are the same as for the
[USB driver](../bluecaster-usb/README.md#prerequisites). The WDK contains
everything ACX needs.

```powershell
cd drivers\bluecaster-audio
cargo wdk build --profile release --sign-mode off
```

The package lands in `target\release\bluecasteraudio_package\`:
`bluecasteraudio.sys`, `bluecasteraudio.inf`, `bluecasteraudio.cat` and the
PDB. The files are unsigned. Add `--target-arch arm64` for ARM64.

Do not set `CARGO_TARGET_DIR`: wdk-build looks for `Cargo.lock` above the
target folder and stops when the folder is somewhere else.

Checks:

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p packet-clock -p audio-cables -p audio-check
```

The `driver` workflow runs these checks for every pull request that touches
`drivers/`, and builds the package for x64 and ARM64. It also runs InfVerif with
`/w` and `/h`. See "CI" in the
[USB driver's README](../bluecaster-usb/README.md#ci) for the toolchain.

## Testing in the VM

The [test VM of the USB driver](../bluecaster-usb/test-vm/README.md) serves
this driver too. Build the package, then the tools with
`cargo build --release -p audio-check -p audio-cables`. Then run in
`drivers\bluecaster-usb\test-vm`:

```powershell
.\vm.ps1 install -Driver audio       # sign, copy, add the first cable or update all
.\vm.ps1 verifier on -Driver audio   # restarts the guest
.\vm.ps1 run 'C:\bc-test\audio\audio-check.exe play exclusive event 60'
.\vm.ps1 run 'C:\bc-test\audio\audio-cable.exe add Second'
.\vm.ps1 remove -Driver audio        # remove all cables and the package
```

`vm.ps1` needs both tools in the guest: list `audio-check.exe` and
`audio-cable.exe` under `AudioAppFiles` in `vm.config.psd1`.

The [VM checklist](../../docs/virtual-audio-driver-dev.md#vm-checklist) lists what
is still open.

`audio-check.exe` runs over SSH. Only `compare`, `pause` and `loop` in shared mode
need someone signed in to the guest, because Windows plays silence until then.

| Command | What it does |
|---|---|
| `list` | Lists the playback and recording devices with their format and periods |
| `formats` | Shows which formats exclusive mode accepts |
| `play shared\|exclusive event\|timer <seconds> [<format> [<period in us>]]` | Plays silence, and compares the stream's clock with the PC's. A format is `48000:24:32`: rate, valid bits, container bits |
| `compare` with the options of `play` | Plays a known pattern, reads it back from the driver and compares every frame. Measures the delay |
| `pause` with the options of `play` | The same, with a pause halfway |
| `loop` with the options of `play` | Plays a known pattern, records it from the microphone and compares every frame. Measures the delay through the cable |
| `both` with the options of `play` | `compare` and `loop` at the same time |
| `record` with the options of `play` | Records without playing, and compares the length with the PC's clock |
| `restarts exclusive event\|timer <times> [<format> [<period in us>]]` | Starts and stops playing many times during one recording, and compares every frame |
| `protected copy\|digital\|both` with the options of `play` | Plays a known pattern that is copy-protected in the middle, and checks that this part is silent at both ends. Up to half a second more may be silent. In shared mode, checks several players instead |
| `misuse` | Sends requests the driver must refuse, tries a second reader, and cancels pending reads 200 times |
| `abandon` | Exits with reads pending |
| `meter <seconds>` | Shows the loudest sample any program plays |
| `cycle <times>` | Opens, starts, stops, resets and closes streams of every kind |
| `stalls <seconds>` | Shows how often the PC itself stalls. Needs no audio device |

With several cables, set `AUDIO_CHECK_CABLE` to the number of the one to test. To
run a test on another audio device, set `AUDIO_CHECK_DEVICE` to a part of its
name.

If audio is lost, set `AUDIO_CHECK_STALLS` to `1` and run the test again. The tool
then also watches the PC, and shows whether the PC stalled just before each loss.
`loop` and `restarts` always show where Windows skipped recorded packets, and how
late the recording program was.

## Test results

Windows 11 build 26300.10251 in VMware on 2026-12-24 and 25, with the standard checks
and I/O verification of Driver Verifier on. Windows used 4 virtual processors. The
driver caused no blue screen. The guest froze several times, even without the
driver. See [Freezes of the guest](#freezes-of-the-guest).

The results are from the newest driver version, commit `5c0b35143`, tested on
2026-12-25. Results marked with ‡ are from the version just before it. Results marked
with † are even older, from before the cable waited for late programs.

Nobody was signed in to the guest. This limits what we know about shared mode;
see [Not tested](#not-tested).

### The cable

| Test | Result |
|---|---|
| Speaker and microphone appear | Yes, with the cable's name and 48 kHz as the engine's format |
| Speaker to microphone, all 12 formats, event-driven and timer-driven, 2 s each | All frames identical |
| The same with 48 kHz, 24-bit, event-driven, 60 s | All frames identical in 5 runs of 5 |
| The same for one hour | All 172,800,000 frames identical. The cable waited 14.0 s. The host was mostly idle |
| Three hours, 48 kHz, 16-bit, event-driven, host 67 % busy on average ‡ | **Failed:** the recording lost 30 packets of 10 ms in 19 places. The cable waited 181 s |
| The same with the newest version, host mostly idle | **Not finished:** the test stopped after two hours, probably because the whole VM stalled. See [Lost audio in the VM](#lost-audio-in-the-vm) |
| 3 ms period, event-driven, 20 s | **Loses packets at times:** all frames identical in 49 runs of 59. Each of the others lost 1 to 4 packets, mostly on a busy host |
| 3 ms period, timer-driven, 20 s | All frames identical in 5 runs of 5 |
| Start and stop playing 50 times during one recording, 10 ms period | All frames identical, in two event-driven runs and one timer-driven run |
| The same with a 3 ms period, event-driven, 4 runs | **Loses packets at times:** 194 of 200 rounds identical |
| Delay from the program's write to the recording, 10 ms period | Event-driven 10 to 20 ms, timer-driven 103 to 118 ms (medians of the runs) |
| The same with a 3 ms period, event-driven | 3.1 to 5.9 ms |
| Private device and microphone at the same time, 20 s | All frames identical at both ends, 3 runs of 3 |
| Recording at 44.1 kHz while 48 kHz plays † | A new recording is refused. A recording that is already running gets silence, and `status` shows both rates |
| Record silence, event-driven, 20 minutes | No packet lost. The recording is 5.4 s shorter than the time on the PC's clock, exactly the time the cable waited |
| Shared mode, playing and recording, all rate settings † | Runs without a glitch. The samples are not compared |

### Several cables

| Test | Result |
|---|---|
| 3 cables with different formats at the same time | All frames identical |
| 8 cables at the same time, 5 runs of 8 s | All frames identical in all 40 recordings |
| 16 cables at the same time, 8 s † | All frames identical |
| Add, rename, limit and remove other cables while one plays for 30 s | The playing cable's frames are all identical |
| Rename or limit a cable while it plays ‡ | The cable keeps playing. The tool says that Windows has to restart. The new name and rate apply after the restart |
| Remove a cable while a program uses it † | The removal waits until the program is done |
| Disable a cable while it plays, or while its private device is open † | Windows asks for a restart, and the cable keeps playing |
| Disable and enable an idle cable † | 5 times |
| Restart Windows ‡ | Same numbers, names, rates and endpoint IDs |
| Update the driver three times, then `rate`, with 4 cables ‡ | Same numbers, names, rates, volumes and stable IDs, **but new endpoint IDs** |
| Add 64 cables † | All work, including the first and the last at the same time |
| Remove all cables | No device and no endpoint left; the driver unloads |

Adding a cable usually took 0.6 to 0.7 s, and both endpoints were ready after 1.5
to 2.5 s. The slowest one we noted took 5 s. With 64 cables:

- `audio-cable list` took 0.03 s.
- All 128 endpoints were ready when we first looked, 58 s after a restart.
- Windows used about 19 MB more non-paged memory than with 4 cables. Driver
  Verifier was on.
- Removing one cable took about 0.5 s.

### Playback and the private device

| Test | Result |
|---|---|
| Exclusive mode, event-driven, 20 s | No glitch. The stream lags the PC's clock only by the time the cable waited |
| Shared mode, event-driven, 10 s | The same |
| Speaker to the private device, all 12 formats, event-driven and timer-driven, 2 s each | All frames identical |
| The same with 48 kHz, 24-bit, event-driven, 60 s | All frames identical in 5 runs of 5 |
| Pause and resume | All frames identical |
| Delay from the program's write to the reader, event-driven | 0.04 to 0.18 ms (medians of the runs) |
| Requests with a wrong code or size, second reader | Refused |
| Program ends with reads pending | No problem, 5 times |
| Open, start, stop, reset, close | 15 rounds of every kind of stream |

### Protected audio

Tested on 2026-12-25 with the first version that has this feature, and with Driver Verifier on.
`audio-check protected` asks Windows to protect its own stream. This needs no
licence, and Windows accepted our test-signed driver.

| Test | Result |
|---|---|
| Protect the middle 2 s of 6 s: no copying, no digital output, or both; event-driven and timer-driven | No protected frame at either end. The audio before and after is there, except for the short part below |
| The same with 44.1 kHz, 16-bit, 3 ms period, and with 96 kHz, 32-bit | The same |
| Audio also silenced after the protection ends, 48 kHz | 10 ms with an event-driven stream, up to 0.22 s with a timer-driven one, which is about its buffer |
| Two programs in shared mode, one of them protected | The cable is protected until the protected program closes its stream |
| A new stream after a protected one | Not protected |
| Two cables, one of them protected | The other cable's frames are all identical |

After this change, we also repeated the main tests of [the cable](#the-cable), at both
ends at once:

- **All 12 formats**, event-driven and timer-driven, 2 s each: 23 of 24 runs were
  identical. The VM had stalled for 96 ms in the other run.
- **Restarts on a busy host:** all 50 event-driven rounds were identical. Timer-driven,
  66 of 75 rounds were identical, and 20 of 25 with the previous version.
- **Timer-driven runs on a busy host**, alternating between the two versions: 27 of 32
  runs were identical with the previous version, and 28 of 32 with this one. All
  failures happened while the host was at least 80 % busy.

### Lost audio in the VM

**Lost audio is now much rarer, but still happens on a busy host.** A recording
program that is late while the rest of the PC runs normally still loses packets. In
three hours on a busy host, the loss was 0.3 s of audio. An hour on an idle host
lost nothing. With a 3 ms period, the program has less time, so losses are more
common. [Cable time](../../docs/virtual-audio-driver-dev.md#cable-time)
explains why. Before the cable could wait, event-driven runs of 20 s or more often
lost audio in the VM. No sample ever had a wrong value. Some samples arrived too
late, and the recording had silence or a jump there.

**Where the packets go missing:** `loop` now shows which packets Windows skipped. In
every run that lost audio, Windows skipped exactly the missing frames. Just before
each gap, more than 5 ms had passed between two reads by the recording program. The
driver counted no late or lost frames.

**The newest version does not lose more audio than the previous one.** We alternated
between the two versions with a 3 ms period, 20 times each. The older version lost
packets in 3 runs, and the newest in none. The host was busier during the older
version's runs, so this does not prove that the newest version is better.

**The three-hour test of the newest version stopped after two hours.** The recording
got no event for a second. Someone had connected to the host by Remote Desktop a few
seconds earlier. Pausing the VM for 3 s stops the test with the same message, so the
whole VM probably stalled. Afterwards, the cable worked again without a restart.

The VM itself stalls at times. `audio-check stalls` measures this without
any audio. Each time, all four processors stop together.

| `stalls` | 10 ms or more | Longest |
|---|---|---|
| 60 s, driver not loaded, two runs | 4 and 7 times | 17 ms |
| 70 s, while recording silence | 11 times | 85 ms; the recording lost 12 packets |
| 70 s, while recording silence, second run | 6 times | 29 ms; the recording lost 4 packets |

An event-driven program has 10 ms for each packet, so the program is late when the
VM stalls for longer. The VM also stalls without the driver.

**The cause of the losses:** we compared each loss with the stalls just before it.
In the old version, 349 of 351 losses came within 40 ms after a stall of 3 ms or
more. Between 50 and 63 % of all moments fall within 40 ms of such a stall anyway.
However, most losses came less than 1 ms after a stall. The stalls were the trigger.
The mistake was ours: the cable's clock kept running past audio that was not written
or read yet.

| 60 s, exclusive mode, event-driven, host 87 to 100 % busy | Before | Now |
|---|---|---|
| `loop` | 300 losses in one run | All frames identical in 5 runs of 5 |
| `compare` | 9 losses in one run | All frames identical in 5 runs of 5 |

The host was less busy at the end of the 5 runs. The cable waited 0.2 to 2.2 s in
each run of `loop`.

Some of the old losses came from the test tool. The tool moved its growing buffer
during recording, and missed about 100 ms each time. The tool now reserves the
memory before recording starts.

[Cable time](../../docs/virtual-audio-driver-dev.md#cable-time) explains how the
waiting works, and what waiting cannot fix.

### Not tested

- **The samples in shared mode.** With nobody signed in, Windows plays silence
  for every program. To test this, sign in to the guest and run
  `audio-check.exe loop shared event 60`.
- **The default device after a restart**, and Windows' sound settings with many
  cables. Both need someone signed in.
- **Protected content from a real player**, with a licence server.
- **Microsoft's DRM test.** The test cannot run in this VM, and the current test
  lists no longer contain it. See the
  [plan](../../docs/virtual-audio-driver-dev.md#microsofts-drm-test).
- **Sleep and wake-up on a real PC.** One attempt in the VM showed no crash, but the
  test programs gave up. The [checklist](../../docs/virtual-audio-driver-dev.md#vm-checklist)
  says why the VM is not suitable.
- **Windows 10, ARM64 and a real PC.**

### Freezes of the guest

The guest has frozen seven times, without a blue screen or a crash dump. **Two of the
hangs happened without our driver**, so we see VMware on a busy host as the cause.

- **First hang:** the speaker was playing, and Driver Verifier was off. We
  could not reproduce this hang, and its cause is unknown.
- **Second hang:** we examined the memory of the frozen guest. One processor
  no longer took interrupts. It had stopped in a page fault of a PowerShell
  process that was just starting. Two others waited for its answer. The test
  program was not running, and our driver was not active on any processor.
- **Third hang** (2026-12-24): a test was playing and recording. Two processors no
  longer took interrupts, and two waited for an answer from another one. We paused
  and resumed the VM. The guest then worked again, and the test ran to its end.
- **Fourth hang** (2026-12-25): no test was running, and the driver was loaded.
  Three processors no longer took interrupts. One of them was waiting for an answer
  from the others. All four were running PowerShell.
- **Fifth and sixth hang** (2026-12-25): we removed the driver package and only put
  the processors under load. The guest froze after 1.5 minutes, and again at the
  restart that followed. Driver Verifier was still on, but checked no driver. Our
  driver had been loaded earlier, before the package was removed.
- **Seventh hang** (2026-12-25): the previous driver version was installed, just before
  or during a timer-driven test. We did not examine the memory this time.

Pausing the VM ended each of the last five hangs. Our driver was not on any
processor's stack in the hangs we examined. The host was 81 to 100 % busy during the
third to sixth, and VMware shares the host with Hyper-V. Pausing the VM would not clear a
deadlock inside Windows.

One gap remains. After a fresh start in which our driver was never loaded, the guest
did not freeze in 8 minutes, but the host was less busy then.

### Memory

The driver's own memory (pool tag `BCau`) stayed at 8 blocks and 524,288 bytes with
8 cables, in runs of 20 minutes, one hour and three hours.

## Layout

| Path | Contents |
|---|---|
| `src/lib.rs` | `DriverEntry`: registers the driver with WDF and ACX |
| `src/device.rs` | Device add, hardware prepare and release |
| `src/endpoint.rs` | The speaker and the microphone: their ACX circuits, pins and formats |
| `src/interface.rs` | The names under which Windows finds the speaker and the microphone, one pair per cable |
| `src/stream.rs` | A playing stream: states, position and packet timer |
| `src/capture.rs` | A recording stream |
| `src/packets.rs` | The buffers Windows shares with both kinds of stream |
| `src/cable.rs` | The way from the speaker to the microphone, with its lock and memory |
| `src/reader.rs` | The private device and its pending reads |
| `src/format.rs` | The audio formats and the kernel streaming GUIDs |
| `src/acx.rs`, `src/wdf.rs` | ACX and WDF helpers for Rust |
| `packet-clock/` | Clock and packet arithmetic, a cable's internals, cable time (`hold.rs`) and protected audio (`rights.rs`); needs no WDK |
| `cables/` | The library `audio-cables` and the tool `audio-cable` |
| `audio-check/` | The test tool for the VM; an ordinary Windows program |
| `build.rs`, `acx-bindings.h` | The bindings described below |
| `bluecasteraudio.inx` | The INF template |

## Bindings

`wdk-sys` 0.5.2 has no ACX or kernel streaming types, so `build.rs`
generates them from the WDK's headers:

- **Types:** bindgen generates only the ACX types and a few audio format
  types. All others come from `wdk-sys`, so a `WDFDEVICE` is the same type
  everywhere.
- **Functions:** the ACX headers define every function as an inline call
  through a table, and bindgen skips inline functions. `build.rs` generates
  the macro `acx_call!`, which makes the same calls. It pairs each table
  index with its function type by name, and the build stops if one is missing.
- **Library:** the driver links `acxstub.lib` from the WDK. The stub makes
  Windows load ACX before the driver.
