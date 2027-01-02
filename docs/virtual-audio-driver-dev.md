---
title: BlueCaster virtual audio device (developer note)
layout: default
nav_exclude: true
english_only: true
---

# BlueCaster virtual audio device (developer note)

BlueCaster is getting its own virtual audio cable. Any app can play to the
cable's speaker, and any other app can record the same audio from its
microphone. The samples stay unchanged, and you can have as many cables as you
want.

The cable works without BlueCaster. BlueCaster will use it too, in place of the
bundled virtual audio cables, and will read the audio directly from the driver.

Status:

- **The cable works in a test VM on Windows 11**, also with 64 cables. In
  exclusive mode, the samples arrive unchanged in all 12 formats. The
  [driver's README](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/develop-v3.x/drivers/bluecaster-audio/README.md#test-results)
  lists the test results.
- **An hour of audio arrives complete in the VM**, although the VM often stalls for
  a few milliseconds. The cable [waits](#cable-time) when the VM stalls. A
  three-hour run on a busy host lost 0.3 s of audio in total. How much the cable
  waits and loses on a real PC is still untested.
- **The samples in shared mode are not compared yet.** That needs someone signed
  in to the VM.
- **Windows 10, ARM64 and real PCs are untested.** Statements below about
  run-time behaviour come from Microsoft's documentation and samples, unless
  they say that we measured them.
- **The private interface is at version 2.4.** Version 2.0 added the speaker's volume
  and mute, 2.1 the [speed correction](#clock), 2.2 the
  [status for every signed-in user](#status-without-administrator-rights), 2.3 the
  [microphone that BlueCaster writes to](#writing-to-the-microphone), and 2.4 the
  [frames that the cable catches up with](#writing-to-the-microphone). All of these have
  now run in the VM.
- **BlueCaster can read a cable, and can write the headset's microphone into one.** Both
  have run with the driver in the VM, but not with real headphones. A switch in developer
  mode turns both on. The switch is off by default. Loopback and the bundled cables stay as they are.
- **BlueCaster's helper can manage the cables** from the command line, with
  [`bluecaster-driver.exe audio-cable`](#commands-of-bluecasters-helper). In the VM,
  every command except `remove-all` has run.
- **No release ships the driver.** Windows needs a
  [Microsoft-signed package](#signing-and-what-free-means).

[ASIO](asio-dev.md) has a note of its own.

## Decisions

| Question | Choice | Main reason |
|---|---|---|
| Driver model | ACX on KMDF, not PortCls | Plain C interface that Rust can call; same framework as the USB driver |
| Language | Rust only | The skeleton shows that no C++ is needed |
| Samples to the app | Pending reads on a private device interface | No second audio engine in the path; Windows cleans up if the app dies |
| Clock | The driver, from the PC's performance counter, adjusted by the app | A stalled app cannot stall Windows audio |
| Effects | Raw mode only | Nothing for Windows to attach an effect to |
| Device | One persistent root-enumerated device per cable | Stays selected as the default device across restarts; a change to one cable leaves the others alone |
| Speaker to microphone | Inside the driver, on one clock, without resampling | Unchanged samples, and the two ends never drift apart |
| Number of cables | No limit | Each one only costs a little memory |
| Management | One library for every program | The command-line tool, a standalone app and BlueCaster follow the same rules |

```mermaid
flowchart LR
    apps["Apps"] --> engine["Windows audio engine<br>(or exclusive mode)"]
    engine -->|"shared buffer,<br>one packet per period"| speaker["Cable:<br>speaker"]
    speaker -->|"copied as it plays"| mic["Cable:<br>microphone"]
    mic --> engine2["Windows audio engine<br>(or exclusive mode)"] --> recorders["Recording apps"]
    speaker -->|"pending read completes<br>when a packet is written"| core["BlueCaster"]
    core --> phones["Bluetooth<br>headphones"]
    core -.->|"small<br>rate correction"| speaker
```

## Driver model: ACX or PortCls

Windows has two ways to write an audio driver. Both end in the same kind of
stream: Windows and the driver share a buffer, and no driver call is needed
to copy samples.

| | PortCls + WaveRT | ACX |
|---|---|---|
| Framework | WDM | KMDF |
| Interface | COM objects in C++ | C functions and callbacks |
| Oldest Windows | WaveRT: Vista. Low-latency packet interfaces: Windows 10 | ACX 1.1: Windows 10 2004, with KMDF 1.31 |
| Endpoint | Wave and topology filters, joined by physical connections | One circuit with pins |
| Microsoft's samples | SysVAD, Simple Audio Sample | AudioCodec |
| In Rust | 43 interface tables can be generated; the objects must be written by hand | Types can be generated; the calls go through a function table |

**ACX fits.** ACX 1.1 and the app have the same minimum: Windows 10 2004. Power,
removal and object lifetime go through WDF, as in the USB driver.

**The main risk is Windows 10.** Microsoft documents ACX 1.1 for version 2004,
but far fewer drivers use ACX than PortCls. The driver works on Windows 11.
We have no Windows 10 VM yet, so this risk remains. PortCls is the fallback.

### What Rust offers today

`wdk-sys` 0.5.2 has bindings for GPIO, HID, parallel ports, SPB, storage and
USB, but none for audio. We found no open issue about audio in the
windows-drivers-rs repository. We tried both models against the headers of
WDK 10.0.26100:

- **ACX:** bindgen generates all types. It skips the functions, because the
  headers define them as inline calls through a table. The build script
  generates those calls. `acxstub.lib` exists for x64 and ARM64, and links.
- **PortCls, headers read as C++:** bindgen generates the function table of
  `IUnknown` only. The derived interfaces come out as empty wrappers, so
  methods such as `Init` and `NewStream` are missing.
- **PortCls, headers read as C:** bindgen generates 43 complete interface
  tables. We would still have to write reference counting, `QueryInterface`
  and aggregation in unsafe Rust. Microsoft's helper library for that is C++.

### Memory integrity (HVCI)

The driver allocates only non-executable pool and has no writable code. That
is what HVCI requires, but the WDK's HVCI tests have not run yet.

## From the speaker to the microphone

Every cable copies what its speaker plays into a small buffer (128 KB, 170 ms of
the largest format). Every recording stream copies it out again. The code
without WDK calls is in the crate `packet-clock`, module `cable`.

**One clock.** Both ends count the same performance counter at the same nominal
rate. The distance between them is set when a recording meets a playing
stream, and then stays. Nothing drifts, so nothing has to be resampled.

**The clock can wait.** A sound card's clock never stops, so a late program
loses audio. A cable has no hardware clock. Instead, [cable time](#cable-time)
pauses until the program has caught up.

**Silence.** The microphone's clock always runs. While nothing plays, apps
record silence at the normal pace.

**Formats.** Both ends offer the same 12 formats. The driver never resamples:

| Situation | What the recording gets |
|---|---|
| Same format | The same samples |
| Same rate, more bits | The same values in a larger container |
| Same rate, fewer bits | The upper bits, without dither |
| Another rate | Silence. A recording that starts while something plays at another rate gets an error instead |

**The speaker decides the rate.** Playback is never refused because of a
recording. Refusing it would let a forgotten recording app block all sound.

**In shared mode, Windows hides most of this.** Its audio engine runs each end
at the rate chosen in the sound settings and converts what apps play or
record. The two ends must have the same rate there. To rule out a mismatch,
limit a cable to one rate: `audio-cable rate 1 48000`. Then both ends offer
only this rate.

**A new rate needs new endpoints.** Windows asks an endpoint for its formats only
when it is new, and keeps the answer. After a mere restart with another rate,
shared mode failed to open. The library therefore installs the driver on the
cable again, and Windows creates new endpoints. After `rate <number> all`, both
ends keep the last rate until someone changes it in the sound settings.

**Copy-protected audio** is recorded as silence, as on the private device. See
[Protected audio](#protected-audio).

**The microphone and the private device work at the same time.** The private device
delivers audio when an app writes it. The microphone delivers audio at playback
time.

### Delay through the cable

Calculated, with `P` as the period:

| Player | From the app's write to the recorded packet |
|---|---|
| Event-driven | `P` until the audio plays, then up to `P` until the recording's packet is full: 10 to 20 ms with 10 ms, 3 to 6 ms with 3 ms |
| Timer-driven | Most of the app's own buffer, then up to one period of the recording |

In the VM we measured medians of 10 to 21 ms for event-driven streams with
10 ms, and 2.6 to 6 ms with 3 ms. Timer-driven streams took 103 to 118 ms, because
the test program fills a large buffer.

In shared mode, the audio engine adds its own buffers on both sides. We have not
measured that yet.

### Cable time

Both ends count cable time: the performance counter minus the time the cable has
waited. A [rate correction](#clock) also changes cable time. The code is in
`packet-clock`, module `hold`.

| When | What cable time does |
|---|---|
| The PC stalled, so a stream's timer fires late: by more than 1 ms, or a third of a packet if that is shorter | Continues as if the timer had been only that late |
| The playing program has not written the next packet | Stops before that packet, for up to 100 ms |
| A recorded packet has ended, but the driver has not reported it yet | Continues for at most the same 1 ms |

A program that is still late after 100 ms gets no more time. Silence then replaces
the program's audio, as before. The cable waits for the program again after the
program has written 100 packets.

**Why this is right for a cable:** the audio arrives late instead of never. Both
ends wait together, so the delay between them does not grow.

**What waiting costs:** while the cable waits, its streams run slower than the PC's
clock. They do not catch up later, except while a program
[writes to the microphone](#writing-to-the-microphone). A video player that times its picture by the PC's
clock has to adjust, as it does for any sound card. On a PC that never stalls, the
cable never waits. In the VM, the cable waited 14 s in one hour, about 0.4 %,
while the host was idle. The cable also waits while someone records and nothing
plays, so a recording of silence gets shorter too.

**What waiting cannot fix:** Windows does not tell the driver when a recording
program has read a packet. A recording program can also be late while the rest of
the PC runs normally. Such a program still loses audio. This happened in a
three-hour run in the VM, with the host 67 % busy on average. The recording lost 30
packets of 10 ms in 19 places. The driver's counters stayed at zero, because the
driver cannot see such a loss.

The test tool now shows this kind of loss directly. Windows skips exactly the
missing packets, each time after the recording program reads late. Windows keeps
only two packets, so the program has less time with a short period. With a 3 ms
period, 10 of 59 runs of 20 s lost 1 to 4 packets in the VM.

`audio-cable status` shows how long a cable has waited.

### Writing to the microphone

BlueCaster can write the headset's microphone directly into a cable. Other programs
then record the headset from the cable's microphone. Without this, BlueCaster plays the
microphone to the cable's speaker, as it does with every other device.

**In the driver** (`WRITE` in `audio-driver-proto`, module `write`):

- **Request:** each `WRITE` has a header with the format and the requested delay, then whole
  stereo frames, up to 16 KB. An empty `WRITE` only reserves the microphone. Only SYSTEM
  and administrators can open the device.
- **Owner:** the first program that writes owns the microphone until it closes the device.
  A cable has either a reader or a writer, never both.
- **Speaker:** the speaker keeps running while BlueCaster writes, but nobody hears what is
  played to it. We first planned to refuse one of the two, but then a program that happens
  to open the speaker could block the headset's microphone.
- **Samples:** the driver does not change them. The speaker's volume and copy protection do
  not apply to them. When BlueCaster stops writing, the recording is silent.
- **Sample rate:** the driver does not convert it. The answer to each `WRITE` contains the rate of
  the recording program, and BlueCaster converts to that rate from then on.
- **Delay:** the answer also contains how many frames were still waiting. If none are left, the
  next frames start again at the requested delay. If far too many are waiting, the driver drops
  some.
- **After a stall:** when the cable has [waited](#cable-time) for a late recording program,
  the writes pile up. Cable time then runs 1/16 faster until the cable has caught up. Without
  this, every stall increased the delay permanently. The cable catches up at most the length
  of its buffer. After the PC has slept, the rest of the wait stays. Since protocol 2.4, the
  answer to each `WRITE` also contains how many of the waiting frames will go away this way.
- **When BlueCaster stops writing:** the cable waits for the playing program again. If that
  program hung in the meantime, cable time stops where it is for up to 100 ms, then continues.

**In BlueCaster** (`audio-render`, module `cable`):

- **Clock:** the headset sets the pace. `rate::Control` calculates a correction from the number of
  waiting frames, and BlueCaster sends it with `SET_RATE`. The microphone then runs at the
  headset's pace, as a USB microphone does. No sample is dropped or repeated. BlueCaster
  ignores the frames that the cable catches up with after a stall. When BlueCaster still counted
  them, a stall of 50 ms was enough to push the correction to its limit of 1000 ppm. With an
  older driver, BlueCaster still counts them, because that driver does not report them.
- **When a stall loses audio:** the correction stays steady only if the delayed audio still
  arrives. If the audio is lost, the correction slows the microphone down, by up to 1000 ppm,
  because the cable's buffer would otherwise run empty.
- **Delay:** 40 ms, which is also the default for other output devices. Shorter values are
  untested, so "Use a shorter buffer for calls" does not change this delay.
- **When it is used:** the microphone's output device is one of our cables, the cable is
  turned on in developer mode, and BlueCaster runs as a service or as administrator.
  Otherwise, and after any error at the start, BlueCaster plays to the cable's speaker.
- **No loops:** BlueCaster refuses to use the same cable as the source and for the
  microphone.

## Several cables

There is no limit on the number of cables. We compared two ways to build them:

| | One device per cable | One device with N pairs of circuits |
|---|---|---|
| Add or remove one | Only that device starts or stops | The one device has to change while the others play |
| Restart or rename one | Interrupts one cable | Interrupts all of them |
| Endpoint IDs and per-app choices | Each belongs to its own device, which no other cable touches | Depend on the driver giving every pair the same name again |
| Number and name | The instance ID and the device's name, kept by Windows | A list of our own, which can disagree with Windows |
| Cost | About 128 KB of non-paged memory, two circuits and two hidden child devices | The same without the devices |
| A bug in one cable | The driver is shared, so it can stop Windows either way | The same |

**We choose one device per cable.** The driver then needs no list of cables:
everything a cable has is in its device's context. The only cost is one more
entry in Device Manager.

**The number** is the last part of the instance ID, such as
`ROOT\BLUECASTERAUDIO\0003`. It stays until the cable is removed. The tool takes
the lowest free number, so a number can be used again later.

**The practical ceiling** is Windows, not the driver. In the VM, 64 cables worked,
and adding one still took under a second. We have not seen how Windows' sound
settings cope with so many devices.

**Endpoint IDs.** They survived every restart of the VM and every rename.
**Every driver update changed them**, and so does a new sample rate. Apps that
remember a device by its ID lose their choice then.

This is how Windows works, not a mistake in the driver. Microsoft documents that
an endpoint ID changes with every driver update. Windows creates new
endpoints even when the same driver is installed again, and copies the user's
settings to them. We know of no supported way to prevent this.

Windows 11 24H2 adds a **stable ID** for this purpose. It is the property
`PKEY_AudioEndpoint_StableId`, `{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},12`. Windows
creates the ID, so the driver does not have to set anything. Programs can open an
endpoint with the stable ID, just as with the normal ID. The registry does not contain
the stable ID. Read it from the endpoint's property store, as `audio-check ids` does.

| In the VM, with four cables | Endpoint IDs | Stable IDs |
|---|---|---|
| Five driver updates | New | Unchanged |
| `rate` | New for that cable | Unchanged |
| Remove all cables, then add them again | New | New |

In the first three updates, each cable also kept its own volume. We did not check the
volume in the other two.

**BlueCaster's profiles store the stable ID** alongside the endpoint ID (`follow_outputs` in
`crates/app/core/src/profiles.rs`). When an endpoint ID no longer exists, BlueCaster finds
the device by its stable ID and saves the new endpoint ID. BlueCaster uses the same method
(`follow_devices`) for the source of the last broadcast (`auracast_last.json`) and the PC
audio link's microphone output (`settings.json`). There are two limits:

- Following a device requires Windows 11 24H2 or later. Even then, Windows does not
  guarantee a stable ID for every device.
- A BlueCaster version that stores stable IDs must have run at least once before the
  update.

To test this with real cables, run the ignored test below before and after an update,
with the same folder both times:

```powershell
$env:BLUECASTER_FOLLOW_DIR = 'C:\bc-test\follow'
cargo test -p bluecaster-core-exe real_outputs_are_followed -- --ignored --nocapture
```

The first run saves one profile for each cable. The second run checks that every profile
still names the right cable, and prints how many profiles have a new endpoint ID.

Rust is not installed in the guest. Copy the compiled test program there, set the same
variable, and run the program with `real_outputs_are_followed --ignored --nocapture`.

**Each cable has its own reference strings**, such as `BlueCasterSpeaker0003` and
`BlueCasterMicrophone0003`. When Windows copies the settings, it finds the old
endpoint by the hardware ID and the interface's reference string. Microsoft says
that the copy does not work correctly if several devices share both. The driver
therefore registers its interfaces itself (`src/interface.rs`), with names made
from the cable's number. An INF can only give all cables the same names.

With shared strings, one driver update and `rate` also worked in the VM. We changed
the strings anyway: older Windows versions may behave as documented, and changing
the strings after a release would create new endpoints once more. **The strings must
never change after the first release.**

**The private device** of a cable is the child of its device. A program finds
the cable's number through the parent's instance ID and does not have to open
anything (`audio-cables`, module `private_device`). A second child
device only [reports the status](#status-without-administrator-rights).

**The circuits' component IDs** are the same in every cable. Microsoft's
documentation does not say whether that is allowed. It works in the VM.

**The name** is in the device's hardware key, in the value `CableName`. Windows
clears a device's own name whenever a driver is installed or updated, so the
driver sets the name again at every start. The endpoints show this name, and a
rename changes existing endpoints too.

## Managing cables

The crate `drivers/bluecaster-audio/cables` holds the rules. The command-line
tool `audio-cable` and BlueCaster's helper `bluecaster-driver.exe` use it today.
A standalone settings app would call the same functions.

| Operation | Administrator | Effect on audio |
|---|---|---|
| `list` | No | None |
| `add`, `remove` | Yes | This cable only |
| `rename` | Yes | Restarts this cable |
| `set_rate` | Yes | Restarts this cable and gives it new endpoints |
| `status` | No | None |

`status` returns the format that plays, the format that records, whether a
program reads the private device, and three counters: frames the app wrote too
late, frames a recording lost, and frames the reading program did not fetch in
time. It also returns the volume, the speed and whether the audio is
copy-protected.

**How each program gets the rights:**

- **The command-line tool** runs in an elevated prompt.
- **A standalone settings app** would show the list without elevation, and
  start itself elevated for a change.
- **BlueCaster** would send changes through its elevated helper,
  [`bluecaster-driver.exe`](#commands-of-bluecasters-helper).

### Status without administrator rights

A settings page refreshes constantly and cannot ask for administrator rights each
time. Every cable therefore has a second private device with its own interface
(`STATUS_INTERFACE_GUID`).

- **Access:** SYSTEM and administrators have full access. Users who are signed in at
  the PC or over Remote Desktop can only read. Services with other accounts and
  network logons have no access.
- **Requests:** the device answers `GET_VERSION` and `GET_STATUS`. It refuses
  everything else, even from an administrator. Nobody can use it to get audio or to
  change the speed.
- **What users can see:** formats, states, volume and counters. The status does not say
  which program plays or records, but Windows' audio sessions already show that. For
  the private device, the status only says whether a program reads it.
- **The driver's access list is not the last word.** If a device's setup class has an access
  list of its own, Windows uses that one instead. Up to protocol 2.2, both private devices
  were in the class System, whose list lets everyone in. Any user could therefore read
  the audio of a cable. Each device now has a class of its own. `audio-check access` shows
  the access list that Windows really uses, and fails if it is wrong.
- **A new access list needs a new class GUID.** Windows saves the driver's list with the
  class when it first creates the device, and keeps it after the last cable is removed. A
  later driver version with another list and the same GUID would still get the old list.
- **Open the device only briefly.** While it is open, Windows cannot remove or update
  the cable without a restart. Our programs close it after each answer.

**Copy Diagnostics** in BlueCaster has a line for each cable while the cable is turned
on in developer mode. The line has the cable's number but not its name.

### Commands of BlueCaster's helper

`bluecaster-driver.exe` has these commands for BlueCaster's own cables:

| Command | What it does |
|---|---|
| `audio-cable list` | Lists the cables and what each one does. The only command that needs no administrator rights |
| `audio-cable add [<name>]` | Adds a cable |
| `audio-cable remove <number>` | Removes a cable |
| `audio-cable rename <number> <name>` | Renames a cable and restarts it |
| `audio-cable remove-all` | Removes all cables and their records in Windows |

Put a name with spaces in quotes. The older command `remove-cable` is unrelated: it
removes VB-Audio's cables.

Like every command of the helper, these print one JSON object. With `--out <file>`,
the helper also writes the object to a file:

```json
{
  "ok": true,
  "command": "audio-cable list",
  "cables": [
    {
      "number": 1, "name": "Music", "state": "working", "problem_code": null, "sample_rate": null,
      "status": {
        "playing": { "sample_rate": 48000, "bits": 24 },
        "recording": null,
        "read_directly": true,
        "copy_protected": false,
        "volume_db": [-6.5, -6.5],
        "rate_ppm": -12.5,
        "waited_ms": 12,
        "late_frames": 0,
        "lost_frames": 0,
        "unread_frames": 0
      }
    }
  ],
  "exit_code": 0
}
```

- **`state`** is `working`, `not_started` or `problem`. With `problem`,
  `problem_code` is the code shown in Device Manager.
- **`sample_rate`** is `null` if the cable offers all rates.
- **`status`** is `null` if the cable does not run, or if its driver is older than
  version 2.2 of the private interface.
- **`playing`** and **`recording`** are `null` if no program plays or records.
- **`volume_db`** has the left and the right channel. `null` means silent.
- **`waited_ms`** and the three frame counters start at zero when the device starts.
  `late_frames` arrived too late from the playing program. `lost_frames` are missing
  from a recording. `unread_frames` were not read in time by the program that reads
  directly.
- **`add`, `remove` and `rename`** return the cable as `cable`, with its number. `add`
  and `rename` also return the name.
- **`reboot_required`** is `true` if a program still uses the cable. The change then
  takes effect after Windows restarts.

| Exit code | Meaning | `error.kind` |
|---|---|---|
| 0 | Done | |
| 1 | The driver package is not in the driver store | `driver_not_installed` |
| 1 | Windows or the driver reported an error | `windows`, `driver` |
| 2 | Wrong command line, or a name that is empty, too long or has control characters | `usage`, `bad_name` |
| 3 | The command needs administrator rights | `not_elevated` |
| 4 | There is no cable with this number | `no_such_cable` |
| 5 | Takes effect after Windows restarts (`reboot_required`) | |

The log contains the number of cables, but never their names.

### The page in BlueCaster (sketch)

- A list of cables: name, number, rate, and what plays and records right now.
- Buttons to add, rename and remove a cable, and a choice of the rate.
- A warning when the two ends use different rates or audio is lost.
- In a profile, each cable as an audio source.

Which *app* is playing or recording comes from Windows' audio sessions, not
from the driver.

## Two ways to install, one package

The cable will be offered in two ways: by a standalone installer, and as an
optional part of BlueCaster. Both install the same signed package, with the
same hardware ID. There is never a second set of cables.

**Who removes it.** Each product writes its name under one registry key, such as
`HKLM\SOFTWARE\BlueCasterAudio\Installed by`.

1. Installing adds the product's entry. If the driver is there already,
   nothing else has to happen.
2. Uninstalling removes the entry. As long as another product is listed, the
   driver and all cables stay.
3. The last product removes all cables, their leftover records and the package.

Cables belong to the user, not to a product. BlueCaster never removes a cable on
its own.

**Which version wins.** The newer one:

- An installer updates the package only if its `DriverVer` is higher. It never
  goes back to an older one.
- Programs ask the driver for its protocol version. A higher minor number only
  adds functions, which the driver lists as capabilities. An older BlueCaster
  therefore works with a newer driver.
- A higher major number breaks older programs, so both products must support it
  before either ships it.
- An update restarts every cable and gives it new endpoints. If one is in use,
  Windows may ask for a restart. Updates should therefore be rare, and the
  installer should say that apps may need the cable chosen again.

**In code**, these rules are in the module `package` of `audio-cables`, with unit tests.
`package_step` compares the versions, and `InstalledBy` keeps the list of
products. No installer uses them yet, and nothing reads or writes the registry key.

**Not decided yet:**

- **A driver that no product lists,** for example one added with `pnputil`. Does
  uninstalling BlueCaster remove it? `InstalledBy` returns the error `NotListed`
  in this case.
- **A cable still in use when the last product is uninstalled.** Windows removes the cable
  only at the next restart. Who removes the package after that?
- **The first cable.** The standalone installer adds one. Does BlueCaster's
  installer add one too if there is none?
- **The final name of the registry key,** and the name each product writes there.

`DriverVer` has a date and a version. We compare the date first, as Windows does when
it chooses between two packages, and as BlueCaster does for its USB driver.

**The private device without BlueCaster** is still there, but only SYSTEM and
administrators can open it, and nobody needs it for the cable to work. If we
widen the rule for BlueCaster, it also changes for everyone who installs the
standalone cable. That is a reason to let a SYSTEM service read the audio.

**A standalone installer** has to:

1. add the package to the driver store
2. add the first cable through the library
3. install the tool for managing cables, and its own uninstall entry
4. on uninstall, follow the rules above

**Leftover records.** Microsoft says that removing a device also removes its
children. In the VM, `pnputil` left the records of the private device behind. The
same is likely for the status device.
The library and `vm.ps1 remove` therefore remove them themselves.

### Names

The code and the devices use the current names: "BlueCaster Cable 1",
`BlueCasterAudio`. Before the first signed release, a public name has to be
chosen, because hardware IDs and services are hard to rename afterwards.

| Option | For | Against |
|---|---|---|
| BlueCaster Cable | Known name, clear origin | Sounds as if it needed BlueCaster |
| A name of its own | Clearly standalone | Has to be found, checked for trademarks and made known |
| BlueCaster Cable as product, neutral names inside | The product can be renamed later | Two names in the code |

### A repository of its own?

Everything stays in this repository for now.

| | This repository | Its own repository |
|---|---|---|
| Contract with BlueCaster | Changes with both sides in one pull request | Has to be released first, then used |
| Finding it | Hidden among BlueCaster's files | Own README, issues and releases |
| Tools and test VM | Shared with the USB driver | Copied, or a third repository |

Moving makes sense once the cable has releases and issues of its own. The
driver is already a separate workspace that takes one crate from the app,
`audio-driver-proto`. In the other direction, `bluecaster-driver.exe` takes the crate
`audio-cables`.

## Signing, and what "free" means

The source is free and open, and there is no limit on cables. But Windows only
loads a kernel driver that Microsoft has signed. The signature costs money and
paperwork for whoever publishes the driver, not for its users.

What Microsoft asks for (checked in December 2026):

- a Hardware Dev Center account for an organisation, with its legal details
- **an EV certificate** to register. The submissions themselves can be signed
  with a cheaper registered certificate

There are two kinds of signature:

| | Attestation | WHCP |
|---|---|---|
| Tests | None | Microsoft's test kit (HLK) for every supported Windows version |
| What Microsoft says | For testing purposes; not for retail through Windows Update | The recommended way |
| Loads on Windows 10 and 11 | Yes, according to the documentation | Yes |

**An open risk: the Windows Driver Policy.** Since April 2026, newer Windows 11
versions no longer trust old cross-signed drivers by default. Microsoft
writes that all new drivers have to go through WHCP. It does not say what that
means for attestation signatures. We should ask Microsoft before paying for
anything.

**Cheaper options.** A Microsoft moderator said in April 2026 that Artifact Signing
(formerly Trusted Signing) cannot replace the EV certificate. Programs that
sign open-source software for free exist, but we found none that says its
certificate works for the Hardware Dev Center. We also found no reliable
account of how other open-source drivers got their signature.

**What works without the signature:**

- building the driver, and loading it on a test PC in test-signing mode. This
  lowers the security of the whole PC, so we do not offer it to users
- an [ASIO driver](asio-dev.md), which runs in user mode

## Bit-perfect audio

"Bit-perfect" depends on how an app plays:

- **Exclusive mode:** the app writes straight into the driver's buffer. The
  samples arrive unchanged if the device offers the app's format.
- **Shared mode:** the Windows audio engine mixes all apps in 32-bit float,
  at one rate. It converts other rates, and may limit peaks close to full
  scale. The driver cannot turn this off. How a single app at full volume
  comes through has to be measured.

In the VM, exclusive mode was bit-perfect in all 12 formats, both to the
microphone and to the private device. We could not
measure shared mode, because Windows plays silence until someone signs in.

What the driver does for unchanged samples:

- **Raw mode only.** Windows drivers declare formats per signal processing
  mode. The speaker declares its formats only for raw mode, and the INF
  registers no effects. Windows picks the closest supported mode when an app
  asks for another one. On Windows 11, shared and exclusive mode both work
  this way.
- **Several rates.** The speaker offers 44.1, 48, 88.2 and 96 kHz, each with
  16-bit, 24-bit in 32-bit and 32-bit samples. In shared mode the user picks
  the rate in Windows' sound settings. We have not tried 32-bit float.
- **Volume control in the driver** (built only). Without it, Windows would scale
  the samples itself. See [Volume and mute](#volume-and-mute).

### Volume and mute

The speaker has a volume and a mute for each of its two channels. The volume goes
from -96 to 0 dB in steps of 1/8 dB, and the lowest position is silent. At 0 dB,
unmuted, nothing changes the samples.

The two ways out of the cable treat the volume differently:

| Way out | What it gets |
|---|---|
| Private device | The samples at full scale. Every packet's header says how loud the left and the right channel are meant to be |
| Microphone | Samples that already have this volume. The driver scales them, as a recording program cannot know the volume |

BlueCaster applies the volume from the header itself, in 32-bit float. It could
send the volume to the headphones instead, which would keep the full resolution.
That is [a decision for the owner](#open-questions-for-the-owner).

Both the driver and BlueCaster fade volume changes. Going from silence to full volume
takes 20 ms. The volume applies to audio as it leaves the cable. A recording follows
the slider at once, while the private device reports a new volume with the next packet.

A program written for version 1 of the interface would ignore the volume, and play
at full level even while the speaker is muted. Version 2 therefore refuses such
programs.

## Protected audio

A program can ask Windows to copy-protect what it plays. Windows then gives the
driver two rights for the stream, through `EvtAcxStreamAssignDrmContentId`.
Microsoft's pages describe them for real sound cards:

| Right | What a driver must do | For a cable |
|---|---|---|
| `CopyProtect` | [Prevent recording of what plays](https://learn.microsoft.com/windows-hardware/drivers/audio/drm-requirements). If one of the mixed streams has this right, [mute the path to the recording side](https://learn.microsoft.com/windows-hardware/drivers/audio/content-ids-and-content-rights) | Silence at the microphone and the private device |
| `DigitalOutputDisable` | Turn off digital outputs | Silence as well, because a program can send the audio anywhere |

So silence is the behaviour Microsoft documents, not an error. Either right alone is
enough. No setting turns this off. The driver does not pass the audio on to another
driver, so it does not need the `AcxDrm` functions.

**The rights belong to the audio, not to the moment:**

- **Protection starts:** everything that has not been played yet becomes silent,
  including the audio that is already in the buffer. The private device may have
  handed out that part before the rights came.
- **Protection ends:** audio written before that point stays silent, and so does one more packet. For a
  timer-driven stream, that packet is the whole buffer. The program may already have written
  that packet without telling the driver.
- **Pause:** the protection stays.
- **A new stream** starts without protection, even if the one before it was
  protected.
- **Several programs in shared mode** reach the driver as one mixed stream. If one
  of them is protected, Windows protects the whole mix until that program
  closes its stream or lifts the protection.

Each packet from the private device says whether it was silenced
(`FLAG_PROTECTED`), and `audio-cable status` shows a note. The logic is in
`packet-clock/src/rights.rs`, with unit tests.

**No licence is needed to test this.** Any WASAPI program can set the rights of its
own stream, as described under
[Protected User Mode Audio](https://learn.microsoft.com/windows/win32/coreaudio/protected-user-mode-audio--puma-).
`audio-check protected` does this. In the test VM, Windows gave the rights to our
test-signed driver without complaint, even with Driver Verifier on. That does not prove
the same for a normal PC, or for a player with a licence server. Microsoft's page says that
releasing the objects clears the protection. In the VM, the protection stayed until the program
set a policy that allows everything, or closed the stream.

### Microsoft's DRM test

The test kit (HLK) has a test called
["Audio Codec - DRM Test"](https://learn.microsoft.com/windows-hardware/test/hlk/testref/5bc47d11-e275-4309-aa8a-e0ecd0aa76fb).
**We have not run it.** What we found out in December 2026:

- **The requirements no longer contain its rule.** The test's page names
  `Device.Audio.Base.DRM`. The WHCP requirements for Windows 10 1607 and 2004, and
  for Windows 11 24H2 and 25H2, do not contain it.
- **Of the official test lists we read, only the one for Windows 10 1607 has the
  test,** although the 1607 requirements do not mention it. The lists for
  1703, 2004, 24H2, 25H2 and 26H1 do not. So a WHCP signature for Windows 11 should
  not depend on it. We do not know whether today's kit still contains the test.
- **An extra signature attribute exists.** An INF can ask for `DRMLevel = 1300` in its
  [SignatureAttributes section](https://learn.microsoft.com/windows-hardware/drivers/install/inf-signatureattributes-section).
  Microsoft adds the attribute only if the submission contains the passed tests, so
  attestation signing cannot provide it. Our INF does not ask for it. In the VM, `audio-check protected`
  worked without it.
- **What the test checks:** that the driver has DRM level 1300 and does not call
  `DrmForwardContentToFileObject`. Our driver makes no such call.

**The test cannot run in our test VM.** Microsoft does not support test systems in
VMware, and normally asks for 300 GB of disk space per machine. The test needs:

1. **A controller:** Windows Server 2016 in English, which works with old and new kits, with
   the desktop, 4 GB of memory and 300 GB of disk space. Microsoft's ready-made VHLK for Hyper-V is
   smaller: it needs 120 GB on the host.
2. **A test PC:** a real PC with no data you need to keep, with English Windows
   and 300 GB of disk space. Secure Boot has to be off, and test-signing mode on.
3. **A network** that connects both. Without a domain, both need the Guest account.

Steps:

1. Ask Microsoft's hardware support whether protected audio still needs a DRM
   signature, and which test proves it. If the answer is no, stop here.
2. Install the kit for the test PC's Windows version on the controller. The listed
   test needs the kit for Windows 10 1607.
3. On the test PC, install the kit's client from the controller's `HLKInstall` share.
   Then install the signed test package and run `audio-cable add`.
4. On the test PC, run `audio-check protected copy exclusive event 6`.
5. In HLK Studio, create a project and a pool with the test PC, and set the PC to
   Ready. Select the cable in the device manager view, and look for "DRM" in the tests.
6. Run "Audio Codec - DRM Test". It takes about 8 minutes.
7. Keep the `.hlkx` package and the test's log. If the test fails because of the
   DRM level, add the signature attribute to the INF and try again. We do not know
   whether a test-signed package can have it. If the test is missing, note that and the kit's version.

## Delay

Windows sends audio to a driver in packets. The length of a packet, the
period, decides most of the delay.

- **The default period is 10 ms.** On Windows 11, the shared engine offers only
  this period today, while exclusive mode goes down to 3 ms. The driver can offer shorter ones through
  the device property `DEVPKEY_KsAudio_PacketSize_Constraints2`, which must
  be set before Windows enables the audio interface.
- **An app has to ask for a short period** through `IAudioClient3`. As soon as
  one app does, all apps on that endpoint and mode use the short period.
  BlueCaster could request it by keeping a silent stream open. Whether that
  works well has to be tested.
- **Exclusive mode** can use short periods too, and bypasses the engine.
- **Event-driven streams** use two packets: Windows writes one while the
  other plays. The INF enables them. Timer-driven apps use one packet.
- **About 2 to 3 ms is a realistic minimum.** Even a high-resolution kernel
  timer can fire about 1 ms late. For comparison, Windows' own HD Audio
  driver supports 128 samples (2.66 ms at 48 kHz).

Shorter periods bring nothing while BlueCaster encodes in rounds of about
10 ms. That stage of the app has to change at the same time.

## From the driver to BlueCaster

| Way | Delay after Windows writes a packet | Risk |
|---|---|---|
| Loop the speaker into a recording endpoint, as cables do | One more packet period and a second pass through the audio engine | Low, but it adds an endpoint users see, and more conversions |
| **Pending reads on a private interface** | One thread wake-up | Low. The USB driver works this way |
| Shared memory and an event | One thread wake-up, without the copy | High. The driver must manage memory mapped into an app that can exit at any time |

**We choose pending reads.** The app keeps several overlapped reads open. The
driver copies each packet into the next read and completes it. If the app
exits, Windows cancels the reads. One copy of a 10 ms packet is under 4 KB at
48 kHz, so shared memory would save very little. It can still be added later
as an optional capability.

**When a read completes.** Windows calls `EvtAcxStreamSetRenderPacket` right
after it wrote a packet. The driver can pass the packet on at that moment,
because no real speaker has to play it first. That saves up to one period.
In the VM, the audio reached the reader 0.07 ms after the app wrote it
(median).

Three details came out of the tests:

- **The first packet is not announced.** Windows writes it before the stream
  starts, so the driver hands it over at the start.
- **Timer-driven streams never make this call.** The driver looks at their
  buffer every 3 ms and reads up to 15 ms ahead of the playing position. It
  must not wait until the audio was played, because the app may already have
  written new audio there. The delay is therefore most of the app's buffer.
- **An open reader keeps the device from being disabled or updated** until
  the next restart. The app has to close the private device when Windows
  announces the removal.

**The private device** is a child of the audio device. ACX handles the
requests of the audio device itself, and Windows' audio service must be able
to open that one. The child has its own access rule: SYSTEM and
Administrators. Several programs can open it, but only the first one
that reads gets the audio, until it closes the device.

**The contract** between driver and app is the crate `audio-driver-proto`,
with a version handshake and a check for every request. Every completed read
starts with a header: the stream, its format, the position in frames, the
time the audio was written and the [volume](#volume-and-mute). A jump in the position shows the app that audio
was lost because no read was pending.

### The source in BlueCaster

**None of this has run with the driver yet**, only with a simulated cable in the
unit tests of `audio-capture` (`src/cable.rs`). The Windows calls are in
`src/windows/cable.rs`.

- **Turning it on:** turn on developer mode, then **Show BlueCaster cable in Output
  Source** in Developer > Features. The device's Output Source list then offers
  **BlueCaster cable**, which is the cable with the lowest number. The core can read
  a cable by its number, but the app has no list of cables to choose from yet.
- **Access:** the core opens the private device itself, not the helper that runs as
  the signed-in user. This works when the core runs as BlueCaster's service or with
  administrator rights. Otherwise the app asks the user to add the service.
- **Format:** BlueCaster gets 32-bit float stereo at one rate for the whole stream.
  When an app plays at another rate, the source resamples. The other formats only
  change their container, without loss.
- **Reads:** 32 reads stay pending, which holds 320 ms of the usual 10 ms packets.
  If BlueCaster falls further behind, the source counts the missing frames from the
  jump in the position and reports them like the loopback sources do.
- **Removal:** when Windows wants to disable, update or remove the device, the source
  cancels its reads and closes the device before Windows gets its answer. For the next
  five seconds the source does not open any cable, so the stream's automatic retry
  does not block the update.

To test it in the VM, run `bluecaster-core` from an elevated prompt with `-m cable`
(and `--audio-device 2` for cable 2), and check:

1. Audio plays, also after a change of format, and the log's `cable: totals` line shows
   no lost frames. `audio-check` cannot read the same cable at that time.
2. `audio-cable` can remove and update the cable while BlueCaster reads it, without a
   restart.
3. The delay, compared with loopback and the bundled cables.

## Clock

Windows audio has no clock of its own. The audio engine follows the packet
events and positions the driver reports, so **the driver is the clock.**

- **Without a correction:** the position comes from the performance counter at the nominal
  rate, minus the time the cable has waited (see [Cable time](#cable-time)). The
  timer only triggers the packet events. Before the cable could wait, the
  stream's clock stayed within 0.01 ppm of the performance counter for a
  minute in the VM.
- **The problem:** Bluetooth headphones and voice links run on their own
  clocks. Over time the app would have too many or too few samples. A
  difference of 100 ppm adds up to 360 ms in an hour.
- **The correction:** the app tells the driver how much
  faster or slower than the PC's clock to run the cable (`SET_RATE`). The
  driver accepts up to 1000 ppm either way. The speaker then runs exactly as
  fast as the headphones play, and nothing has to be resampled.
- **Not chosen:** letting the app trigger every packet. If the app stopped,
  every program playing to the device would hang.

The correction changes the [cable's time](#cable-time), so both ends of the cable
follow it. A change causes no jump, and rounding errors do not add up. Only the
program that reads or writes the cable directly can set the correction. When the program
closes the cable, the cable returns to the PC's clock.

**Who knows the difference?**

- **LE Audio:** BlueCaster already measures the difference and corrects it by resampling. When
  BlueCaster reads a cable, the cable follows this measurement and the resampler
  stays off. While nothing plays, the resampler does the work as before.
- **Classic Bluetooth, during a call:** the headset asks for a packet every 7.5 ms. If the
  queue of waiting samples gets longer or shorter, BlueCaster corrects the cable
  (`voice-link`, module `uplink`). With other sources, BlueCaster drops or repeats a
  sample now and then.
- **Classic Bluetooth, aptX Adaptive with source timing:** each packet says when to play it,
  on the clock of the Bluetooth link. BlueCaster reads that clock every few seconds,
  and after two minutes the cable follows it (`link_clock_rate.rs` in the core).
- **Classic Bluetooth, everything else:** the cable stays on the PC's clock, as every
  other source does. A2DP does not report how fast the headphones play, so the headphones have
  to even out the difference. We considered three estimates, and use none of them:
  - *The delay the headphones report:* most send it once, and the values are rounded.
  - *The link's clock:* when the PC is the central device, this is the clock of the PC's own
    adapter. It says nothing about the headphones.
  - *The headphones' own Bluetooth clock* (Read Clock Offset): it has steps of 1.25 ms, so
    a useful value takes minutes. We also do not know whether headphones play from
    the same crystal. A wrong guess would make things worse. Measure this with real
    headphones first.
- **Other programs** can find the difference from how full their own buffer is. The
  crate `audio-driver-proto` has a controller for this (`rate::Control`). BlueCaster
  uses it for calls and for the headset's microphone.

The arithmetic is in its own crate, `packet-clock`. Its tests run without the
WDK. They play for six hours with clocks that are up to 900 ppm off or drift as they
warm up. A buffer of 40 ms stays within 10 ms of its target.

## Installation

The device has no hardware, so something has to create it.

| | Persistent device (`ROOT\BlueCasterAudio`) | Software device (`SwDeviceCreate`) |
|---|---|---|
| Created by | An elevated program, once | A process with administrator rights |
| Lifetime | Until it is uninstalled | Until the handle closes, unless its lifetime is changed |
| Default device choice | Kept | Windows switches to another device whenever this one disappears |

**We choose the persistent device.** The library creates it with its final
instance ID and installs the driver from the driver store on this device only.
Tools such as `devcon` install on every device with the hardware ID, which
would interrupt the other cables.

The INF:

- uses the class `MEDIA` and starts at Windows 10 build 19041
- does not list the speaker's and the microphone's interfaces. The driver registers
  them, because each cable needs [its own names](#several-cables)
- names the device "BlueCaster"
- needs no coinstaller, because KMDF and ACX are part of Windows

One registration for [signing](#signing-and-what-free-means) covers this driver
and the USB driver.

## Stages

The cable and BlueCaster can move ahead separately. Everything in BlueCaster
stays in developer mode until the release.

1. **Skeleton** (done). Proves that an ACX driver can be written in Rust
   and packaged.
2. **First run in the test VM**, on Windows 11 (done) and on Windows 10 (open),
   with Driver Verifier. Proves that the speaker appears, that an app plays at the right
   speed, and that the driver unloads cleanly. Decides between ACX and
   PortCls for good.
3. **Contract crate and the read path** (done for exclusive mode). Adds the
   private interface, pending reads and silence for protected audio. A test
   tool compares the received samples with the played ones. Shared mode is
   still open.
4. **The cable** (done in the VM for exclusive mode). Adds the microphone, any
   number of cables, the library and the command-line tool. The
   [VM checklist](#vm-checklist) lists what is open.
5. **BlueCaster as a reader** (runs in the VM). Adds a
   [developer-mode audio source](#the-source-in-bluecaster) beside loopback and the
   bundled cables. Still open: a run with real headphones, the delay of all
   three, and choosing among several cables.
6. **Two installers** (rules done, installers open). The standalone one, and the
   optional part of BlueCaster, with the
   [rules above](#two-ways-to-install-one-package).
7. **The page in BlueCaster**, and the same functions in a standalone app. The
   [helper's commands](#commands-of-bluecasters-helper) and the
   [status](#status-without-administrator-rights) for the page are done. The page itself
   is open.
8. **More formats and a volume element** (done). Proves bit-perfect
   playback up to 96 kHz.
9. **Short periods** (open) **and rate correction** (done in the VM), together with shorter encoding
   rounds in the app. Proves the lower delay and hours of playback without
   drift.
10. **[Writing to the microphone](#writing-to-the-microphone)** (runs in the VM). Still open:
    a call with a real headset.
11. **More than two channels.**
12. **Release**, once signing exists. The bundled cables stay until the new
    device has proven itself.

[ASIO](asio-dev.md#stages) has its own stages and does not have to wait for these.

## VM checklist

Run with Driver Verifier on, as in the
[driver's README](https://github.com/SeiyaFunaokaJP/BlueCaster/blob/develop-v3.x/drivers/bluecaster-audio/README.md#testing-in-the-vm).

**Still open:**

1. `loop shared event 60` with someone signed in to the guest. Sign in at the VM's
   console, then run on the host
   `.\vm.ps1 run 'C:\bc-test\audio\audio-check.exe loop shared event 60'`.
2. The default device after a restart, and Windows' sound settings with 32 cables
   and more. Both need someone signed in.
3. Let a real PC sleep and wake up while audio plays and records. The VM cannot
   show this: when the guest goes to sleep, VMware suspends the whole VM. We tried
   sleep in the VM once. Windows did not crash and all cables were still there, but
   both test programs gave up because they got no event for a second. We do not know
   whether a stream continues after wake-up. **Do not repeat the sleep test in the
   test VM.** When the VM resumes, VMware takes the USB Bluetooth adapter named in
   its settings away from the host.
4. Record for several hours without playing, then play.
5. `protected copy exclusive event 6` on a real PC, and a player with real protected
   content. In the VM, we only ran the first test.
6. `loop exclusive event 3600` on a real PC, then `audio-cable status 1`. Note how
   long the cable waited. In the VM it was about 0.4 % of the time.
7. Windows 10, ARM64 and a real PC. On each one, in test-signing mode:

   ```powershell
   pnputil /add-driver bluecasteraudio.inf
   .\audio-cable.exe add
   .\audio-check.exe formats
   .\audio-check.exe loop exclusive event 60
   .\audio-check.exe cycle 15
   ```

   On Windows 10, also set a volume on two cables, update the driver, and check that
   both volumes are still there.

8. **Volume and mute:**
   - With someone signed in: move the slider and press mute while music plays, and
     record the microphone. The recording has to follow without clicks, and has to be
     silent while muted.
   - Set two cables to different volumes and mute one of them. Restart Windows, and
     check that `audio-cable status` still shows the same volumes. After a driver update,
     it did.
   - Read a cable with BlueCaster and mute its speaker. The headphones have to go
     silent.
9. **Rate correction with real headphones:**
   - An hour of LE Audio from a cable. The log has to show
     `cable: runs ... ppm against the PC's clock` after each `CIS pacing` line, and
     the number of underruns must not grow.
   - A call of an hour with a cable as the source. The uplink's `dropped` and `duplicated`
     must not grow after the first minute.
   - An hour of source-timed aptX Adaptive from a cable. After two minutes, the log should
     no longer say `times to play ... off the piconet clock`.
10. **The headset's microphone in a cable:** a call of an hour in which another program
    records the cable. On a real PC, check whether less than 40 ms of delay is enough.
11. **Status without administrator rights:** sign in as a standard user who is not
    an administrator, at the PC and over Remote Desktop:
    - `audio-check status 10`, `audio-cable status 1` and
      `bluecaster-driver audio-cable list` have to work.
    - `audio-check misuse` has to fail with error 5 (access denied).
    - Read a cable with BlueCaster, then use **Copy Diagnostics**. The text has to have a
      `[BlueCaster cables]` section with the format, and with `read directly yes`.

In one early run with 8 cables, a recording could not be opened (0x88890008,
unsupported format). The error did not happen again in 12 runs, and we do not know
the cause.

**Repeat after every change to the driver:**

1. `formats`, `cycle`, `misuse`, `access`, `abandon`, `abandon write` and `pause`.
2. `compare` and `loop` in all 12 formats, with `event` and `timer`, and
   `volume exclusive event 5`. `write` with 16, 24 and 32 bits, `write-ends 15` and
   `write-hang 20`.
3. `restarts exclusive event 50` and `restarts exclusive timer 50`.
4. `loop` on two cables at the same time, while a third one is added, renamed,
   limited to one rate and removed.
5. `protected copy`, `digital` and `both`, in exclusive mode with `event` and
   `timer`, and `protected copy shared event 6`.
6. After `rate`, `play shared` works at the new rate.
7. After a restart: same numbers, names, rates and endpoint IDs.
8. After a driver update: `audio-check ids` shows new endpoint IDs, but the same stable IDs.
9. `vm.ps1 remove` leaves no device behind, also under `BLUECASTERAUDIO`.

**Before signing:** decide about Microsoft's DRM test. See
[Microsoft's DRM test](#microsofts-drm-test).

## Open questions for the owner

1. **Windows 10:** if ACX does not work reliably there, should the device be
   for Windows 11 only, or should we write a PortCls version?
   We suggest Windows 11 first, and deciding after a test on Windows 10.
2. **Signing:** who registers with Microsoft's Hardware Dev Center, and who pays
   for the EV certificate? We suggest asking Microsoft first whether
   attestation is still enough. No stage before the release depends on it.
3. **Name:** which public name does the cable get? It has to be fixed before the
   first signed release.
4. **Who may read the audio directly?** BlueCaster's core runs as the signed-in
   user, but only SYSTEM and administrators can open the private device. We
   suggest a service in between, and the microphone end where no service runs.
   A wider rule would be simpler, but would apply to everyone who installs the
   cable alone. Only the [status](#status-without-administrator-rights) is open to
   everyone who is signed in. The developer-mode source follows this so far: it needs BlueCaster's
   service or administrator rights, and has no microphone end to fall back on.
5. **Default format:** 48 kHz with 24-bit samples, as now? We suggest keeping it,
   as most apps use 48 kHz. Each cable can be limited to another rate.
6. **Volume:** should the Windows volume of the speaker control the headphones'
   volume when BlueCaster reads the cable? Today BlueCaster applies the
   volume to the samples. The driver already provides what both options need.
7. **ASIO:** should BlueCaster get an [ASIO driver](asio-dev.md), under which
   licence?

## Sources

Microsoft Learn:

- [ACX version overview](https://learn.microsoft.com/windows-hardware/drivers/audio/acx-version-overview)
- [ACX overview](https://learn.microsoft.com/windows-hardware/drivers/audio/acx-audio-class-extensions-overview)
- [ACX streaming](https://learn.microsoft.com/windows-hardware/drivers/audio/acx-streaming)
- [AcxRtStreamNotifyPacketComplete](https://learn.microsoft.com/windows-hardware/drivers/ddi/acxstreams/nf-acxstreams-acxrtstreamnotifypacketcomplete)
- [EVT_ACX_STREAM_SET_RENDER_PACKET](https://learn.microsoft.com/windows-hardware/drivers/ddi/acxstreams/nc-acxstreams-evt_acx_stream_set_render_packet)
- [EVT_ACX_STREAM_ALLOCATE_RTPACKETS](https://learn.microsoft.com/windows-hardware/drivers/ddi/acxstreams/nc-acxstreams-evt_acx_stream_allocate_rtpackets)
- [Low latency audio](https://learn.microsoft.com/windows-hardware/drivers/audio/low-latency-audio)
- [Audio signal processing modes](https://learn.microsoft.com/windows-hardware/drivers/audio/audio-signal-processing-modes)
- [KSAUDIO_PACKETSIZE_CONSTRAINTS2](https://learn.microsoft.com/windows-hardware/drivers/ddi/ksmedia/ns-ksmedia-_ksaudio_packetsize_constraints2)
- [PortCls support by operating system](https://learn.microsoft.com/windows-hardware/drivers/audio/portcls-support-by-operating-system)
- [IMiniportWaveRTStreamNotification](https://learn.microsoft.com/windows-hardware/drivers/ddi/portcls/nn-portcls-iminiportwavertstreamnotification)
- [High-resolution timers](https://learn.microsoft.com/windows-hardware/drivers/kernel/high-resolution-timers)
- [EVT_ACX_STREAM_GET_CAPTURE_PACKET](https://learn.microsoft.com/windows-hardware/drivers/ddi/acxstreams/nc-acxstreams-evt_acx_stream_get_capture_packet)
- [Endpoint ID strings](https://learn.microsoft.com/windows/win32/coreaudio/endpoint-id-strings)
- [PKEY_AudioEndpoint_StableId](https://learn.microsoft.com/windows/win32/coreaudio/pkey-audioendpoint-stableid)
- [How Windows moves endpoint settings to a new driver](https://learn.microsoft.com/windows-hardware/drivers/audio/operating-system-upgrades)
- [DRM requirements](https://learn.microsoft.com/windows-hardware/drivers/audio/drm-requirements)
- [Content IDs and content rights](https://learn.microsoft.com/windows-hardware/drivers/audio/content-ids-and-content-rights)
- [ACXDRMRIGHTS](https://learn.microsoft.com/windows-hardware/drivers/ddi/acxstreams/ns-acxstreams-acxdrmrights)
- [Protected User Mode Audio](https://learn.microsoft.com/windows/win32/coreaudio/protected-user-mode-audio--puma-)
- [INF SignatureAttributes section](https://learn.microsoft.com/windows-hardware/drivers/install/inf-signatureattributes-section)
- [Audio Codec - DRM Test](https://learn.microsoft.com/windows-hardware/test/hlk/testref/5bc47d11-e275-4309-aa8a-e0ecd0aa76fb)
- [WHCP requirements](https://learn.microsoft.com/windows-hardware/design/compatibility/whcp-specifications-policies)
  and the [official test lists](https://aka.ms/HLKPlaylist)
- [SetupDiCreateDeviceInfo](https://learn.microsoft.com/windows/win32/api/setupapi/nf-setupapi-setupdicreatedeviceinfow)
- [DiInstallDevice](https://learn.microsoft.com/windows/win32/api/newdev/nf-newdev-diinstalldevice)
- [DiUninstallDevice](https://learn.microsoft.com/windows/win32/api/newdev/nf-newdev-diuninstalldevice)
- [Register for the Hardware Program](https://learn.microsoft.com/windows-hardware/drivers/dashboard/hardware-program-register)
- [Code signing requirements](https://learn.microsoft.com/windows-hardware/drivers/dashboard/code-signing-reqs)
- [Driver signing offerings](https://learn.microsoft.com/windows-hardware/drivers/dashboard/driver-signing-offerings)
- [Attestation signing](https://learn.microsoft.com/windows-hardware/drivers/dashboard/code-signing-attestation)
- [The Windows Driver Policy](https://support.microsoft.com/en-us/windows/hardware/drivers/the-windows-driver-policy) (support.microsoft.com)
- [Artifact Signing and the EV certificate](https://learn.microsoft.com/answers/questions/5866910)
  (a moderator's answer, not documentation)
- [SwDeviceCreate](https://learn.microsoft.com/windows/win32/api/swdevice/nf-swdevice-swdevicecreate)

Code and headers:

- WDK 10.0.26100: the ACX 1.1 headers, `portcls.h`, `ks.h`, `ksmedia.h` and
  `acxstub.lib`
- [Windows-driver-samples](https://github.com/microsoft/Windows-driver-samples)
  at commit `bc620750`, read for structure: `audio/Acx/Samples` (AudioCodec
  and Common) and the packet handling in `audio/sysvad`. No file was copied.
- [windows-drivers-rs](https://github.com/microsoft/windows-drivers-rs):
  `wdk-sys` 0.5.2, `wdk-build` 0.6.0 and the issue list
