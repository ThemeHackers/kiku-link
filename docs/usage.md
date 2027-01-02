---
title: Usage
layout: default
nav_order: 3
---

# Usage
{: .no_toc }

## Table of contents
{: .no_toc .text-delta }

1. TOC
{:toc}

---

## The Window

Start **BlueCaster** from the Start menu, or run `bluecaster.exe`.

This page describes BlueCaster on Windows. Some things work differently on [Linux](#linux) and [macOS](#macos).

Developer mode adds more screens (see [Advanced and Developer Mode](advanced)).

{: .note }
By default, BlueCaster stays in the tray when you close the window, and streaming continues (see [Minimizing and closing](#tray-minimize)). The window is only a view of `bluecaster-core.exe`.

### Home {#home}

Home shows a card for each saved audio device, with its state and battery.

- **Connect** / **Disconnect**: only one device can be connected at a time. **Connect** on another device switches to that device.
- **Volume**: the headphones' volume (see [Volume](#volume)). Click the speaker to mute or unmute.
- **Codec**: switch codecs quickly, for example between one for games and one for music. The device reconnects with the new codec.
  - Choosing a codec turns Auto-select off. Turn Auto-select back on in Codecs.
  - If a codec other than the one you chose is in use, the codec line briefly shows the reason, e.g. **aptX Adaptive (Opus is unsupported)**. After that, a warning mark stays. Hover over the mark to see the reason.
- **Earbud settings** (experimental; developer mode only until tested with real earbuds): your model's settings appear a few seconds after streaming starts.
  - The battery of each earbud and of the case.
  - Buttons under the headphone icon (also in the sidebar and the tray flyout):
    - **Noise control**: each click switches to the next mode your model supports (**Off**, **Noise cancellation**, **Transparency**, **Adaptive**), like the button on the earbuds.
    - **Multipoint connection** (connect to two devices at once): turns the setting on or off. Some earbuds restart when this setting changes. The stream then reconnects automatically. The same switch is in **More settings** on Audio Devices.
  - The earbuds' own equalizer is in the [Equalizer](#equalizer) dialog.
  - Supported makers: Apple (AirPods, Beats), Sony, Samsung, Google (Pixel Buds), Bose, Sennheiser, Nothing, Soundcore, Jabra, 1MORE, Edifier, Audio-Technica, UGREEN, EarFun, SoundPEATS, Moondrop, realme, TOZO, JBL, Bowers & Wilkins, Huawei, Technics, Baseus, Haylou, QCY, Shokz, vivo, Xiaomi (Redmi, POCO), and newer OnePlus and OPPO models. The details shown depend on what each model reports.
  - BlueCaster can recognize SoundPEATS, EarFun, UGREEN, 1MORE, Moondrop, Technics, Shokz, Baseus and Haylou earbuds by how they respond. If noise control doesn't appear, set the maker to **Always** under [Vendors](advanced#developer-vendors), then reconnect the earbuds.
  - BlueCaster finds QCY earbuds over Bluetooth LE, so LE Audio or hearing aids must be turned on.
  - When another app on this PC controls the earbuds through BlueCaster, these settings show the values set in that app. To change them, use that app. BlueCaster takes over again when that app closes.

### Codecs {#codecs}

The defaults give the best sound: most devices need nothing but **Auto**.

#### Codec cards {#codec-cards}

- Each saved audio device has its own section of codec cards, highest sound quality first unless you reorder them.
- **Show only supported codecs** (on by default) hides the codecs a device did not offer when it last connected. Turn the switch off to also see the cards marked **Unsupported**.
- A device that has never connected (one imported from Windows, for example) shows only **SBC**, which every Bluetooth audio device has, plus any codec chosen for it.
- Huawei and Honor earbuds keep their **LDAC** card, marked **Unconfirmed**, until they list LDAC. These earbuds may list LDAC only after you choose it.
- aptX Adaptive's low latency mode has its own card, **aptX Adaptive LL**. Auto never picks it.
- An LE Audio device has two cards, **LC3** and **LC3 LL** (see [LE Audio](#le-audio)).

#### Auto-select {#auto-select}

**Auto-select the codec with the highest quality**, at the top of the page, is on by default and applies to all devices.

- Each device uses the highest-quality codec it supports, in this order: LHDC V5 > LDAC > aptX Adaptive > Opus > aptX HD > aptX > aptX LL > AAC > SBC XQ > SBC.
- Auto-select uses the default settings: high quality, 24-bit where the codec supports it, and 48 kHz (or another rate the device lists, 44.1 kHz first).
- While Auto-select is on, BlueCaster keeps each device's chosen codec for later.

#### Choosing a codec {#choosing-a-codec}

With Auto-select off, click a card to choose that device's codec.

- A streaming device reconnects with the new codec. The next choice waits until the device has reconnected.
- You can also choose a card the device does not support. If the device refuses the codec, the connection stops with an error. Choose another card, or turn Auto-select on.
- If the device later stops offering a codec you chose (for example, earbuds switched to another codec), BlueCaster uses the first card in the device's order that the device supports (see [Explicitly Selected Codec Not Offered](#codec-fallback)).

#### Codec order {#codec-order}

- Drag a device's cards to put its codecs in your own order. With Auto-select off, you can also press Alt with an arrow key on a card.
- BlueCaster uses the first supported card for Auto-select, for a device with no codec chosen yet, and in place of a chosen codec the device does not support.
- BlueCaster uses FastStream and SSC only when you choose them, wherever their cards are.

#### Settings per codec {#codec-settings}

**...** on a card opens that codec's settings. Auto-select never uses them.

- Changing a setting of the codec in use reconnects the device. Only **Bitpool** changes without reconnecting.
- Each codec keeps its own settings. aptX Adaptive and aptX Adaptive LL keep separate settings, too.
- The settings offer only what the codec supports and the device listed. Turn off **Show only supported options** to see everything, marked *(unsupported)*. The device may refuse these extra options. When you turn the switch back on, anything the device did not list returns to Auto.
  - With the switch off, the SBC and SBC XQ bitpool goes up to 250 instead of 53, for testing how the device handles high bit rates. If one SBC frame would not fit in a media packet, BlueCaster lowers the bitpool until it fits. Raising the bitpool above 53 may reconnect the device.

| Setting | Codecs | Choices |
|:--------|:-------|:--------|
| **Quality** | LDAC | **High** / **Medium** / **Low** (990 / 660 / 330 kbps) |
| | LHDC V5 | **High** / **Medium-High** / **Medium** / **Low** (1000 / 900 / 500 / 400 kbps). Greyed out while ABR is on: ABR stays at or below 400 kbps |
| | aptX Adaptive | **High**. **aptX Adaptive LL** is 265 kbps, 48 kHz, no ABR (see [aptX Adaptive](#aptx-adaptive)) |
| | AAC, Opus, SBC, SBC XQ | **High** only: the highest bit rate the device accepts. ABR or VBR still varies it |
| | SSC | **High** only: 192 kbps, or 584 kbps at 96 kHz (see [SSC](advanced#ssc)) |
| | aptX, aptX HD, aptX LL, FastStream | Fixed by the codec |
| **ABR** | LDAC, LHDC V5, aptX Adaptive, SBC, SBC XQ, SSC | Lowers the bit rate on a weak link (see [ABR](#abr)). AAC has **VBR** instead |
| **Low latency** | LHDC V5, on devices that list it | See below |
| **Sample Rate** | All | Only the rates the device lists. Auto: 48 kHz, else another listed rate (44.1 kHz first). Auto never picks 96 kHz, which adds latency with no audible gain (Windows mixes at 48 kHz) |
| **Bit Depth** | LDAC, LHDC V5, SSC | 16 or 24 bit, as the device lists them. Auto: 24 bit |
| | aptX HD, aptX Adaptive | 24 bit |
| | The others | 16 bit |
| **Bitpool** | SBC, SBC XQ | A slider with two handles: the maximum is the bitpool in use, the minimum is how far ABR may go down. **Auto** resets both. SBC XQ goes up to 47 at 44.1 kHz and 43 at 48 kHz |

AAC's and LHDC V5's bit rates stay within the maximum the device lists.

LHDC V5's **Low latency**: with ABR off, the bit rate starts at 500 kbps and steps up to 900, then 1000 kbps while the connection keeps up. When the connection can't keep up, the bit rate steps down, then back up after a while without trouble.

Developer mode adds more codec options, such as the SBC frame setup (see [Codec Options](advanced#developer-codec-options)).

#### OPPO Hi-Res {#oppo-hi-res}

OPPO earbuds can stream LHDC V5 at a higher bit rate once Hi-Res is on.

- When LHDC V5 streams to OPPO earbuds that list a peak bit rate, BlueCaster asks them once to turn on Hi-Res. This does not apply with quality **Low** or with ABR.
- The earbuds reconnect once, and Home tells you when Hi-Res raised their bit rate.
- If Hi-Res did not raise the bit rate, BlueCaster turns Hi-Res off again.

#### Call codecs {#call-codecs}

While the microphone of a classic device is open, the cards show the call codecs instead of the music codecs: LC3 (32 kHz), mSBC (16 kHz) and CVSD (8 kHz).

- Under **Auto-select**, the call link picks the best codec both sides support.
- With Auto-select off, click a card to choose the call codec. If the headphones do not support it, BlueCaster uses the next lower one.

While the microphone of an LE Audio device is open, a **Microphone** card (LC3, mono) appears. With Auto-select off, its **...** sets the microphone's sample rate. Changing the rate reconnects the device.

### Audio Devices {#audio-devices}

#### Adding a device {#adding-a-device}

1. Put the headphones into pairing mode.
2. On **Audio Devices**, click **Add a device**, then **Scan Devices**. BlueCaster looks for nearby devices for 30 seconds.
3. Click **Add** beside the device. BlueCaster saves the device and connects it.

- If the scan does not find a device, enter its address under **Manual:** and click **Add**.
- Headphones see the adapter as your computer's name followed by BlueCaster, e.g. *Taro-PC (BlueCaster)*.
- If Windows already paired the device, BlueCaster asks first. A pairing made through this adapter can be imported (see [Import Pairings from Windows](#import-pairings)).

{: .warning }
Removing a device also deletes its settings and pairing. The device must be paired again before it can connect.

#### Output Source {#output-source}

- Choose **Windows default**, one output device under **Sound Devices**, a virtual device, or an application (see [Capture Modes](#capture-modes)).
- A new device's source depends on the cables you have installed (see [Cables for the microphone](#microphone-cables)).
- Beside the list is the format in which Windows mixes the captured device. The format turns amber when the headphones stream a different format. Streaming still works, with conversion.

#### Input Source {#input-source}

**Input Source** sends the headphones' microphone to Windows for calls and voice chat.

- BlueCaster plays the microphone into a virtual audio cable such as VB-CABLE.
- The list names each cable by the side apps record from (*CABLE Output* for VB-CABLE). Choose that one as the microphone in your apps.
- While the device is connected, that cable is the Windows default microphone. The previous default returns when the device disconnects.
- **Auto**: opens the microphone only while an app records from it, so playback keeps its full quality the rest of the time.

**Off** and the microphone button on Home and in the flyout are the same setting. The button restores the previous mode.

#### While the microphone is open {#microphone-open}

- A classic device plays over its call connection: mono at call quality (CVSD, mSBC or LC3). When the microphone closes, the device returns to its codec without reconnecting.
- An LE Audio device keeps playing LC3. Playback then runs at the microphone's sample rate, usually 32 kHz. Playback cuts out briefly when the microphone opens or closes.
- Some headphones may refuse the microphone, or show a call in progress when there is none.

In the sidebar, on Home and in the flyout, a **Mic:** line below the codec shows the microphone's codec and rate (*Mic: mSBC 16 kHz*). A red dot marks an open microphone.

The microphone button beside the line:

| Button | Meaning |
|:-------|:--------|
| Dashed | Auto waits for an app |
| Warning sign | The microphone failed to open. Hover over the button for the reason |

#### Microphone adjustments {#microphone-adjustments}

**Microphone adjustments**, at the bottom, processes the microphone before apps get it.

| Control | What it does |
|:--------|:-------------|
| **Gain** | -12 to +24 dB. A limiter keeps a boosted microphone from clipping |
| **Noise suppression** | Removes steady background noise such as a fan or hum. Adds about 20 ms of delay |
| **Noise gate** | Mutes the microphone while it stays below the chosen level |
| **Compressor** | Evens out your speaking volume: quiet words get louder, loud ones softer |

The **Microphone** test on **Diagnostics** records the microphone as apps hear it.

#### Cables for the microphone {#microphone-cables}

If a cable is installed, a new device's microphone plays into it: VB-CABLE first, otherwise the Hi-Fi Cable, unless the Hi-Fi Cable is the device's **Output Source**. The microphone starts on **Auto**.

| Cables installed | Sound comes from | Microphone plays into |
|:-----------------|:-----------------|:----------------------|
| Both | The Hi-Fi Cable | VB-CABLE |
| One | A monitor's or TV's audio if there is one, otherwise the Windows default output | That cable |
| None, with a monitor's or TV's audio and a sound card | The monitor or TV | The sound card, set to **Off** |
| None, in all other cases | The Windows default output | – |

A device that supports only LE Audio always starts with **Windows default**.

*CABLE Input* and *CABLE Output* are the two ends of one cable. A virtual Output Source plus the microphone therefore needs two cables (see [Virtual cables](#virtual-cables)):

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart LR
    apps["Apps"] --> hifi["Hi-Fi Cable"] --> bc1["BlueCaster"] --> hp["Headphones"]
    mic["Headphones'<br>microphone"] --> bc2["BlueCaster"] --> vb["VB-CABLE"] --> rec["Apps that use<br>the microphone"]
```

- When you install a cable later, BlueCaster reconfigures the devices it set up automatically. An Output Source or microphone you chose yourself is left as it is.
- The **Input Source** list leaves out the cable BlueCaster captures, and the **Output Source** list leaves out the cable the microphone plays into.

Warnings under **Input Source**:

- The Hi-Fi Cable's playback and recording sides run at different sample rates in Windows' Sound settings. If apps hear nothing, set both to the same rate.
- The microphone's cable is the Windows default output. Apps would hear the playback mixed with the microphone.

#### Equalizer {#equalizer}

**Equalizer** shapes the sound sent to a device with up to 16 points. The equalizer is off by default. A new equalizer starts with ten flat points at the standard 10-band frequencies.

| Action | How |
|:-------|:----|
| Add a point | Double-click the graph, or click **Add point** |
| Move a point | Drag it: left/right changes the frequency, up/down the gain (±12 dB) |
| Change its width (Q) | Scroll the mouse wheel over it |
| Change its type or delete it | Right-click it: **Peak**, **Low shelf**, **High shelf**, **Low cut**, **High cut** |
| Set exact values | Click a point and use the fields below the graph |
| Use the keyboard | Tab to a point; the arrow keys move it (Shift: larger steps), Page Up / Page Down change Q, Delete removes it |
| Save the points to a file | **Export**: Equalizer APO format, which AutoEq and many other EQ apps also use |
| Load points from a file | **Import**: replaces the points with an Equalizer APO or AutoEq parametric EQ (.txt), up to 16 filters. BlueCaster sets its own preamp |
| Save the points as a preset | Enter a **Preset name** and click **Save preset**. A preset with the same name is replaced |
| Switch to another preset | Choose one from the **Preset** list. All devices share the same presets |

- Changes apply while the device streams, without reconnecting.
- To keep boosts from clipping, BlueCaster lowers the level by the curve's highest boost. Raising a band therefore makes the rest quieter, rather than that band louder.

**Headphone equalizer**, at the bottom of the dialog, controls the earbuds' own equalizer, with the same presets and bands as the maker's app. It appears while supported earbuds are streaming (see [Home](#home) for the makers).

- The setting is saved on the earbuds, so it also applies when you listen on your phone.
- Choose **Custom** to show a slider for each band.
- BlueCaster's equalizer and the headphone equalizer add up. To fine-tune on the PC, set the headphone equalizer to a flat preset.

#### All audio devices {#all-audio-devices}

**All audio devices**, above the list, holds the switches that apply to every device:

- **Windows Volume Sync** (see [Volume](#volume))
- **Volume limit** (see [Volume](#volume))
- **Control playback with the audio device's buttons** (see [Headphone buttons](#headphone-buttons))
- **Reconnect automatically** (see [Connection Timeouts](#connection-timeouts))
- **Connect to the last used device at startup** (see [Reconnecting](#reconnecting))

In developer mode, **All audio devices** also has a **Developer** tab, where you set how BlueCaster reconnects headphones that went out of range (see [Reconnect when out of range](advanced#away-reconnect)).

### Diagnostics

#### Tabs and tools {#diagnostics-tabs}

| Tab or tool | What it shows |
|:------------|:--------------|
| **Stream** | While streaming: bitrate, drops, send queue and reported delay (see [Link Quality and AFH](#link-quality)). With the headset microphone open, also the call link and a **Microphone** card |
| **Radio** | Signal, radio time and AFH channels while streaming. Also which of the 79 Bluetooth channels the link uses, with the Wi-Fi channels and tips for a cleaner link (see [The Radio tab](advanced#radio-tab)) |
| **Audio capture** | While streaming: the **Output Source**, its format, and the audio dropped because the PC fell behind |
| **Codec details** | In developer mode, while streaming: the media payload and codec frames, and what the device lists next to what is in use |
| **Microphone** | Tests a classic device's headset microphone: **Record** records up to 10 seconds, **Play** plays the recording on the headphones. Not for LE Audio yet |
| **Connection Flow** | The eleven stages of the latest connection attempt, each marked OK, Warning or Failed |
| **Log** | The live log, filtered by level, by text, or to the current attempt. **Open log folder** opens the log files, which are not masked |
| **Start HCI Capture** | Records the Bluetooth traffic (see [Verifying the Media Stream](advanced#verify-stream)) |
| **Copy Diagnostics** | A summary for a bug report: version, OS, adapter, audio device, flow, warnings and the recent log |

**Mask Bluetooth addresses** (on by default) replaces addresses and device names with `<addr-1>`, `<device-1>` and so on. Masking also hides USB serial numbers, file paths and your user name. Crash reports and copied error texts are masked the same way.

#### Report a problem {#report-a-problem}

1. Under **Verbose logging**, choose **Detailed (debug)** or **Everything (trace, 1 hour)**.
2. Reproduce the problem.
3. Under **Diagnostic bundle**, click **Save…**, and choose whether to include HCI captures. BlueCaster saves a single `.zip` with the logs, crash reports, system information, settings (never the link keys) and the HCI flight recorder.
4. Click **Report on GitHub** to open a new bug report, filled in with the diagnostic info. Drag the bundle into it.

- Debug logging stays on for 24 hours, including across restarts, then turns off automatically.
- Bundles are saved in `logs\bundles\` of the settings folder. The newest 3 are kept.

{: .note }
Leave HCI captures off unless you were asked for them. HCI captures in the bundle contain no audio, Bluetooth addresses, device names or pairing keys. If you include HCI captures and have used **Read chip info** in developer mode, the bundle also contains that report, with the adapter's address.

#### Always recorded {#always-recorded}

BlueCaster also records some data all the time, so that a problem that happened only once can still be investigated:

- **HCI flight recorder**: the last few minutes of Bluetooth traffic, without pairing keys, saved to `logs\hci\` when a stream fails or a connection is lost. The newest 10 files are kept.
- **Crash reports**: a text file in `logs\crash\`, plus a minidump on Windows. The newest 5 per program are kept.
- **Logs**: a normal day's log is well under 1 MB, and 7 days are kept. With verbose logging, a day's file holds at most 100 MB of debug lines.

### Adapters

#### Adapter list {#adapter-list}

- **Driver** is **Original driver** (the one Windows or the manufacturer installed) or **WinUSB** (the one BlueCaster uses).
- Most adapters show their address and Bluetooth version once Windows' Bluetooth or BlueCaster has used them. Realtek adapters show their address from the start.

#### Driver and firmware {#adapter-driver-firmware}

- **Replace with WinUSB driver** / **Restore original driver** (see [Setup](setup#winusb)). Windows asks for administrator permission each time.
- Restoring also copies BlueCaster's newer pairings to Windows, for the devices Windows had paired through this adapter. These devices then connect in Windows without pairing again.
- **Bluetooth Chip** has **Download Firmware**, **Open Download Page** and **Open Firmware Folder** (see [Firmware](setup#firmware)). Adapters from other vendors show where their firmware comes from, such as **From MediaTek's driver** or **Not needed**.
- A Realtek adapter whose firmware comes from Realtek's Windows driver shows **Use custom firmware**. **Use the driver's firmware** switches back.

{: .note }
**Limitation:** restoring does not copy LE keys to Windows. A device that Windows uses over LE (LE Audio) must be paired again in Windows. Developer mode can try copying the LE keys (see [Debug](advanced#developer-debug)).

#### Adapters BlueCaster cannot use {#unsupported-adapters}

An adapter BlueCaster cannot use (some MediaTek, Qualcomm and Realtek models) keeps its driver. Its WinUSB and firmware buttons are disabled. With **Chip tools and unsupported adapters** on under **Tools > Choose tools**, you can assign WinUSB anyway and read the chip's details for a report (see [Chip](advanced#developer-chip)).

#### Bluetooth and Wi-Fi {#adapter-bluetooth-wifi}

- **Avoid Wi-Fi channels**, on the **Radio** tab: Auto, Off or Manual (see [Avoiding Wi-Fi channels](#avoid-wifi)).
- **Bluetooth stack**: the state of Bluetooth, and **Restart Bluetooth**.

#### Two adapters {#two-adapters}

- Once two adapters have WinUSB, each card has **Use this adapter**. Bluetooth then restarts on that adapter, and an active stream reconnects.
- **Choose automatically** goes back to the first adapter found.
- A chosen adapter that is not in use yet, for example because another program uses it, is marked **Chosen**.

### Settings

| Tab | Settings |
|:--------|:---------|
| General | Appearance: Language, theme (System / Light / Dark), device order (By name / By date added)<br>Startup: **Start with Windows** and **Start in the tray** (see [Start with Windows](#autostart)), **Minimize to System Tray** and **Open the tray window from** (see [Tray and Flyout](#tray))<br>Notifications: **Notify when a device connects** (on by default); **Notify when the battery is low**: **Below 20%** (the default), **Below 10%**, **Below 5%** or **Never**, once per connection<br>**Ask me to report when a device works well** (on by default): Home asks after 30 minutes of trouble-free playback over at least two days. The report opens in your browser, and nothing is sent until you submit it |
| Shortcuts | Shortcuts for **Connect or disconnect**, **Disconnect**, **Switch to the next device**, **Volume up**, **Volume down**, **Mute or unmute the microphone**, **Switch the headset microphone mode**, **Turn the equalizer on or off**, **Open BlueCaster**, **Open or close the tray window** and **Reset audio delay** (see [Delay that grows](#growing-delay)). |
| Updates | **Check for Updates**, **Check for Updates on Startup**, **Include Pre-releases in Update Checks**, **Update now** (see [Updates](#updates)) |
| Advanced | **Enhanced audio priority** (Windows, off by default): may reduce audio dropouts when the PC is under heavy load<br>**Developer mode** (see [Advanced and Developer Mode](advanced#developer-mode)), **Open Settings Folder**, **Run setup**, **Back up**, **Restore**, **Reset all settings** |

- The shortcuts work in every app, including games.
- To set a shortcut, select its button and press the keys: Ctrl, Alt, Shift or Win together with a letter, a digit, F1 to F24, Space, an arrow key, Insert, Delete, Home, End, Page Up, Page Down, or a numpad key other than Enter. Numpad digits and the decimal key work only while Num Lock is on.
- **Bluetooth adapter** has a shortcut for each of the two [adapter options in the tray menu](#tray-adapter).
- **Noise control** has a shortcut for each mode, plus **Next mode** and **Off**. Press a mode's shortcut once to turn that mode on, and again to turn noise control off. **Next mode** switches to the next mode the earbuds support. These shortcuts appear while the connected earbuds offer noise control, and always in developer mode.

**About** shows the version, the licenses and the virtual audio cables' dialog.

### First-Run Setup

The **Setup Wizard** opens on the first start, until you finish or skip it once. **Settings > Advanced > Run setup** opens it again. See [Setup](setup#first-run).

## Tray and Flyout {#tray}

- **Left-click** the tray icon to open the flyout.
- **Right-click** for the menu: **Open BlueCaster**, your devices (click one to connect it; if you have more than 10, the rest are under **More devices**), the **Noise control** modes while streaming to earbuds with noise control, **Disconnect** and **Exit**.
- While you're streaming, the menu can also show **Volume** (if the headphones report their volume), **Headset microphone** with its modes (if **Microphone for apps** is set up), **Equalizer** (if the device has an [equalizer](#equalizer) set up) and **Reset audio delay** (see [Delay that grows](#growing-delay)).
- To see the battery level of the device you're streaming to as a number on the tray icon, turn on **Developer > Features > Show battery level on the tray icon** in developer mode. If the device doesn't report a battery level, the tray icon keeps the BlueCaster logo.

### Switching the adapter from the tray {#tray-adapter}

From the tray menu, you can switch the Bluetooth adapter between BlueCaster and Windows:

- **Return the adapter to Windows** stops streaming, then lets Windows use the adapter again.
- **Switch the adapter to BlueCaster and connect** takes the adapter back and connects the device you used last. This option appears only if BlueCaster has used the adapter before. Devices paired with Windows through the adapter stop working until you return the adapter to Windows.

Windows asks for administrator permission each time. If you need to decide something first, the **Adapters** screen opens instead. This happens, for example, when a driver package must be removed or a mouse would stop working in Windows.

### Where the flyout opens {#flyout-position}

**Settings > General > Open the tray window from**:

| Choice | The tray icon opens | The flyout |
|:-------|:--------------------|:-----------|
| **Tray icon** (default) | The flyout | Opens from the tray icon |
| **Quick Settings (the volume button)** (Windows 11) | The main window | Opens with Quick Settings, on top of its panels, and closes with them |
| **Nowhere** | The main window | Does not open |

### Minimizing and closing {#tray-minimize}

- With **Settings > General > Minimize to System Tray** on (the default), minimizing or closing the window only hides it in the tray. Streaming continues.
- With the setting off, the window minimizes to the taskbar, and closing it quits BlueCaster.
- **Exit** in the tray menu, or **Settings > Quit BlueCaster**, stops streaming, releases the adapter and closes BlueCaster completely.

## Start with Windows {#autostart}

With **Settings > General > Start with Windows** on, BlueCaster starts when you sign in and opens the main window. If **Start in the tray** is also on, only the tray icon appears. Both options are off until the [first setup](setup#first-run) turns them on.

## Linux (Experimental) {#linux}

BlueCaster's window has not been tested on a real Linux desktop or with real headphones yet. To install BlueCaster and set up your adapter, see [Setup](setup#linux).

On Linux, the following is different from Windows:

- **Opening the window:** Open BlueCaster from the app menu. If you did not install the [Debian packages](setup#linux-package), run `target/release/bluecaster` in the source folder. The window supports Wayland and X11.
- **System tray:** If your desktop has a system tray, BlueCaster shows an icon there. On GNOME, tray icons need an extension. Click the icon to open the window. Linux has no tray flyout.
- **Closing the window:** The audio continues. To stop BlueCaster, choose **Settings > Quit BlueCaster** or run `bluecaster-core --quit`. If your desktop has a system tray, you can also turn off **Settings > General > Close to System Tray**. Closing the window then quits BlueCaster.
- **Starting automatically:** Turn on **Settings > General > Start at sign-in**. The BlueCaster window opens each time you sign in. If your desktop has a system tray, you can also turn on **Start in the tray** to show only the icon.
- **Output Source:** Choose **System default**, a sound device, an app or the virtual device **BlueCaster**. With the virtual device, you hear the sound only in your headphones. You do not need a virtual cable. Capturing sound requires [PipeWire](setup#linux-sound).
- **Volume:** **Windows Volume Sync** is called **System Volume Sync**.
- **Headphone buttons:** The buttons control the media player that is playing, or the one you used last. The player must support your desktop's media controls.
- **Updates:** BlueCaster tells you about new versions but cannot install them. Download the new packages from the release page, or build them if there are none for your system. Then [install the packages](setup#linux-package).
- **Settings folder:** BlueCaster keeps its settings in `~/.config/bluecaster`.
- **Drivers:** Linux needs no driver, so BlueCaster has no driver buttons and cannot import pairings from Windows.
- **Adapter access:** On the **Adapters** page, choose whether BlueCaster uses the adapter directly or through the system's driver. **Auto** shows its choice in parentheses. [Setup](setup#linux) compares the two ways.
- **Microphone:** Choose **BlueCaster Microphone** as the microphone in your app. The headphones' microphone turns on only while an app is recording. BlueCaster needs [direct access to the adapter](setup#linux-microphone).
- **Shortcut keys:** Your desktop must let apps register shortcuts, as current versions of GNOME and KDE Plasma do. On other desktops, **Settings** has no **Shortcuts** tab. Use Super instead of Win. Your desktop may ask you to confirm the shortcuts. You can also change them in your desktop's settings.

## macOS (Experimental) {#macos}

BlueCaster for macOS has not been tested with real Bluetooth adapters or headphones yet. To get started, see [Setup](setup#macos).

On a Mac, the following is different from Windows:

- **Menu bar:** BlueCaster has a menu bar item instead of a tray icon and flyout. The menu shows the connection status and the battery level. From the menu you can also connect or disconnect a device, change the volume, switch the headset microphone mode, reset the audio delay, turn the equalizer on or off, change noise control, open BlueCaster and quit.
- **Closing the window:** The audio continues and BlueCaster stays in the Dock. Click the Dock icon to open the window again. To stop BlueCaster, choose **Quit BlueCaster** or press Cmd+Q.
- **Starting automatically:** Turn on **Settings > General > Start at sign-in**. The BlueCaster window opens each time you sign in to your Mac.
- **Settings:** You can also choose **BlueCaster > Settings…** in the menu bar or press Cmd+, (comma).
- **Shortcut keys:** Use Control, Option and Command instead of Ctrl, Alt and Win.
- **Notifications:** macOS asks for your permission the first time BlueCaster needs to show a notification. If you do not allow notifications, the notification options do not appear in **Settings**. You can change your choice in **System Settings > Notifications**.
- **Output Source:** Choose **System default**, a sound device, a virtual device or an app. An app appears in the list once it has played sound. For Safari, choose **com.apple.WebKit.GPU** while a web page is playing sound. Sending the sound of an app, or of an output device that also has a microphone (such as a USB headset), has not been tested on a Mac yet.
- **Microphone:** To use the headphones' microphone in your apps, you need a virtual audio device. See [Using the headphones' microphone](setup#macos-microphone).
- **Volume:** **Windows Volume Sync** is called **System Volume Sync**.
- **Updates:** BlueCaster tells you about new versions but cannot install them. Download the new version from the release page, or [build it](building#macos) if there is none for macOS. Then replace the app.
- **Settings folder:** BlueCaster keeps its settings in `~/Library/Application Support/BlueCaster`.
- **Drivers:** macOS needs no driver, so BlueCaster has no driver buttons and cannot import pairings from Windows.
- **Headphone buttons:** To control playback with the headphones' play/pause and track buttons, turn on **Developer > Features > Control playback with the audio device's buttons** in developer mode. This has not been tested on a Mac yet.

## Settings Folder {#settings-folder}

BlueCaster keeps its settings, saved devices, pairings and logs in `%AppData%\BlueCaster` (**Settings > Advanced > Open Settings Folder**). To use a different folder, such as one shared by several Windows installations on the same PC:

1. Quit BlueCaster (**Settings > Quit BlueCaster**).
2. To keep your current settings, copy everything in `%AppData%\BlueCaster` to the new folder.
3. Open **Edit environment variables for your account** from the Start menu. Add a variable named `BLUECASTER_CONFIG_DIR` and set its value to the folder, for example `D:\BlueCaster`.
4. Sign out, sign back in, and start BlueCaster.

- On each installation, enter the path as that installation sees it: drive letters can differ.
- Installations that use the same Bluetooth adapter also share pairings.

{: .warning }
Don't run BlueCaster on two installations with the same folder at the same time.

## Backup, Restore and Reset {#backup}

**Settings > Advanced > Backup** saves your settings, profiles, saved devices and firmware files to one .zip file.

- **Back up**: turn on **Include pairings** to keep your headphones' pairings too. The pairing keys stay encrypted, so only the same user account can restore them.
- **Restore** replaces your current settings and saved devices, and the pairings if the backup has them. Pairings that are not in the backup are kept. A backup from a newer version of BlueCaster can't be restored.
- **Reset all settings** removes your settings, profiles, saved devices and pairings. You'll need to pair your headphones again. Firmware files, logs and the adapter's driver are kept.

Streaming stops during a restore or reset, and BlueCaster restarts automatically. Logs are not part of a backup.

## CLI Mode {#cli-mode}

`bluecaster-core.exe --cli` streams from a console, using the same core as the window.

- Quit BlueCaster first (tray > **Exit**), because only one program can use the adapter at a time.
- The CLI does not read the saved devices' settings. You pass everything as options.
- For all options, including those for testing, see [All Options](advanced#all-options).

### Basic

```bash
# Auto-select best codec
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF
```

Ctrl+C stops streaming.

### Codec Selection

```bash
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c ldac      # LDAC
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aptxhd    # aptX HD
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aptxll    # aptX Low Latency
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aptx      # aptX
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aac       # AAC
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c sbc       # SBC
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c lhdcv5    # LHDC V5
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c opus      # Opus (48 kHz, 256 kbps)
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c opus05    # PipeWire's Opus 05 (to PipeWire sinks)
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c ssc       # SSC, Samsung's codec for Galaxy Buds
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aptxad    # aptX Adaptive (48 kHz; --rate 96000 for 96 kHz)
```

`-c auto` (the default) uses Auto-select's order. If the headphones do not offer the requested codec, the CLI stops with an error. Add `--fallback` to use the best codec they offer instead, as the app does.

### Quality

```bash
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c ldac -q hq   # High, 990 kbps (default)
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c ldac -q sq   # Medium, 660 kbps
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c ldac -q mq   # Low, 330 kbps

# LHDC V5: hq 1000 / mhq 900 / sq 500 / mq 400 kbps
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c lhdcv5 -q sq   # Medium, 500 kbps

# aptX Adaptive: hq 427 / ll 265 kbps
bluecaster-core.exe --cli -d AA:BB:CC:DD:EE:FF -c aptxad -q ll   # Low Latency
```

The other codecs have no quality setting. A codec without the chosen level runs at `hq`.

### ABR (Adaptive Bit Rate) {#abr}

ABR lowers the bitrate when the Bluetooth connection is unstable, and raises it when conditions improve. In the window, ABR is in a codec's settings. In CLI mode, add `-a`.

| Codec | What ABR does |
|:------|:--------------|
| LDAC | Moves between its quality modes |
| LHDC V5 | Stays between 160 and 400 kbps. Drops to the lowest step as soon as the connection struggles, then climbs back up one step every 5 s |
| aptX Adaptive | Steps between its levels within High (see [aptX Adaptive](#aptx-adaptive)) |
| SSC | Steps down from 192 to 128, then 88 kbps (at 96 kHz: from 584 to 291, then 152 kbps) |
| SBC, SBC XQ | Lowers the bitpool by 2, and raises it by 1 each second |

With SBC, SBC XQ, LHDC V5, aptX Adaptive and SSC, a device that copes one step lower settles there. ABR retries a step it had to back off from after 10 s, then after twice as long each time, up to 2 minutes.

### Device Discovery

Put the headphones into pairing mode first.

```bash
# Nearby devices, found with the USB adapter (10 seconds; --scan 20 for longer)
bluecaster-core.exe --cli --scan
```

## Capture Modes {#capture-modes}

The capture mode decides which audio reaches the headphones. Choose it as the **Output Source** on **Audio Devices**:

| Mode | What it records |
|:-----|:----------------|
| Windows default | What the Windows default output device plays: all apps mixed |
| Virtual Device | What apps play into the selected device (e.g., VB-CABLE) |
| A sound device | What one output device plays (speakers, a USB headset, a TV, ...) |
| Application | Only what one app plays. Needs Windows 11 or Windows 10 version 2004 (build 19041) or later |

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    apps["Apps"] --> out["Output device<br>(speakers, HDMI TV, ...)"]
    apps --> virt["Virtual device<br>(VB-CABLE, ...)"]
    out --> there["Plays there as well"]
    out -.->|"Windows default /<br>a sound device"| bc["BlueCaster"]
    virt -.->|"Virtual Device"| bc
    apps -.->|"Application:<br>one app"| bc
    bc --> hp["Bluetooth headphones"]
```

{: .note }
Capturing **Windows default** copies the audio, so the audio also plays on the default output device. To hear it only on the Bluetooth headphones, use a virtual device such as VB-CABLE.

### Windows default output while connected {#default-output-while-connected}

With a virtual device or a sound device, BlueCaster makes the selected device the Windows default output while streaming. Apps then play to it without changing Windows settings.

- When streaming stops, BlueCaster switches back to the previous default device.
- To keep your own default output (with Voicemeeter, for example), clear **Default** beside the **Output Source** list.
- The default communications device (used by calling apps) does not change. To switch it together with the default output, turn on **Audio Devices > Switch the default communications device together with the default output**. When streaming stops, BlueCaster switches back to the previous communications device too. The default microphone does not change.
- Some apps keep playing on the previous device until they are restarted.
- If BlueCaster exits unexpectedly, change the default device back in Windows Sound settings.

### Virtual cables {#virtual-cables}

VB-Audio's **Hi-Fi Cable** is recommended for the sound, because it adds the least delay. It is listed as *HiFi-Cable & ASIO-Bridge* on [VB-Audio's page](https://vb-audio.com/Cable/). **VB-CABLE** is recommended for the headphones' microphone.

- While either cable is missing, **Audio Devices** and the setup show a warning. The warning's **Learn more** lists both cables.
- VB-CABLE's **Install** downloads VB-Audio's VB-CABLE package (1.3 MB) and installs it unchanged. If the cable does not appear, restart Windows.
- The Hi-Fi Cable's **Download** opens VB-Audio's page. The Hi-Fi Cable comes with ASIO Bridge.
- If a cable is still listed after you uninstall it, restart Windows.

{: .note }
Both cables are donationware by VB-Audio ([vb-cable.com](https://vb-cable.com/)), and donations go to VB-Audio. In a company or other organisation, VB-Audio asks for a licence per installation ([licensing](https://vb-audio.com/Services/licensing.htm)).

### Sound devices {#sound-devices}

A spare output, such as a monitor's HDMI audio, can stand in for a virtual cable.

If the device is missing when BlueCaster connects (unplugged or disabled), BlueCaster sends **Windows default** instead, and the connection status says so.

{: .note }
With the sample rate on Auto, BlueCaster asks Windows for 48 kHz (or another rate the headphones list) and Windows resamples. You do not need to change the **Default format** in Windows' Sound settings. For LDAC at 96 kHz, choose 96 kHz in the codec's settings.

### Exclusive mode {#exclusive-mode}

An app that plays in exclusive mode ("WASAPI Exclusive") bypasses the Windows mixer, so BlueCaster cannot record that audio from the device.

- With a virtual cable, BlueCaster records the cable's recording side (*CABLE Output*) instead, and switches back when the app releases the cable.
- Most sound devices have no recording side. The headphones get no audio while the app holds the device, and Home says so.

To avoid this, switch the app to shared mode, or:

1. Open **Control Panel > Sound**.
2. On the **Playback** tab, select the device and click **Properties**.
3. On the **Advanced** tab, clear **Allow applications to take exclusive control of this device**.

### Application mode {#application-mode}

Application mode sends the audio of one app, for example a music player, a browser or an effects app.

1. On **Audio Devices**, open the **Output Source** list. Under Application, the list shows the apps that are playing audio right now.
2. If your app is missing, start playback in it and click **Refresh**.
3. Choose the app.

- The app's child processes are included, so browsers work too.
- The app does not need to be running. BlueCaster starts sending once the app starts, and picks the app up again after the app restarts.
- The app also keeps playing on its own output device. To hear it only on the headphones, mute that output device. This does not affect what BlueCaster captures.
- The app's slider in the Windows Volume Mixer changes the level sent to the headphones. The master volume and the volume keys do not (with **Windows Volume Sync**, they change the headphones' volume instead).

{: .warning }
Do not mute the app in the Windows Volume Mixer, or the headphones get silence too.

### Volume {#volume}

While streaming, the **Volume** slider on Home and in the tray flyout sets the volume on the headphones themselves, so the audio keeps its full resolution.

- The slider needs AVRCP absolute volume on the headphones. Otherwise it is disabled.
- At volume 0, BlueCaster sends silence, because many headphones still play faintly at their lowest volume.
- Turn the mouse wheel over the slider to change the volume in 2% steps.
- Each device's volume is saved and restored when the device connects.
- **Volume limit** (on **Audio Devices**) sets the highest volume that headphones and speakers can play at. At 100%, the default, there is no limit. If a device plays louder than the limit, BlueCaster turns it down. Raising the limit does not change the volume.

#### Windows Volume Sync {#windows-volume-sync}

**Windows Volume Sync** (on **Audio Devices**; on by default) links a Windows volume to the headphones' volume while streaming:

| Output Source | Synced volume |
|:--------------|:--------------|
| **Windows default**, an application | The default output device |
| A virtual device, a sound device | The selected device |

- The headphones' buttons, the **Volume** slider and the synced Windows volume move together.
- The audio is lowered only once, on the headphones.
- If the synced volume also changes the captured audio, the volume applies twice. Turn the sync off in that case (see [System-wide effects apps](#effects-apps)).
- Mute is not synced: muting the output device keeps the PC silent and does not mute the headphones.
- To see the new volume on screen when you change it on the headphones, turn on **Show the Windows volume indicator when you change the volume on the audio device**. BlueCaster then sends Windows the matching volume key (up or down). The indicator appears only when the synced device is the Windows default output device. Other programs that react to the volume keys also receive these keys.

### Headphone buttons {#headphone-buttons}

The headphones' play/pause, next, previous and stop buttons control playback on the PC while streaming. BlueCaster passes them to Windows as media keys, which go to the app shown in the Windows media controls.

- Play and pause both act as the Windows Play/Pause key.
- Fast forward and rewind have no Windows media key. They work only with LE Audio headphones, in apps that support them.
- To turn the buttons off, for example if another program also reacts to the media keys, use **Audio Devices > Control playback with the audio device's buttons**.
- The buttons need AVRCP, which nearly all headphones have.

### System-wide effects apps {#effects-apps}

A system-wide effects app (an equalizer, a sound enhancer, a virtual surround app, ...) usually installs its own virtual output device. The Output Source decides whether the headphones get the effects:

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    apps["Apps"] --> own["Effects app's own<br>virtual device"]
    own --> fx["Effects app"]
    fx --> out["Effects app's<br>output device"]
    own -.->|"Virtual Device:<br>before the effects"| bc["BlueCaster"]
    fx -.->|"Application:<br>after the effects<br>(recommended)"| bc
    out -.->|"Virtual Device:<br>after the effects"| bc
    bc --> hp["Bluetooth headphones"]
```

On Windows versions without Application mode, choose the effects app's output device, e.g. VB-CABLE set as its output.

- In Application mode, the effects app's output device only serves as a destination. To keep the PC silent, choose an output nobody listens to (e.g., a monitor's HDMI audio), or mute that device. The device must be enabled and connected.
- If the effects app's virtual device is the Windows default output, its volume also lowers what the effects app receives. Turn **Windows Volume Sync** off, and use the headphones' volume instead.

#### Why BlueCaster has no virtual output device of its own {#no-virtual-device}

Listing Bluetooth headphones as a Windows output device would need a kernel-mode audio driver. A bug in such a driver can crash Windows. Windows also loads only drivers that Microsoft has signed, and signing needs a company account and a costly certificate. Application mode, or a free virtual device such as VB-CABLE, covers the same use.

## Codec Comparison

| Codec | Best For | Trade-off |
|:------|:---------|:----------|
| LHDC V5 | Highest bit rate and sample rate (up to 1000 kbps, 192 kHz) | Few devices; needs a stable connection |
| LDAC (HQ) | Highest audio quality on many Sony and Android-oriented devices | Higher latency, needs stable connection |
| LDAC (ABR) | Quality + stability | Bitrate fluctuates with connection |
| aptX Adaptive | High quality with a low-latency mode, on Qualcomm-based devices | Bit rate varies with the link |
| Opus | Efficient, good quality at 256 kbps | Few sinks (Android's A2DP Opus, PipeWire) |
| aptX HD | High quality, wider device support | Fixed 529/576 kbps |
| aptX | Widest aptX device support | 16-bit, 352/384 kbps |
| aptX LL | Gaming, video (low latency) | Lower audio quality (16-bit) |
| AAC | Apple devices, good efficiency | Moderate quality |
| SSC | Samsung Galaxy Buds | Auto never picks it |
| LC3 | LE Audio headphones and earbuds | Needs an adapter that supports LE Audio |
| LC3 LL | Gaming with LE Audio headsets (low latency) | Dropouts are more likely on a weak connection |
| SBC XQ | Much better than SBC on any device whose SBC allows it | Needs dual channel and bitpool ≥ 29; ~385-552 kbps |
| SBC | Maximum compatibility | Lowest audio quality |

## aptX Family and aptX Adaptive {#aptx-compatibility}

BlueCaster encodes three aptX codecs with [libopenaptx](https://github.com/pali/libopenaptx). For aptX Adaptive, BlueCaster uses the encoder of [AKS-Logic/aptx-adaptive-linux](https://github.com/AKS-Logic/aptx-adaptive-linux) (see [aptX Adaptive Encoder](advanced#aptx-adaptive-encoder)).

{: .note }
**Only need classic aptX?** Windows 10 already supports classic aptX in its built-in Bluetooth stack, so BlueCaster is not required for it.

| Codec | Vendor ID / Codec ID | RTP header | Status |
|:------|:---------------------|:-----------|:-------|
| aptX Adaptive | 0x000000D7 / 0x00AD | Yes | Supported (265-646 kbps, 48 / 96 kHz, 24-bit) |
| aptX HD | 0x000000D7 / 0x0024 | Yes | Supported (529/576 kbps, 24-bit input) |
| aptX | 0x0000004F / 0x0001 | No | Supported (352/384 kbps at 44.1/48 kHz) |
| aptX Low Latency | 0x0000000A or 0x000000D7 / 0x0002 | No | Supported (352/384 kbps) |

### aptX Adaptive {#aptx-adaptive}

{: .note }
aptX Adaptive is confirmed with real headphones at 48 kHz and 96 kHz ([#86](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/86)). [Reports welcome](https://github.com/SeiyaFunaokaJP/BlueCaster/issues/11).

- **Format**: 48 kHz stereo, 24-bit. Auto streams 48 kHz.
- **96 kHz**: in High only, when you choose it in the codec's settings (CLI `--rate 96000`). The settings offer 96 kHz only for headphones that list it (aptX Adaptive R2).
- **Headphones**: R1 sinks (e.g. B&W Px7 S2e) and R2 sinks.
- **No sound**: if the headphones connect but stay silent, turn on **Source-timed** in the codec's settings (see [Source-timed](advanced#aptx-adaptive-source-timed)).

| Quality (**...** / `-q`) | R1 sinks | R2 sinks | Packets |
|:-------------------------|:---------|:---------|:--------|
| High (`hq`) | 427 kbps | 427 kbps (96 kHz: 646 kbps) | 12 ms (96 kHz: 8 ms), 656 bytes |
| Low Latency (`ll`) | 265 kbps | 270 kbps | 10 ms, 348 bytes |

**ABR** steps down one level (Standard, then Mobile: R1 364 / 318 kbps, R2 270 / 204 kbps) while 3 or more packets wait to be sent, and back up after ~3 s without a backlog. Low Latency has no ABR.

### There is no "fallback" from aptX Adaptive to aptX

Headphones list each codec separately, so aptX Adaptive cannot fall back to classic aptX inside the codec.

- **The headphones also list classic aptX**: Auto picks aptX Adaptive, which ranks higher. Classic aptX is used when you choose it.
- **The headphones list only aptX Adaptive**: choosing aptX falls back to the best codec they offer, usually aptX Adaptive itself.

### Explicitly Selected Codec Not Offered {#codec-fallback}

| Where | Behavior |
|:------|:---------|
| App (**Codecs**, Auto off) | Connects with the first codec in the device's order that the headphones offer. The codec badge briefly says which codec is used instead and why |
| CLI (`-c <codec>`) | Stops with an error ("Device does not support ..."). Add `--fallback` to fall back as the app does, or use `-c auto` |

For example, with Opus chosen and headphones offering aptX Adaptive, aptX, AAC and SBC, BlueCaster uses aptX Adaptive, not aptX.

```mermaid
---
config:
  flowchart:
    wrappingWidth: 480
    rankSpacing: 30
---
flowchart TD
    q{"Do the headphones offer<br>the chosen codec?"}
    q -->|"Yes"| use["Connects with it"]
    q -->|"No"| how{"How was it chosen?"}
    how -->|"App: card chosen<br>while they offered it"| fb["First codec in the device's<br>order that they offer, as Auto;<br>the codec badge says why"]
    how -->|"App: card chosen<br>while they did not"| force["Asked for anyway:<br>error if they refuse"]
    how -->|"CLI: -c"| cli["Error<br>(--fallback: as the app)"]
```

### Codec Missing While the Headphones Are Connected to Another Device {#sep-in-use}

A codec can be missing because the headphones are also connected to a phone or another PC. A codec that streams there cannot be used until that stream stops. Some headphones offer high-resolution codecs only while a single device is connected. The error then says that endpoints are in use by another device.

1. Disconnect the headphones from the phone / PC, or turn dual connection off in the headphones' app.
2. Connect again.

- A PC whose built-in Bluetooth is still paired with the headphones also counts as another device.
- Sony headphones such as the WH-1000XM4 do not offer LDAC while **Connect to 2 devices simultaneously** is on. Turn it off in the Sony Sound Connect app. Some models, such as the WH-1000XM6, support LDAC together with multipoint.
- Some headphones offer a codec only after you turn it on in the maker's app, or only while they are connected to a single device. For headphones from Sony, Soundcore, Nothing, EarFun, Xiaomi, Technics, Audio-Technica, Edifier, Cambridge Audio, UGREEN, Baseus, realme and FiiO, **Home** shows which app to check above the device cards.
- The headphones' own app needs its own link from the phone or from this PC's built-in Bluetooth. While that link is up, codec changes may take longer or fail. [EncoDeck](works-with) uses BlueCaster's own link instead.

### Sample Rate

aptX, aptX HD and aptX LL support only 44.1 kHz and 48 kHz.

### Checking What Your Headphones Offer

Connect to the headphones, open **Diagnostics** and type `remote` into the log filter:

```
capability discovery complete (LDAC=false aptX HD=false aptX LL=false aptX=true aptX Adaptive=true SBC=true SBC XQ=true AAC=true LHDC V5=false Opus=false Opus 05=false SSC=false FastStream=false)
```

- `aptX=true`: classic aptX is available, even if `aptX Adaptive=true` too.
- `aptX Adaptive=true [not usable]`: the headphones offer aptX Adaptive without 48 kHz stereo, which BlueCaster needs.
- `remote vendor codec ... - unsupported`: a vendor codec that BlueCaster does not implement.

{: .note }
The log files in the settings folder are not masked. Check them before attaching one to a report.

## Link Quality and AFH {#link-quality}

**Diagnostics > Stream** shows what BlueCaster sends while streaming. Signal and AFH are on the **Radio** tab, and audio dropped by the PC is on the **Audio capture** tab. Home and the tray flyout summarize the link quality as Good, Fair or Poor, or as PC busy when the link is fine but the PC dropped audio.

| Value | Meaning |
|:------|:--------|
| Packets dropped before sending | The radio link could not keep up |
| Audio dropped at capture | The PC fell behind |
| **Signal vs. ideal** | The RSSI relative to the controller's ideal range: 0 = fine, negative = too weak |
| AFH | How many of the 79 Bluetooth channels the link hops on |

**Copy Diagnostics** also counts gaps where Windows skipped audio before BlueCaster received it. A dropout counted there is not the link's fault.

### Avoiding Wi-Fi channels {#avoid-wifi}

Bluetooth avoids busy channels automatically (AFH), but it learns about Wi-Fi only from errors. BlueCaster also tells the adapter which channels to avoid. Set this under **Avoid Wi-Fi channels** on **Adapters > Radio**, or with `--afh` in CLI mode:

| Setting | Channels avoided |
|:--------|:-----------------|
| Auto (default) | Only the 2.4 GHz Wi-Fi channel this PC is connected on, rechecked every 30 seconds. Nothing on 5 GHz or wired |
| Off | Nothing: the adapter's own AFH decides |
| Manual, e.g. `6,11` | These Wi-Fi channels (1 to 14) |

- For networks the PC only hears, Auto relies on the adapter's own AFH. Avoiding a neighbour's channel removes 22 MHz from the hopping, and can make the link worse. To avoid such a channel anyway, use Manual.
- On Linux, Auto needs NetworkManager, which most desktops use.
- At least 20 Bluetooth channels always stay in use.
- Whether avoiding channels helps depends on your environment. To measure it, use the [peer receiver test](advanced#receiver).

## Latency {#latency}

What you hear lags behind the PC by the sum of several delays. The largest part is in the audio device.

| Where | Delay |
|:------|:------|
| PC: audio engine | 10 ms period |
| PC: encoder | 10 ms rounds |
| PC: codec frames | AAC's frames are 21 ms, LDAC packets about 5 ms |
| PC: send queue | Stays nearly empty on a good link |
| Audio device | Buffers the stream to ride out radio gaps, more at the bit rates of LDAC and LHDC V5. The same with a phone |

### Reported delay and lip sync {#lip-sync}

- **Diagnostics > Stream** shows the delay a device reports as **Device delay (reported)**. A device without Delay Reporting shows a dash.
- Android and Windows' own Bluetooth delay video by that amount. With BlueCaster, apps play into a cable or another output device that doesn't know the headphones' delay. A video player therefore shows the picture ahead of the sound.
- In a video player, set the audio delay or audio offset to the reported delay, or try values until lip sync is right.
- Games cannot be fixed that way. A lower bit rate lets some devices buffer less: LDAC Medium or Low, aptX Adaptive LL, aptX LL.

### Delay that grows {#growing-delay}

Some headphones keep extra delay after a weak connection, until they reconnect.

- BlueCaster drops audio that could not reach the headphones within 100 ms. Late audio then causes a short dropout instead of a lasting delay.
- If a weak connection loses much of the audio, BlueCaster restarts the stream automatically once the connection recovers. The sound stops for a moment, then the headphones resume with their normal delay.
- The delay can also grow while the connection to the PC is good, for example when one earbud is far from the other. To remove that delay, press the shortcut set in **Settings > Shortcuts > Reset audio delay**.

### Send queue limit {#send-queue-limit}

Developer mode can change how long a packet may wait before it is dropped (see [Send Queue Limit](advanced#send-queue-limit)).

## Import Pairings from Windows {#import-pairings}

**Import pairings from Windows**, in the setup's device step, takes over the pairings Windows kept for an adapter before it was switched to WinUSB. Headphones paired with Windows through that adapter then connect to BlueCaster without pairing again.

- The button appears when Windows has paired a device through the adapter and BlueCaster has not saved that device.
- Windows asks for administrator permission, since only the system may read those keys.
- Imported headphones are saved under the names Windows knows, ready to connect. Their LE keys are imported too, for LE Audio.
- A device BlueCaster already has a key for keeps its own key.
- Devices Windows paired are usually not in pairing mode, so the scan does not show them. The import works without pairing mode.
- Pairings Windows made with another adapter, such as the PC's built-in Bluetooth, do not work, because a pairing belongs to the adapter.

The pairing keys and the services a device offers are under its **Services** tag (see [Services and Pairing Keys](advanced#shared-pairing)).

## LE Audio {#le-audio}

BlueCaster can also stream to LE Audio headphones and earbuds (LC3), with headset volume, media buttons, both earbuds of a pair and a low-latency mode for gaming headsets.

{: .warning }
LE Audio works on some adapters, such as those with a Realtek RTL8761C, Realtek RTL8922A or MediaTek MT7922 chip, but is not reliable on the MediaTek MT7925 yet (see [Verified Hardware](hardware#bluetooth-adapters)). Use classic Bluetooth audio for everyday listening.

What it needs:

- A USB Bluetooth adapter with **Bluetooth 5.2 or later that supports isochronous channels (ISO)**, with WinUSB. An adapter without ISO support shows "adapter does not support LE Audio (no ISO buffers)".
- Headphones or earbuds that support LE Audio. Some need LE Audio turned on in their own app first.
- vivo earbuds: BlueCaster turns on game mode once to look for LE Audio. If LE Audio doesn't show up, BlueCaster restores the earlier game mode setting.

How to use it:

1. Scan for devices on **Audio Devices**. LE Audio devices have an **LE Audio** tag, and a pair of earbuds is an **LE Audio set**: pick either earbud. Headphones that also support classic audio are listed once.
2. On **Codecs**, choose **LC3** (the default) or **LC3 LL**: shorter frames, for gaming headsets. Only sound devices and virtual devices can be captured.
3. **Input Source** also sends the earbuds' microphone to the PC.
4. On **Audio Devices**, **Swap L/R** swaps the channels. For earbuds, **One earbud** sets what one earbud plays while the other is in its case: both channels mixed (the default), the left or right channel, or its own side.

For headphones that also support classic audio, the device's header on **Codecs** sets how they connect:

- **Both** (the default): the first card decides whether the device connects over classic Bluetooth or LE Audio first. If that fails, BlueCaster tries the other one.
- **Classic** or **LE Audio**: the device connects only that way. Codecs shows only the cards for that connection.

With an adapter that does not support LE Audio, every device connects over classic Bluetooth. Once BlueCaster has detected this, devices connect over classic Bluetooth right away, without trying LE Audio first.

For the command line, see [LE Audio options](advanced#le-audio-cli).

## Updates {#updates}

BlueCaster checks GitHub Releases for new versions, at most once a day (**Settings > Updates > Check for Updates on Startup**). **Include Pre-releases in Update Checks** also offers beta releases.

- **Later** keeps the update in Settings until the next version comes out.
- **Update now** downloads the signed update. If an audio device is connected, BlueCaster waits until the device disconnects. BlueCaster then installs the new version and restarts automatically.
- A portable copy has **Open download page** instead.
- On Linux and macOS, BlueCaster tells you about new versions but cannot install them.

## Troubleshooting

For sound that drops out or stutters, a connection that fails, or a lower bit rate than expected, see **[Dropouts and Connection Problems](wireless)**.

### The Window Says the Core Is Not Running

| Message | Fix |
|:--|:--|
| "BlueCaster could not start" | The core is missing or could not be started. Reinstall BlueCaster, or extract the portable zip again |
| "Version mismatch" | The window and the core come from different versions. Install the latest release |

### Assigning or Restoring the Driver Fails

- "The administrator prompt was declined": click the button again and allow the prompt.
- "Changing the driver failed": see **Diagnostics > Log** for the details.
- "To return this adapter to Windows, remove the driver package from another program": the adapter was set up with Zadig, and Windows picked Zadig's driver again. Click **Remove driver package** on the adapter's card on **Adapters**.
- "The driver is back, but Windows can only use one Bluetooth adapter at a time": another Bluetooth adapter is in use in Windows. To use this one instead:
  1. Disable the other adapter in Device Manager.
  2. Unplug and replug this one.
- A device does not connect in Windows after the adapter is back on its driver: remove the device in Windows' settings and pair it again.

### The Bluetooth Adapter Does Not Respond {#adapter-no-answer}

If the adapter still does not answer after a second try, BlueCaster shows "The Bluetooth adapter is not responding".

1. Unplug the adapter and plug it back in.
2. Try again, or click **Restart Bluetooth**. You do not need to restart BlueCaster.

### Windows Cannot Read the Bluetooth Adapter {#adapter-hung}

If BlueCaster stops unexpectedly while the adapter is busy, the adapter's chip can hang. Device Manager then lists "Unknown USB Device (Device Descriptor Request Failed)", and BlueCaster shows "Windows cannot read the Bluetooth adapter". The chip recovers only when it loses power:

- A USB adapter: unplug it and plug it back in.
- A built-in adapter: hold **Shift** while choosing **Shut down**, then turn the PC back on. A restart keeps the chip powered.

### Pairing Problems After Updating

If you paired the headphones with an older BlueCaster build and they no longer connect:

1. Remove the BlueCaster pairing on the headphones (see the headphones' manual).
2. Pair again.

### Connection Timeouts {#connection-timeouts}

- If a connection attempt times out, try again. You do not need to restart BlueCaster.
- Make sure the headphones are powered on, in range, and not connected to another device.

#### Automatic retries {#connection-retries}

BlueCaster retries a failed connection up to 3 times. If the headphones no longer recognize the pairing, BlueCaster pairs again. The error then says what happened:

| Message | Meaning |
|:--|:--|
| The device did not respond | Off, out of range, or not connectable (a new device: pairing mode) |
| The connection dropped right away | Radio conditions: try again, or move the adapter / the device |
| The device ended the connection | The device does not accept a connection now: turning off, charging, or connected to another device |
| Authentication failed, also after pairing again | Put the device into pairing mode, or remove its pairing list entry, and try again |

#### The first connection {#first-connection}

The first connection needs pairing mode. If it still fails, the headphones may still be connected to a phone or another PC, possibly over LE Audio:

1. Disconnect the headphones there.
2. Turn LE Audio off in the headphones' app, if it has that option.
3. Put the headphones into pairing mode and connect again.

In the log, `signaling connection failed (0x66)` means the headphones kept the key of an earlier pairing, for example with Windows' Bluetooth. `(0x67)` means they are busy with another device.

#### Reconnecting {#reconnecting}

- BlueCaster reconnects a lost connection automatically, and after the PC wakes from sleep.
- If the headphones go out of range, BlueCaster keeps trying for about 9 minutes. After that, the headphones reconnect when they connect to the PC themselves.
- BlueCaster reconnects the headphones when you sign in to Windows if they were still connected at shutdown or restart. This doesn't happen after **Disconnect** or **Exit**.
- To connect the last used headphones every time BlueCaster starts, also after **Disconnect** or **Exit**, turn on **Audio Devices > Connect to the last used device at startup**.
- Saved headphones that you turn on while nothing is playing connect automatically. LE Audio headphones connect too, as soon as they ask the PC to connect. Headphones that are in use with a phone stay with the phone.
- Turn off **Audio Devices > Reconnect automatically** if you switch the headphones between the PC and a phone by turning them off and on. BlueCaster then releases the adapter after a lost connection. Reconnect with **Connect** on Home.
- To stop BlueCaster from connecting a device automatically, turn off **Connect automatically** for that device on **Audio Devices**. BlueCaster then connects the device only when you click **Connect**, not at startup, after sleep, after a lost connection or when you turn the device on. Your other devices still connect automatically.
