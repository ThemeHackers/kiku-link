---
title: Adding a codec (developer note)
layout: default
nav_exclude: true
english_only: true
---

# Adding an A2DP codec - developer note

Work through the steps in order. Steps 1, 5 and 9 apply only to some codecs.

SSC (`crates/codecs/codec-ssc`) is a good crate to copy: it has one codec, no options and a small negotiation.
LHDC V5 (`crates/codecs/codec-lhdcv5`) shows a codec with an option.

{: .note }
LE Audio codecs do not use the `Codec` trait. See the [LE Audio note](le-audio-dev).

## Where things go

| What | Where |
|:--|:--|
| The C library, if there is one | `extern/<library>` and `crates/codecs/<name>-sys` |
| The codec: negotiation, descriptor, encoder, packet rules | `crates/codecs/codec-<name>` |
| The codec's identity and its place in Auto | `crates/codecs/a2dp-caps/src/lib.rs` |
| The registry and the endpoint list | `crates/codecs/codec/src/lib.rs`, `caps.rs` |
| The window's copy of the codec cards | `crates/app/ui-model/codecs.json` (generated) |
| The codec's name in the window | `app/lang/*.json` |

Keep everything that is specific to the codec in its own crate.
The core, the pipeline and the stack must not contain rules for a single codec.

## 1. Wrap the C library

Skip this step if the encoder is written in Rust.

1. Add the source under `extern/` as a git submodule.
2. Add `crates/codecs/<name>-sys`. Its `build.rs` compiles the source, and its `lib.rs` offers a safe wrapper.
3. Add the crate to `$allowed` in the "No unsafe outside the FFI crates" step of `.github/workflows/ci.yml`. No other codec crate may contain `unsafe`.
4. Add the license to `THIRD_PARTY_LICENSES.md` and to the list of license files in `installer/build-release.ps1`.

## 2. Create the codec's crate

Create `crates/codecs/codec-<name>` and add it to `members` and `[workspace.dependencies]` in the root `Cargo.toml`.
Set `default-features = false` there, as for the other codecs.

The crate needs a feature named `encoder`:

```toml
[features]
default = ["encoder"]
encoder = ["dep:<name>-sys"]
```

The negotiation is always built. The encoder is built only with the feature.
Without the encoder, BlueCaster still recognizes the codec in a device's offer.

### Negotiation: `a2dp.rs`

This file reads and writes the codec's Codec Information. It contains:

- the endpoint BlueCaster registers (`local_endpoint`)
- what an offer lists: sample rates, bit depths and the maximum bit rate (`listed`)
- whether BlueCaster can use an offer (`accept`)
- the sample rate for a stream (`pick_rate`)
- the configuration to send (`configure`)

The offer comes from the device, so check the length before you read any bytes.

### Descriptor: `descriptor.rs`

This file has one static per codec, which implements two traits:

- `Negotiate` calls the functions in `a2dp.rs`. The trait's doc comments explain each method and its default.
- `Codec` creates the encoder. Put `#[cfg(feature = "encoder")]` on it.

`Negotiate::ui` returns the codec's card: the comparison bars, qualities, bit rates, sample rates and bit depths.
Every codec needs a card. The first entry of `rates` and `depths` is 0, which means Auto.

If the encoder needs something from the device's offer, define a small struct such as `SscPeer`.
Fill it in `Codec::peer` and read it when the encoder is created. Do not add a field to `PeerParams`.

### Encoder: `encoder.rs`

Implement `codec_api::Encoder`.
The encoder states its PCM format and how many frames one call takes. The encode thread then calls `encode` with exactly that many.

`encode` and `abr_adjust` run on the encode thread. They must not allocate, lock or wait.

### Packets: `packet.rs`

Implement `codec_api::PacketRules`, and return it from `Encoder::packet_rules`.
The rules state the media payload header, whether packets have an RTP header, and how many bytes fit into a packet.
The packetizer in `pipeline` follows these rules and needs no change.

## 3. Add the codec to the table

Open `crates/codecs/a2dp-caps/src/lib.rs` and add a row to `codecs! { ... }`:

```rust
NewCodec {
    key: "newcodec",
    name: "New Codec",
    codec_type: caps::CODEC_TYPE_VENDOR,
    ids: [(caps::NEWCODEC_VENDOR_ID, caps::NEWCODEC_CODEC_ID)],
    max_rate: 96000,
    developer: true,
    feature: "newcodec",
},
```

- `key` is saved in users' profiles and used on the command line. Never change it after a release.
- `ids` lists every pair of vendor ID and codec ID that devices use for the codec. The constants go into `caps.rs` in the same crate.
- `developer: true` shows the codec only in developer mode. Start with that until the codec has played on real headphones.
- `feature` is the Cargo feature from step 4. Use `always` for an encoder that is always built.

Add new rows at the end. The row order is the order of `CodecKind::ALL`, which saved lists and the golden files follow.

If the codec has several quality levels, add them to `Quality::for_codec`. A level that is not listed there runs as High.

### Decide whether Auto may choose the codec

- **Auto may choose it**: add the codec to `CodecKind::AUTO_PRIORITY` at the position its sound quality deserves. Raise the array length there and in `AutoOrder`.
- **Auto must not choose it**: leave `AUTO_PRIORITY` alone and add the codec to the match in `AutoOrder::rank`. Without that entry, `rank` returns 0 and treats the codec as the best one.

The golden file `negotiation.txt` (step 7) records each codec's rank. Check the new codec's rank there.

## 4. Register the codec

In `crates/codecs/a2dp-caps/Cargo.toml`, add an empty feature:

```toml
newcodec = []
```

In `crates/codecs/codec/Cargo.toml`, add the dependency and a feature, and list the feature in `default`:

```toml
newcodec = ["codec-newcodec/encoder", "a2dp-caps/newcodec"]
```

In `crates/codecs/codec/src/lib.rs`, add:

- the re-export, behind the feature
- the line in `negotiation`, without a feature
- the line in `descriptor`, behind the feature
- the `...Peer` struct in `peer`, if the codec has one

In `crates/codecs/codec/src/caps.rs`, add the codec to the end of `local_endpoints`.
The position in this list is the endpoint's slot, so do not insert the codec in the middle.

### Make room for the endpoint

BTstack has a fixed number of endpoints. One more codec needs more of them:

- `MAX_NR_AVDTP_STREAM_ENDPOINTS` in `crates/stack/btstack-sys/csrc/btstack_config.h`
- `SLOTS_PER_OUTPUT` and `FIRST_SLOT` in `crates/stack/bt-host/src/outputs.rs`
- `FIRST_SLOT` in `crates/stack/bt-host/src/sink.rs`

The comments there show how the numbers add up. AVDTP allows at most 62 endpoints per device.
An endpoint beyond BTstack's limit fails to register.

## 5. Add options, if the codec has any

An option is a setting that only this codec has, such as LHDC V5's low latency.

1. Declare the option in `descriptor.rs` and return it from `Negotiate::options`:

   ```rust
   pub static NEWCODEC_OPTIONS: [OptionDef; 1] =
       [OptionDef { key: "newcodec_boost", kind: OptionKind::Bool }];
   ```

2. Read the option from `ask.options` (`CodecOptions`), for example in `Codec::peer`:

   ```rust
   let boost = inputs.ask.options.bool("newcodec_boost");
   ```

The key must start with the codec's key and an underscore.
An option that is not set reads as false, 0 or an empty text, so choose the meaning of that value as the default.

Profiles, IPC and stream requests carry a new option without further changes. The option is saved under its key in `profiles.json`.

`Setup`, which `Negotiate::configure` gets, does not carry the options. An option that changes the configuration needs a field in `Asks`, which `Negotiate::asks` fills.

Two tests count the options, so raise the numbers in them:

- `option_keys_are_unique_and_prefixed` in `crates/codecs/codec/src/lib.rs`
- `a_profiles_options_reach_the_stream_request` in `crates/app/core/src/profiles.rs`

### Show the option in the window

The window does not create a control for a new option. Add one:

1. Add a variant to `Change` in `crates/app/ui-model/src/view/codecs.rs`. Applying the change writes the value to `other` under the option's key.
2. Add the current value to the view in the same file. Use `CodecSpec::has_option` to find out whether the codec has the option.
3. Add the control to `app/src/ui/src/ui/codec_cards.rs`. The low latency switch is a good example.
4. Add the label to all 12 language files.

## 6. Name the codec for users

- Add `codec.<name>` to all 12 files in `app/lang/`. `python tools/check_lang.py` reports a file you missed.
- Add the name to `LABELS` in `crates/app/ui-model/src/codec_catalogue.rs`, and raise the array length.
- Add the name to `codec_label` in `app/src/core/src/state.rs`. The tray and the status line use it.
- Add the key to the `-c` help and the error message in `app/src/core/src/cli.rs`.
- Add the codec to `codec_option` in `crates/app/ui-model/src/links.rs` and to the lists in `.github/ISSUE_TEMPLATE/`. Both must use the same name.
- Add the codec to the log line in `crates/app/core/src/a2dp_stack.rs` that lists what a device offers.
- Add the codec to the user documentation: `README.md`, `docs/index.md`, `docs/advanced.md` and `docs/architecture.md`, and their translations.

The test `every_card_of_the_copy_has_its_name_in_the_language_files` fails if the label is missing.

## 7. Update the tests and the generated files

Three files record the current behavior:

| File | Test | What it records |
|:--|:--|:--|
| `crates/codecs/codec/tests/golden/negotiation.txt` | `negotiation_golden.rs` | endpoints, offers, choices and configurations |
| `crates/app/core/tests/golden/stream_policy.txt` | `crates/app/core/src/stream_golden.rs` | sample rates, options and retries per codec |
| `crates/app/ui-model/codecs.json` | `the_uis_copy_is_the_same` in `crates/app/core/src/codec_catalogue.rs` | the codec cards |

First add an offer of the new codec to `negotiation_golden.rs`, and the codec's feature to the `cfg` at the top of that file. Then rewrite the files (PowerShell):

```powershell
$env:UPDATE_GOLDEN = 1
cargo test -p codec --test negotiation_golden
cargo test -p bluecaster-core golden
cargo test -p bluecaster-core the_uis_copy_is_the_same
Remove-Item Env:UPDATE_GOLDEN
```

Read the diff before you commit. Only lines about the new codec should change.
A change to another codec's lines means that its behavior changed.

Then add the codec to these tests:

- `EXPECTED` in `crates/codecs/codec/tests/packet_rules.rs`
- `every_codec_has_its_card_in_the_default_order` in `crates/codecs/codec/src/lib.rs`
- `crates/processing/pipeline/tests/a2dp_no_alloc.rs`, which checks that encoding does not allocate
- a test in the codec's own crate that decodes what the encoder made, if a decoder is available

Also check that the workspace builds without the encoder:

```powershell
cargo clippy -p codec --no-default-features -- -D warnings
```

## 8. Add the codec to the emulator

The emulator tests stream to simulated headphones, so they need no adapter. [Building](building) explains how to run them.

1. In `tools/emu/emu_sink.py`, add the codec to `CODEC_NAMES` and its capabilities to `sink_codec_capabilities`. Both lists must have the same order.
2. In the same file, offer the codec only when a test names it with `--codecs`, as for SSC. BTstack reads at most 10 endpoints of a device.
3. In `tools/a2dp_decode/a2dp_decode.cpp`, read the codec's configuration. Decode the audio too, if there is a decoder.
4. In `tools/emu/run_test.py`, add the expected configuration and the test cases.

Cover at least these cases:

- the codec with its default settings
- each sample rate and bit depth
- a device that lists only part of what the codec can do
- ABR, if the codec has it
- whether Auto chooses the codec or leaves it alone

## 9. Receive the codec (optional)

The A2DP sink tool can also receive a codec that has a decoder.
Add the codec to `SINK_CODECS` in `crates/codecs/a2dp-caps/src/caps.rs`, implement `sink_endpoint` and `sink_format`, and add the decoder to `crates/codecs/a2dp-sink`.
Each received codec also needs one more BTstack endpoint.

## Before you open a pull request

- Run the whole test suite and the default emulator suite.
- Play the codec on real headphones, and say in the pull request which ones you used.
- Keep `developer: true` if you could not test the codec on real headphones.
