---
title: BlueCaster and ASIO (developer note)
layout: default
nav_exclude: true
english_only: true
---

# BlueCaster and ASIO (developer note)

ASIO is an audio interface that music programs use instead of Windows' own. This
note looks at whether BlueCaster should offer an ASIO driver.

Status: **an investigation. There is no ASIO code**, and we did not read
Steinberg's headers or samples for it, only the licence, the README and the
usage guidelines.

## Recommendation

**Build an ASIO driver that hands the audio straight to BlueCaster**, without
the kernel driver (design A below). It needs no signature from Microsoft, so
it can reach users first. It is also the shortest path to the headphones.

It does **not replace the cable.** Browsers, games, players and chat programs
use Windows' audio and never see an ASIO driver.

The licence question comes first: see [Licence](#licence).

## What ASIO is

- **A DLL in the music program's process.** The program finds the drivers in
  the registry under `HKLM\SOFTWARE\ASIO`, where each one names a COM class.
  The DLL can talk to a kernel driver, a service or another program.
- **No kernel code.** Windows loads the DLL like any other, without a signature
  from Microsoft. We would still sign it as we sign our other files.
- **The program sees channels and two buffers.** The driver tells it when to
  fill the next one. The Windows audio engine is not involved, so nothing
  mixes, converts or limits the samples.
- **Installing needs administrator rights** once, because of the registry key.

| | Our cable | An ASIO driver |
|---|---|---|
| Works with | Every Windows program | Programs with ASIO support |
| Runs in | The kernel | The music program |
| Microsoft's signature | Required | Not required |
| Several programs at once | Windows mixes them | The driver has to do it itself |
| Bit-perfect | In exclusive mode | Yes |

**Programs with ASIO** are mainly music production software and some players.
OBS Studio added support in a 33.1 beta. Older Audacity versions could not ship
it because of the licence. We have not checked browsers, games and chat
programs one by one; we know of none that uses ASIO.

**Microsoft** is working on a new USB audio driver with an ASIO interface. It is
for USB audio interfaces and does not help with Bluetooth headphones.

## Licence

This is not legal advice.

**Facts** (Steinberg's SDK 2.3.4 of October 2025):

- The SDK comes under two licences. Developers choose one per product:
  Steinberg's own licence, or GPLv3.
- Steinberg's licence needs a signed agreement before anything is published.
  It does not allow passing on the SDK.
- The name "ASIO" and its logo are trademarks. Using them is optional under
  GPLv3. Whoever uses them has to follow the usage guidelines.
- The guidelines allow compatibility claims only for products developed with
  the SDK. They accept product names of the kind "X for ASIO", while the README
  rules out the word in product names. The two texts do not agree.

**Our reading:**

- BlueCaster is under MIT or Apache-2.0. SDK code cannot go into it on these
  terms.
- **A separate DLL under GPLv3 looks like the cleanest way.** It would have its
  own source folder and licence file, and talk to BlueCaster through shared
  memory only. BlueCaster itself would keep its licence. Whether shared memory
  is enough separation is a legal question.
- Steinberg's own licence would also work, but somebody has to sign it. Other
  people could then not build the DLL without signing it themselves.
- Writing the interface without the SDK is technically possible. Its legal
  position is unclear, and the guidelines would not let us call the result
  compatible. We advise against it.

## Two designs

```mermaid
flowchart LR
    host["Music program"] --> dll["ASIO driver<br>(DLL in the program)"]
    dll -->|"A: shared memory<br>and events"| core["BlueCaster"]
    dll -->|"B: private device"| cable["Cable<br>(kernel driver)"]
    cable --> core
    core --> phones["Bluetooth<br>headphones"]
```

| | A: straight to BlueCaster | B: on top of the cable |
|---|---|---|
| Needs Microsoft's signature | No | Yes, for the cable |
| Works without BlueCaster | No | Yes, as an ASIO end of a cable |
| Clock | BlueCaster, at the pace of the headphones | The cable's |
| Resampling | None | None, once the cable's rate can be corrected |
| Extra delay | One thread wake-up | A few packet copies more |
| Other programs hear it | No | Yes, through the cable's microphone |

**We recommend A.** B adds a kernel driver where none is needed. B can follow
later for people who want to connect a music program with OBS.

### How A would work

- BlueCaster creates the shared memory and two events: "buffer wanted" and
  "buffer ready". The DLL opens them, checks a version number and tells
  BlueCaster its format.
- BlueCaster asks for the next buffer when the encoder needs it, so the music
  program runs exactly as fast as the headphones.
- **If BlueCaster closes or hangs**, the DLL continues on a timer, so that the
  music program does not freeze. When BlueCaster returns, it sets the pace again.
- **Access:** the memory belongs to the signed-in user. Programs in a sandbox or
  started as administrator need extra checks.

### Delay

ASIO's short buffers do not make Bluetooth fast. The encoder, the radio link
and the headphones' own buffer add far more than one ASIO buffer of 1 to 10 ms.
The gain comes from skipping the audio engine and the cable. The DLL must report
the whole delay to the program, so that recordings and video line up. Playing an
instrument live over Bluetooth will still feel late.

### Several programs, 32-bit and ARM64

- **Several programs:** each one loads the DLL into its own process. BlueCaster would
  accept one at first and tell the others that the device is busy. Mixing can
  follow.
- **32-bit programs** need a 32-bit DLL with its own registry entry. Both can use
  the same shared memory if its layout has fixed sizes. Most music programs are
  64-bit today, so the 32-bit DLL can wait.
- **ARM64:** native programs need an ARM64 DLL, and emulated ones an x64 DLL. The
  SDK names Windows 11 on ARM64 as a supported platform.

## Stages

1. **Decide the licence** (question 1 below). No code before that.
2. **The shared memory** between BlueCaster and a test program, without ASIO.
   Proves the clock, the delay and what happens when either side disappears.
   This part is BlueCaster's own code and licence.
3. **The DLL for x64**, one program, stereo, in developer mode. Test it with at
   least two music programs.
4. **ARM64 and 32-bit**, more programs at once, and the headset microphone as an
   input.
5. **Design B**, if people ask for it.

## Open questions for the owner

1. **Licence:** a separate GPLv3 DLL, or an agreement with Steinberg? We suggest
   the GPLv3 DLL, after a lawyer or Steinberg confirmed the separation.
2. **Order:** ASIO first, because it needs no signature, or the cable first,
   because it works with every program? The cable has run in the VM since
   2026-12-24. We suggest starting ASIO now, while signing is sorted out.

## Sources

- [ASIO SDK](https://github.com/audiosdk/asio): `README.md`, `LICENSE.txt`,
  licensing agreement 2.0.5 and usage guidelines (October 2025)
- [Making music on Windows](https://devblogs.microsoft.com/windows-music-dev/making-music-on-windows/)
  (Microsoft, October 2024): the USB audio driver with ASIO
- [cwASIO](https://github.com/s13n/cwASIO): description of the registry entries,
  for 32-bit and 64-bit. Only its documentation was read, through a search
- [InprocServer32](https://learn.microsoft.com/windows/win32/com/inprocserver32):
  how Windows finds a COM class in a DLL
- [Audacity manual](https://manual.audacityteam.org/man/asio_audio_interface.html):
  ASIO and Audacity's licence
- [OBS Studio 33.1 beta 1](https://www.linuxcompatible.org/story/obs-studio-331beta1-adds-native-vst3-and-asio-audio-support/):
  ASIO support, as reported there

The statements about clocks, delay and several programs in "Two designs" are our
own design work, not taken from a source.
