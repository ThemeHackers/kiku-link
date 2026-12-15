# Changelog

## 0.5.0-beta.1

A lean-and-convenient beta: the same audio quality, with a smaller resident
footprint when nothing is on screen, and faster paths to the settings users
actually change.

### Performance & memory

- **Idle working-set trim**: the UI process releases its idle pages to
  Windows shortly after its window hides to the tray (and stays trimmed while
  resident), and the Island does the same after 45 s folded and untouched.
  Pages fault back on the next paint; streaming in the core is unaffected.
- **Process tuning now covers every process**: the priority/EcoQoS settings
  on the Processes screen used to reach only the core and its workers. The
  UI process now applies them to itself, and the Island follows the priority
  (its EcoQoS stays visibility-driven: folded/hidden is EcoQoS).
- **One-click performance profiles** (Processes): *Lite* (lower priority
  everywhere, EcoQoS on, hidden UI exits after 1 minute), *Balanced*
  (defaults) and *Full performance* (raised priority, throttling opt-out).
- **Core sampler sleeps deeper**: without a subscribed UI the link sampler
  ticks once a second instead of four, so an unattended core wakes less.
- **Smaller binaries**: release builds now use full LTO in one codegen unit
  with stripped symbols (PDB files are still produced for crash dumps).

### Fixed

- **Long-press Voice Assistant no longer kills the music** (Wuqi/QCY buds):
  a long-press prompt took the earbuds' DSP from A2DP to a voice link —
  through `AT+BVRA`/`AT+BCC` over HFP, an incoming SCO/eSCO request, or a
  sink-side AVDTP suspend — and nothing brought A2DP back until a
  reconnect. Now: incoming SCO/eSCO requests are refused with the
  synchronous HCI opcode (`0x042A`) while the headset microphone is off;
  a voice-recognition session the headphones start anyway is ended
  (our AG never advertises it) with its audio connection; a
  headphones-opened audio connection is closed with the microphone off;
  and the stream is soft-reset (`AVDTP_SUSPEND` → `START`, retrying)
  whenever the sink suspends it itself or audio was taken away under it.
- **Island media no longer flickers on track changes**: players clear
  their metadata for a moment between tracks, which shrank the expanded
  media card (Stage/Split) to the plain card and back. The last media
  snapshot is now held for a short grace span, and a track change while
  expanded restarts the auto-collapse timer instead of folding on the
  old one.
- **iSUPER monitor correctness**: a neighbour pair of earbuds can no
  longer be picked through its service UUID (its beacon batteries/MACs
  are never attached to this device); battery sentinel bytes
  (`0x7F`/`0xFF`) read as unknown instead of 100% charging; GATT-only
  fields are cleared when the link drops instead of being relabeled
  "beacon"; notifications are cut by a buffering parser that survives
  fragmentation and stray `0xFF` bytes; the missing-field refills keep
  their fast cadence; `has_anything` covers every reported field.
- **iSUPER monitor catches brief LE wake-ups**: the background BLE watch
  now scans 12 s every 30 s (was 4 s every 90 s, which routinely slept
  through the short advert bursts after a lid open) and periodically
  probes the derived LE address directly even when no beacon was ever
  seen; when a plain unsecured connect fails, the top candidates are
  retried with the already-stored keys only (never a new pairing).
- **Home is banner-free of advice**: the advisory banners over the
  device cards (smart health hints such as radio airtime, the 2.4 GHz
  receiver and other-adapter notices, the Hi-Res note, and the maker's
  app codec hint) no longer show on Home; the hints remain where they
  belong (Diagnostics, the codec badge's warning). Actual errors and
  missing-firmware notices are unchanged.
- **Processes screen and tuning correctness**: an adopted Island (spawned
  detached, taken over by the next window launch) is no longer reported
  as an orphan to clean up; the EcoQoS column now distinguishes forced
  EcoQoS from the OS default; and the window process takes EcoQoS only
  while hidden under the Lite tuning, not while it is on screen.
- **iSUPER and vendor GATT on adapters without ISO channels**: when the
  adapter is known to lack isochronous channels, LE Audio stays off as
  before, but the LE core now runs GATT-only — so the iSUPER monitor and
  vendor GATT control reach the earbuds instead of being skipped for
  lack of LE Audio readiness.
- **Voice stability during calls**: the iSUPER monitor now pauses its
  BLE scans and GATT connect attempts while a voice link (SCO/eSCO) is
  up, so background LE work no longer shares the radio with the call;
  headset mic render/uplink prefill deepened (40→60 ms / 30→40 ms) to
  absorb burst packet loss instead of underrunning into silence.

### Convenience

- **Device search** on the Audio Devices screen: once more than five devices
  are saved, a search box filters the list by name or Bluetooth address
  (separators optional, set members included).

### Notes

- Presets only change the existing priority, power-throttling and
  UI idle-exit settings — pick any field afterwards to fine-tune.
- The hidden-window trim trades a slightly slower first repaint for a much
  smaller standby footprint; on busy machines Windows may already page
  these pages out, in which case nothing changes audibly or visibly.
