# Changelog

## 0.5.0-beta.4

Moves primary release and updater hosting to Cloudflare R2 (`kikulink-releases`),
syncs upstream BlueCaster `develop-v3.x` through PR #1140, aligns developer
tools and the experimental virtual audio driver onto KikuLink names, and
hardens security and identity checks.

### Added

- **Cloudflare R2 release hosting & updater**: default update/publish URLs now
  target `https://kikulink-releases.themehackers.workers.dev` (zero egress) with
  default `KeepVersions = 5`, icon cache preservation (`86400s`), bounded
  streaming upload guards (`256 MB`), CORS `OPTIONS` headers, and service-binding
  infra probe (`KIKU_MEDIA`).
- **Upstream BlueCaster sync (through PR #1140)**: brings in `develop-v3.x`
  improvements across the Rust Bluetooth stack, Linux/macOS experimental support
  and setup docs (12 languages), off-Windows adapter diagnostics/advice texts,
  A2DP sink final stream counts, emulator/test tooling, and translation updates
  including Thai (`app/lang/th.json`).

### Fixed / changed

- **KikuLink identity consolidation**: renamed newly added upstream tools and
  drivers to KikuLink names (`tools/kikulink-emu*`, `kikulink-emu-scenario`,
  `kikulink-hci-open`, `60-kikulink.rules`, `drivers/kikulink-audio` /
  `KikuLinkAudio`), restored `KIKULINK_*` env vars and log targets, and expanded
  `tools/check_identity.ps1` to 115 checks.
- **Virtual audio driver build (`drivers/kikulink-audio`)**: fixed `DEVICE_ID`
  array length in `src/reader.rs` (`22` → `20` for `KikuLinkAudio\Reader`) and
  synced `audio-driver-proto` in `drivers/kikulink-audio/Cargo.lock`; verified
  x64 WDK build, clippy, unit tests, and `InfVerif /w` + `/h` (unsigned, still
  not bundled in releases).
- **Security & maintenance**: updated `serde_json` dependency, fixed driver
  assignment progress flag, and disabled all GitHub Actions workflow jobs with
  `if: false` (local builds/checks only).

## 0.5.0-beta.3

Brings in BlueCaster develop-v3.x through PR #1018 (driver-first-build,
Classic A2DP 4.0, volume wheel, low-latency paths) and restores the split
audio/UI process tuning that was set aside before the previous upstream
sync.

### Added

- **Process tuning split (Processes screen)**: UI & Island priority is now
  independent of the audio process priority. Background EcoQoS applies
  while the UI is hidden or the Island folded, dynamic streaming boost
  relaxes audio tuning while idle and restores it while streaming, and
  battery eco mode scales usage down on battery. The one-click presets
  cover all seven fields and detect a Custom combination.
- **Classic A2DP 4.0 surround** (Developer mode): a front pair plus a rear
  pair on a second adapter (or one stereo rear device), with per-pair
  codecs, level and delay controls, microphone-click delay measurement and
  automatic calibration.
- **Driver method, protocol 1.1**: the own-driver link reads completion
  times (`PIPE_READ_TIME`), only the service (SYSTEM/admin) may open the
  device, and the package builds and passed its first VM bring-up with
  Driver Verifier. The driver package is still not shipped in releases.

### Fixed / changed

- **Volume wheel**: turning the mouse wheel over a volume slider changes
  it in 2% steps.
- **Low-latency paths**: WinUSB completions can run on audio-priority
  threads, and recording devices can use the shortest capture period
  (Developer settings; may cause dropouts).
- **BTstack handles**: the Windows run loop keeps its mutex and events
  across stack starts instead of leaking them.
- **Emulator CI**: a short emulator set runs on pull requests upstream,
  and the agent cases capture the test tone in the agent again.

## 0.5.0-beta.2

Brings in BlueCaster 3.2.0-beta.1 / 3.2.0-beta.1.alpha.1, opt-in anonymous
hardware and codec compatibility reporting, and service-mode/release security
hardening.

### Added

- **Opt-in compatibility matrix**: Settings now includes **Share anonymous
  compatibility results** (off by default). When enabled on an up-to-date
  core/service, KikuLink sends strictly allowlisted adapter, OUI-only device,
  and codec outcomes (never full MACs, pairing keys, audio, usernames, file
  paths, or API keys) with local per-UTC-day deduplication. Backed by the
  `submit-compat` Supabase Edge Function and admin-only `dashboard-auth` RLS
  lockdown.
- **Upstream BlueCaster 3.2.0-beta.1 / 3.2.0-beta.1.alpha.1**:
  - **Binding method & USB transport seam**: USB transport now runs over a
    link trait with WinUSB as the default and KikuLink's own driver method
    beside it (experimental; KMDF driver source in `drivers/kikulink-usb` is
    not yet compiled or bundled in the installer).
  - **Shared radio**: now runs on MediaTek adapters too, and can open adapters
    through either USB link.
  - **Auracast & Audio Devices**: Auracast assistant on a second adapter (5.1
    over two adapters or six BIS in one BIG), receiver buttons/volume sync
    UI, Audio Devices Settings/Developer tabs, and the Adapter page's
    Developer tab.
  - **Reconnect & default output**: per-device checkbox to avoid switching
    Windows' default audio output, bounded out-of-range auto-reconnect, and
    developer-mode reconnect strategy selector.
  - **Optional virtual USB keyboard output** (verified model only, behind its
    own switch and import check) and driver test-VM / host-setup tooling.

### Fixed

- **Qualcomm voice links (eSCO)**: BTstack now tracks Enhanced (e)SCO setup so
  voice links start and close cleanly (#979 / #1006); clearer error messages
  when Windows has no output device (#982) or an adapter voice channel fails
  to start (#979).
- **A2DP & Auracast**: replaces device-opened A2DP streams instead of calling
  `set_config` on them; repeated Pause on Auracast no longer toggles the
  media key back.
- **Installer & uninstaller**: handles unquoted paths in `UnquotedPath`, fixes
  missing backslash when scanning audio output registry subkeys, and updates
  unrecorded restore text for WinUSB or the KikuLink driver.
- **Identity & translations**: restored KikuLink naming across own-driver code
  and docs, completed Thai strings for own-driver UI and compatibility
  reporting, and fixed emulator mixed 24 kHz rear / 48 kHz front sample rates.

### Security & hardening

- **Service-mode privilege checks**: tightened IPC rules so
  `auto_restore_driver`, `share_compat_data`, `lm_studio_*`, `gaia`, disabling
  `hid_host` via `settings.set`, and AFH benchmark controls require admin;
  resets admin-class settings (including GAIA, local AI, auto-restore, and
  compatibility sharing) when migrating data into the service folder.
- **Secrets & input validation**: clears a masked `lm_studio_api_key` when
  `lm_studio_url` changes; redacts `lm_studio_api_key` in malformed
  `settings.json` during diagnostic bundle export; rejects reparse points and
  Windows reserved names on settings backup restore; caps image decode
  dimensions/allocation for Island artwork tint extraction; and stops logging
  nearby BLE advertisers at INFO level in the iSUPER monitor.
- **Updater & release pipeline**: validates `latest.json` tag/prefix strictly,
  enforces HTTPS and expected host on signed uploads in
  `publish-supabase.ps1`, and adds manifest hash/size binding plus
  canonicalized nonce replay protection to the `publish-release` Edge
  Function.

### Notes

- Compatibility reporting is off by default and requires updating both the app
  and background service (in service mode) before it can be toggled on.
- `drivers/kikulink-usb` is source-only (uncompiled WDK crate) and is not
  bundled in this release's installer.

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

- **Headset microphone stability**: a voice-assistant prompt during
  KikuLink's own voice link no longer leaves the earbuds stuck in call mode
  (the service level connection is released — and reopened — to end the
  latched session, and a refused audio release ends it the same way); the
  suspend-restart timer waits while the voice link is up instead of sending
  an AVDTP Start into the call; a voice-assistant prompt with the
  microphone off reopens HFP when its release lands (the microphone and
  battery no longer stay gone until the next stream); USB SCO writes and
  reads that keep failing warn and give the voice link up instead of
  leaving it up and silent; lost or failed USB isochronous packets get a
  no-data SCO packet so the decoders conceal the lost time instead of the
  downlink getting shorter; and Auto ignores Windows' own recording
  sessions ("Listen to this device", the Sound settings' input meter).
- **Headset microphone link losses are no longer silent**: if the USB
  SCO thread stops (the adapter unplugged or its pipes failing), the
  transport is now marked broken and a watchdog gives the voice link up
  within a second, so the app returns to A2DP instead of showing a
  microphone that delivers nothing. Turning noise suppression on or off
  in Microphone adjustments no longer clicks or shifts the timing (the
  denoiser now runs through at strength 0 while it is off).
- **Headset microphone drops and late devices**: in On mode a dropped
  audio connection is asked for again (after 2 s, doubling while it keeps
  dropping) instead of leaving the microphone off until the next
  request; Auto picks up a capture side installed later (a virtual cable)
  without a mode change; and the two microphones of LE Audio earbuds
  stay in step after lost packets instead of drifting apart by the gap.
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
- **The PC's microphone is never sent to the headphones**: while another
  app held an output device in exclusive mode, the stream could open the
  device's paired recording endpoint instead of waiting. For a sound card
  or a USB headset that endpoint is its own microphone or line in, which
  then went to the headphones. Only a virtual cable's recording side
  stands in now; any other device waits until the app releases it, and
  Home says so.
- **Headset microphone**: a lost USB isochronous packet no longer costs a
  stretch of the microphone (the rest of its SCO packet was read as the
  next packet's header). The headphones' audio comes back when the audio
  source's device disappears, is held exclusively or changes its format
  during a call (its capture is opened again, as A2DP's is). Changing the
  microphone output or the mode during an Auto call no longer closes and
  opens the voice link again. With the CVSD call codec, the recovery from
  a lost packet wrote 4 bytes past its buffer (the concealment is made for
  60-sample frames, a USB packet carries 24). The microphone test ends
  when its stream ends, and the chosen call codec is offered again to a
  Bluetooth stack that was restarted.
- **Diagnostics and privacy**: the LM Studio API key no longer reaches the
  log with trace logging on (every IPC call was logged with all its
  arguments), and so no longer reaches a diagnostics bundle made from it.
- **VB-CABLE**: a setup that exits with an error and leaves no output is
  reported as a failed installation instead of asking for a restart.
- The usage and integration guides name KikuLink where they said
  BlueCaster.

### Convenience

- **Notifications and alerts in one place**: Settings > General >
  Notifications now has a master **Show notifications** switch, switches
  for a device disconnecting (off by default), playback stopping with an
  error, the microphone not opening and a saved error report, the weak
  signal alert, and a **Send a test notification** button. The battery
  warns again when it is almost empty (Below 10% by default, or Below 5%
  or Never): the notice repeats every 15 minutes while the battery is not
  charging, names the low earbud and shows the estimated time left — on
  Home, in the tray tooltip and in the Island, where the battery turns red
  with "Battery almost empty". The tray icon shows the battery number
  while it is almost empty. Windows notifications carry an information,
  warning or error icon; a burst of events is shown one at a time, and the
  same notice is not repeated within a minute.
- **Auto microphone ignore list**: in Auto headset mode, Input Source
  lists applications whose recording never opens the microphone (an app
  that keeps the cable open without talking — a muted call, OBS — no
  longer holds the voice link up). Type a program name (e.g. `obs.exe`)
  and Add; changes apply without reconnecting.
- **Island menu, short again**: the right-click menu shows at most
  seven buttons (the first seven chosen that fit the moment), and
  Settings now stops ticking beyond seven. Under the rows, the menu
  shows what the app's processes use in total: CPU, RAM and how many
  processes are running.
- **Device search** on the Audio Devices screen: once more than five devices
  are saved, a search box filters the list by name or Bluetooth address
  (separators optional, set members included).

### Notes

- Presets only change the existing priority, power-throttling and
  UI idle-exit settings — pick any field afterwards to fine-tune.
- The hidden-window trim trades a slightly slower first repaint for a much
  smaller standby footprint; on busy machines Windows may already page
  these pages out, in which case nothing changes audibly or visibly.
