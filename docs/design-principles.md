---
title: Design principles (developer note)
layout: default
nav_exclude: true
english_only: true
---

# Design principles
{: .no_toc }

These principles decide where new code goes, what a crate may depend on, and what the audio path may do. [Architecture](architecture) describes what exists today.

Each rule here is either checked by a tool or marked as a goal. "Planned later" in a heading or "Not built yet" in the text marks a design that is agreed on but is not in the code yet.

## Table of contents
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## The goal: replaceable parts

You can replace a codec, a profile, the Bluetooth stack, the adapter transport or the operating system code without changing the rest. Adding a feature should mean adding a crate or implementing a trait, not editing a large shared file.

Three things follow from that goal:

- Code is organized into layers, and each layer depends only on the layers it is allowed to use.
- Layers talk to each other through small traits. The code above a trait does not know which crate implements the trait.
- The audio path has its own strict rules, so that a new part cannot slow the audio path down unnoticed.

## Layers

Library crates live in `crates/<layer>/<crate>`. Audio passes through the layers in this order:

audio → codecs → processing → profiles → stack → transport

Two more layers sit beside that chain. The platform layer contains the operating system code and the IPC protocol. The app layer contains the logic of the core and of the window.

| Layer | Knows about | Must not know about |
|:--|:--|:--|
| audio | The system's audio devices, PCM | Codecs, Bluetooth |
| codecs | One codec per crate: negotiation and encoder | Other codecs, the stack, devices |
| processing | PCM and encoded packets: conversion, pacing, queues, multiple outputs | The stack, connections, device addresses, settings, IPC |
| profiles | One Bluetooth profile or protocol per crate, as logic and data | How the stack is implemented, the operating system |
| stack | The Bluetooth protocols on a running adapter | Codecs, encoders, the operating system |
| transport | HCI packets and the adapter | The stack |
| platform | The operating system; the IPC protocol | Bluetooth logic |
| app | All other layers, through traits | The implementation behind a trait |

`python tools/check_layers.py` reads `cargo metadata` and checks the direction of each dependency. CI runs the script in the `layers` job.

### Every exception is listed with a reason

A dependency that goes against the layer order needs an entry, with a reason, in the script's exception list. The script also fails when a listed exception is no longer needed, so the list cannot go stale.

Before adding an exception, look for the cause. The cause is usually one of these:

- A plain data type sits in the wrong crate. Move the type to a small crate that both sides may use.
- A crate calls something concrete where a trait or a hook would do.
- A crate does two jobs, and one of them belongs to another layer.

## Seams

A seam is a trait that one layer calls and another layer implements. BlueCaster has one seam trait per role, so an implementation can provide some roles and not others.

| Seam | Crate | Called by | Implemented by |
|:--|:--|:--|:--|
| The encoder and the codec negotiation | `codec-api`, `a2dp-caps` | `codec`, `pipeline`, the core | The `codec-*` crates |
| A connected device (RFCOMM, L2CAP, GATT, SDP) | `link-api` | `vendor-control` and other profile code | `bt-host`, `bt-stack-host` |
| The Bluetooth stack, by role | `bt-api` | The core | `bt-host` (BTstack, Windows), `bt-stack-host` (BlueCaster's own stack, Linux and macOS) |
| The transport to the adapter | `bt-hci` (`TransportSource`) | `bt-host`, `bt-stack` | `hci-transport` |
| The operating system, by role | `os-api` | The core | `os-host` |

Rules for a seam:

- **The trait crate holds traits and plain data only.** The trait crate has no dependency on an implementation, on the operating system or on a C library.
- **The program wires the parts together.** `bluecaster-core.exe` creates the implementations and passes them to the core at startup. A library crate never chooses its own implementation.
- **One name, one place.** The concrete type behind a seam appears by name in only one file of the core (`stack.rs` for the stack, `os_hooks.rs` for the operating system). Everywhere else, code uses the trait.
- **Tests use a small fake.** A trait crate may provide an in-memory implementation behind a feature (`fake` in `os-api`), so that tests do not need the real system.
- **A one-off need gets a hook, not a new role.** When a lower-layer crate needs one thing from a higher layer, such as file encryption or a clock, the core sets a hook at startup. Use hooks sparingly; several hooks for one subject should be a trait.

Only `btstack-sys` and `bt-host` refer to BTstack. If code above the stack needs a BTstack type, `bt-api` is missing a method.

## Operating system code

Only these owners may call the operating system: the platform layer, the audio device crates, `pcm-link`, `hci-transport`, `input-helper`, and the programs. The layer check lists the owners and rejects a dependency on an operating system crate anywhere else.

- The stack layer must not depend on an operating system crate, directly or through another crate. This rule has no exceptions.
- Other crates get what they need through `os-api` or a hook.
- Do not scatter `cfg` attributes through other code. Move that code to the crate that owns it instead.

`unsafe` code is allowed only in the `*-sys` crates, `win-sys` included, and in the third-party crates in `crates/vendored`. CI checks this against an allow-list. A new crate starts with `#![forbid(unsafe_code)]`.

## The audio path

The audio path is everything that runs per audio block or per packet: capture, conversion, the encoder, packing, the send queue and the transport writer.

While a stream is running, the audio path must not:

- allocate memory
- take a lock
- wait for another thread
- start a thread or add a queue
- add an indirect call per packet or per block without a documented reason

Make every other decision before the stream starts. A trait object is fine at startup, at stop and on a user action. For the per-block and per-packet loops, resolve the trait object once and keep the direct call.

Tests check the allocation rule (`pipeline/tests/a2dp_no_alloc.rs`, `le_no_alloc.rs`, `multi-output/tests/fanout_no_alloc.rs`, `spatial-matrix/tests/mixer_no_alloc.rs`). A new stage in the audio path needs the same kind of test.

Build an audio path's state, such as its buffers and filters, on the heap and never move that state by value. Build the path on a thread from `pipeline::path_thread`, never on a process's main thread. CI starts each kind of path on a thread with a small stack, and the build fails if a state type exceeds its size limit.

Threads keep their priority and their start order. Moving a thread's start, a thread's priority or a USB open to another step changes behaviour, even if the code was only moved.

## Pinned behaviour

Other tools and users' saved data depend on some behaviour, so tests pin that behaviour byte for byte:

- the codec negotiation for recorded devices, and the stream policy
- the format of `profiles.json` and the pairing files
- the JSON of the IPC messages, and the window's copy of the codec list
- the TypeScript types generated from the IPC protocol

For an intended change, regenerate the pinned files with `UPDATE_GOLDEN=1` and review the diff. An unexpected diff is a bug.

**Log lines are an interface too.** Diagnostics and the emulator read info-level lines by their text and target. When code moves, keep its log target with a `LOG_TARGET` constant. New log lines carry counts and states, never device addresses, keys, file paths or other personal data.

## Decisions about devices

- **Never base a decision on a device's name.** The user can rename a device. Use the Device ID, the model number or what the device reports about itself.
- **Keep Auto and a user-chosen value separate.** Auto shows the value it picked. Never silently replace a value the user chose, and report any fallback.
- **Put niche, risky or hardware-unproven features in developer mode.** Such a feature stays in the app, in developer mode, until a hardware test shows that the feature is safe.
- **Facts from other implementations follow the [clean-room policy](clean-room).**

## One processing chain for every mode
{: #processing-chain }

Every mode uses the same chain, whether the mode is a single pair of headphones, one output per ear, several speakers or a broadcast. The mode only decides which stages are active.

```mermaid
flowchart LR
    cap["Capture"] --> spa["Spatial slot"] --> map["Output<br>mapping"] --> fan["Fan-out"]
    fan --> o1["Output 1:<br>calibration, slot,<br>encoder, transport"]
    fan --> o2["Output 2:<br>calibration, slot,<br>encoder, transport"]
```

1. **Capture**: the source PCM, in the source's channel layout.
2. **Spatial slot**: runs once, before the fan-out. The matrix is the built-in module.
3. **Output mapping**: which channels make up each output, with gain, alignment delay and polarity.
4. **Fan-out**: one branch per output.
5. **Per-output calibration**: built-in stages with a fixed channel layout, such as the crossover.
6. **Per-output slot**: before the encoder.
7. **Encoder**: one per output.
8. **Transport**: pacing, retransmission and flush, per transport.

The shared part works on PCM, not on encoded frames. Outputs usually differ in codec, bit rate or channel, so they cannot share encoded audio. Two outputs with the same audio and the same settings may share one encoder. That is an optimization inside the chain, not part of the chain's contract.

### What exists today

| Part | Where | State |
|:--|:--|:--|
| Slot traits and the module contract | `chain-api` | Built |
| Spatial slot | `pipeline` runs the slot. `spatial-matrix` holds the matrix, which is the built-in module | Built, except for several headphones over A2DP (see below) |
| Output mapping | The type is in `chain-api`. The matrix, an A2DP output's encode thread and the fan-out each apply their part of the mapping | Built. The mapping includes each output's gain, mono, solo and mute |
| Fan-out and alignment delay | `multi-output` | Built |
| Per-output calibration | Inside `spatial-matrix` | Not built yet as a separate stage |
| Per-output slot | The trait is in `chain-api` | Trait only: no stream runs a module in this slot |
| Stream description shared with LE Audio | `le-stream` | Built |

The code still differs from the design in three places:

- **Several headphones over A2DP run the spatial slot once per output**, not once before the fan-out. In that mode the fan-out runs on the capture thread, so moving the slot needs a design decision first.
- **The per-output calibration is not a separate stage.** The output equalizers, the crossover, the subwoofer limiter and the stereo width still run inside `spatial-matrix`, in their original order.
- **The chain is a fixed line in code**, not a graph. See [Keep the chain open](#keep-the-chain-open).

### The two slots

| | Spatial slot | Per-output slot |
|:--|:--|:--|
| Runs | Once, on the captured source | In each output's branch, before the encoder |
| Examples | Matrix, downmix, upmix, virtual surround | Room correction, an output's own EQ, a limiter |
| May change the channel layout | Yes | No: the encoder is set up for a fixed channel layout |
| Sees | All source channels | This output's channels only |
| Must not | Know the outputs, their devices, codecs or placement | Read or affect another output, the codec choice or the transport |

Each slot is a small trait in `chain-api`. Each module is its own crate in the processing layer, as each codec is, and implements a slot trait. Modules are built in. Loading modules at run time is a separate question and is not planned.

### The module contract

A module in either slot:

- follows the audio path rules above
- declares its input and output channel layout
- reports the delay it adds
- accepts parameter changes without restarting the stream

### Timing

Timing is split in two. Each transport measures and paces its own link. The output mapping holds each output's alignment delay, calculated from the delays that the outputs and the modules report. The alignment delay is the only delay in the shared part.

### Keep the chain open

Two constraints apply to the chain's design now, although nothing depends on them yet:

- **The chain is a graph of stages, not a fixed line.** Each stage is a node with its own channel layout and reported delay. The fan-out is wherever two outputs stop sharing processing. This keeps two things possible later: a different spatial module per output, and a tap that plays the signal after any stage.
- **An adapter has no fixed role.** Roles are bound to adapters and stacks at startup. Do not hard-code "the second adapter is for this feature" in a crate.

### Planned later: settings that combine

Delay, level and EQ each combine several independent factors: the device, the connection, the room, the content and the time of day. The settings will mirror those factors as groups that combine in the chain above. A saved scene will refer to groups instead of copying their values. This design does not exist yet. It comes after the chain and the slots.

## Changing the structure

- **A new crate** goes into the layer that matches what the crate knows about. A crate-level comment says what must never be added to the crate.
- **A moved file** is moved with `git mv`. The old path stays available through a re-export while other crates still use it.
- **A structural change does not change behaviour.** Move first, in one pull request. Change behaviour in another.
- **A change is tested where it can break.** The emulator covers the protocol side. USB startup, firmware loading, the driver, pairing files and sleep need a run on real hardware, and the pull request states which of these were tested.
- **Ownership follows the crates.** `.github/CODEOWNERS` lists the paths that need a code owner's review. An area that lives in its own crates can change without that review.
