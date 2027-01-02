# Releasing BlueCaster

`build-release.ps1` builds everything for one architecture. Run it once per
architecture on the release machine, into the same output folder:

```powershell
pwsh installer/build-release.ps1 -Arch x64
pwsh installer/build-release.ps1 -Arch arm64   # needs the VS "MSVC v143 ARM64 build tools" (+ "C++ Clang Compiler" on x64)
```

Output (`target/dist`):

| File | What it is |
| --- | --- |
| `BlueCaster-<ver>-win64-setup.exe` / `-arm64-setup.exe` | Installer (Inno Setup, `installer/BlueCaster.iss`) |
| `BlueCaster-<ver>-win64-setup.exe.sig` / `-arm64-…` | Updater signature of the installer |
| `BlueCaster-<ver>-win64-portable.zip` / `-arm64-…` | Portable copy |
| `BlueCaster-<ver>-win64-symbols.zip` / `-arm64-…` | `.pdb` files, to read the crash reports' minidumps |
| `latest.json` | Updater manifest of this release (both architectures) |

Attach all of them to the GitHub release `v<ver>` (`gh release create v<ver> ... --prerelease` for a
pre-release). The version comes from `version` in `Cargo.toml` (`[workspace.package]`), and
the tag must be `v` + that version. After changing the version, run
`cargo update --workspace --offline`, because the release script and CI build with `--locked`.

Prerequisites:

- Rust via rustup. The first build installs the Rust version and the x64 and ARM64 targets set in `rust-toolchain.toml`.
- The submodules (`git submodule update --init --recursive`).
- cargo-about (`cargo install cargo-about`).
- Inno Setup 7.1.0 (`winget install JRSoftware.InnoSetup.7 --version 7.1.0`). The script looks
  for Inno Setup in its default folders, on PATH and in `$env:ISCC`.

Build from a clean checkout of the release commit. `licenses\README.txt` in the package names the
commit and notes any local changes.

### Building on GitHub Actions

The `release` workflow (`.github/workflows/release.yml`) builds the same files on GitHub, except
the `.sig` files and `latest.json`. The updater's private key stays on the release machine.

```mermaid
flowchart LR
    subgraph gha["GitHub Actions"]
        prog["Step Programs"] --> sign["Code signing<br>(optional)"] --> pack["Step Package"]
    end
    subgraph rel["Release machine"]
        upd["Step Updater:<br>.sig files, latest.json"]
    end
    pack -->|"gh run download"| upd --> gh["GitHub release"]
```

1. In **Actions > release > Run workflow**, pick the release branch. Each architecture runs
   `build-release.ps1 -Step Programs`, then `-Step Package`. A code signing service fits between
   the two (see [Code signing](#code-signing-authenticode)).
2. Download the files into an empty folder:

   ```powershell
   gh run download <run id> --dir target/dist-v<ver>
   Move-Item target/dist-v<ver>/release-*/* target/dist-v<ver>
   ```

3. Sign the installers for the updater and write `latest.json`, with the keys set as in
   [Updater signing keys](#updater-signing-keys):

   ```powershell
   pwsh installer/build-release.ps1 -Arch x64 -Step Updater -OutDir target/dist-v<ver> -NotesFile <notes>
   pwsh installer/build-release.ps1 -Arch arm64 -Step Updater -OutDir target/dist-v<ver> -NotesFile <notes>
   ```

   Before signing, the Updater step checks that `bluecaster.exe` in the portable zip carries the
   public key. The workflow takes that key from the repository variable
   `BLUECASTER_UPDATER_PUBKEY` (the `.pub` file's content). Without the variable, the build's
   in-app update stays off, and the Updater step stops.

The workflow also runs every night to find packaging problems before a release. Do not release
the files from these nightly runs. GitHub deletes them after 3 days.

### Installer test

After each build, the `release` workflow runs `installer/test-installer.ps1` on a fresh x64 and a
fresh ARM64 machine. The script checks these steps without showing any Setup pages:

1. **New installation**: the files match the portable zip, and the Apps entry, the shortcuts and the
   language are correct.
2. **In-app update while the core runs**: the core exits, the files are replaced, the settings are kept,
   and the window opens and connects to a new core.
3. **Uninstall while BlueCaster runs**: everything is removed except the settings.
4. **Uninstall with the keyboard and mouse service**: the service and its folder are removed.

The script does not test the uninstall page and its options, updates from A2DP Windows Bridge, or
the BlueCaster driver. Test those by hand.

Run the script only on a virtual machine that you can discard. The script stops if it finds
BlueCaster or its settings on the machine.

### Alphas

An alpha (for example a chip loader that wants testers soon) is a version with an `alpha`
identifier: `3.0.0-beta.2.alpha.1` between 3.0.0-beta.2 and beta.3, `3.0.1-alpha.1` after 3.0.0.
Publish it with `--prerelease --latest=false`; build and check it as any release (signed, Defender,
VirusTotal). Who is offered it:

| Copy | Offered |
| --- | --- |
| A release (2.0.1, 3.0.0, …): `/releases/latest` | Never |
| With the alpha channel (developer mode + **Include Alphas in Update Checks**) | Yes |
| With it, beta channel only | No: the beta channel skips alphas |
| 3.0.0-beta.2 and older on the beta channel (no alpha channel yet) | Yes, when it is the highest version |

The beta channel reads the newest 100 releases (3.0.0-beta.2 and older: 20). Delete old alphas
(`gh release delete <tag> --cleanup-tag`) before they push the betas out of the newest 20, or old
beta copies stop finding the next beta.

## macOS

`packaging/macos/build-bundle.sh` assembles `BlueCaster.app` and packs it into
`target/dist/BlueCaster-<ver>-macos-<arch>.dmg`. The script runs only on a Mac. It needs Xcode's
command line tools, Rust, the submodules and cargo-about.

```bash
export MACOSX_DEPLOYMENT_TARGET=14.6
cargo build --release --locked -p bluecaster-core-exe -p bluecaster-ui
sh packaging/macos/build-bundle.sh
```

To build one app for both Apple silicon and Intel, build for both targets and pass both folders:

```bash
rustup target add aarch64-apple-darwin x86_64-apple-darwin
for t in aarch64-apple-darwin x86_64-apple-darwin; do
  cargo build --release --locked --target $t -p bluecaster-core-exe -p bluecaster-ui
done
sh packaging/macos/build-bundle.sh --bin-dir target/aarch64-apple-darwin/release --bin-dir target/x86_64-apple-darwin/release
```

The `macos` workflow (**Actions > macos > Run workflow**) also builds a `.dmg` for each
architecture and attaches them to the run as `BlueCaster-macos-arm64` and `BlueCaster-macos-x64`.

- **macOS version**: the app requires macOS 14.6, the first version that lets BlueCaster capture the
  Mac's sound. `LSMinimumSystemVersion` in `packaging/macos/Info.plist.in` sets this. Use the same
  number for `MACOSX_DEPLOYMENT_TARGET`.
- **Version numbers**: macOS accepts only numbers. Version `3.2.0-beta.1.alpha.2` appears as `3.2.0`
  with the build number `30200.1.2` (release, beta, alpha). A stable release uses `999` as its beta
  number, so newer versions always have a higher build number. The `.dmg` name has the full version.
- **Updates**: in-app updates work only on Windows. Mac users download the new `.dmg`.

### What the ad-hoc signature means for users

By default, the script signs the app without an Apple certificate (an ad-hoc signature).

- **First start**: macOS blocks a downloaded copy. The user opens the app once and closes the
  message, then goes to **System Settings > Privacy & Security** and clicks **Open Anyway**. On
  macOS 14, the user can also Control-click the app and choose **Open**.
- **After an update**: macOS treats each build as a different app. macOS asks again whether BlueCaster
  may use its Keychain key for pairing data; **Always Allow** lasts until the next update. macOS may
  also ask again for permission to record system audio and use the microphone.

### Signing with a Developer ID

A Developer ID certificate (paid Apple Developer Program) and Apple's notarization remove both
problems. The app opens after the usual "downloaded from the Internet" question, and permissions
carry over to new versions. These steps have not been tested with BlueCaster yet:

```bash
xcrun notarytool store-credentials <profile>   # once: saves the notarization login
sh packaging/macos/build-bundle.sh --identity "Developer ID Application: <name> (<team ID>)" --notary-profile <profile>
```

`--notary-profile` signs the `.dmg`, sends it to Apple, waits for the result and attaches the
notarization ticket. If Apple refuses the app, the script stops and shows the command that prints the
reasons. The login stays in the keychain, so the script never sees the password.

With `--identity`, the script turns on the hardened runtime, which notarization requires, and adds
`packaging/macos/entitlements.plist`. That file allows audio input. USB access needs no entitlement
because the app does not run in Apple's App Sandbox.

## Updater signing keys

The installer is signed with the updater's minisign key pair. The app has the public key built
in and installs only updates signed with the private key. The version is part of what is
signed, and the app rejects a signature made for a version other than the one in the manifest.
**The keys are not in the repository.**

`tools/sign-update` signs the installer. It writes the same files as `tauri signer sign
--app-version <ver>` did: the same key format, the same signature and the same `.sig` file. So
the existing key keeps working, and copies that still have the Tauri window (3.0.4 and earlier)
accept the new installers. The tool reads the same environment variables as the Tauri CLI.

On the release machine:

1. Use the existing key pair, `%USERPROFILE%\.tauri\a2dpwb-updater.key` and its `.pub` file.
   The pair was created with `tauri signer generate` before the rename and keeps its old file name.
   BlueCaster is signed with the same key, so that A2DP Windows Bridge 2.0.x updates itself to
   BlueCaster. Keep a backup of the `.key` file and its password offline. Without them,
   installed copies can no longer be updated. A new key means everyone must reinstall manually.
2. Before each build, in the same PowerShell:

   ```powershell
   $env:TAURI_SIGNING_PRIVATE_KEY = "$env:USERPROFILE\.tauri\a2dpwb-updater.key"   # path or content
   $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = '<password>'
   $env:BLUECASTER_UPDATER_PUBKEY = "$env:USERPROFILE\.tauri\a2dpwb-updater.key.pub"  # path or content
   ```

   `TAURI_SIGNING_PRIVATE_KEY_PATH` also works in place of `TAURI_SIGNING_PRIVATE_KEY`. Without
   a password variable, the tool asks for the password in the console.

`build-release.ps1` passes the public key to the build in `BLUECASTER_UPDATER_PUBKEY`, which
`crates/app/ui-host/build.rs` builds into `bluecaster.exe`. After signing, the script checks
the signature with that public key, the same check the app runs before it installs an update. If the
private key does not match the public key, the build stops.

Without `TAURI_SIGNING_PRIVATE_KEY` the build still works. It writes no `.sig` and no
`latest.json`, and the built app has in-app updates turned off. The script then removes `BLUECASTER_UPDATER_PUBKEY`
from the build's environment, so that a key left in the shell cannot turn on updates in an
unsigned build.

To sign or verify a file by hand, run these from the repository root:

```powershell
cargo run -p sign-update -- sign --app-version 3.0.5 target\dist\BlueCaster-3.0.5-win64-setup.exe
cargo run -p sign-update -- verify --app-version 3.0.5 target\dist\BlueCaster-3.0.5-win64-setup.exe
```

`verify` takes the public key from `BLUECASTER_UPDATER_PUBKEY`, or from `--pubkey <path or
content>`.

A new key pair is only needed if the old one is lost. To make one:

```powershell
$env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = '<new password>'
cargo run -p sign-update -- generate --write-keys "$env:USERPROFILE\.tauri\bluecaster-updater.key"
```

This writes the `.key` file and its `.pub` file in the same format as `tauri signer generate`.
Without the password variable, the tool asks for the password.

## Code signing (Authenticode)

Signed releases let the keyboard and mouse service check its files. The service is an add-on:
the set-up tool (`bluecaster-core.exe --service-setup`, see
[docs/hid-host-dev.md](../docs/hid-host-dev.md)) copies its programs to
`Program Files\BlueCaster Service`. A signed set-up tool copies a file only if the file carries a
valid signature from the same certificate (the same SHA-256 thumbprint). The session agent checks
the window it starts the same way. An unsigned tool copies without checking. A release therefore
needs:

- **One certificate for every program, with a time stamp**: `bluecaster.exe`,
  `bluecaster-core.exe` and `bluecaster-driver.exe`. Without a time stamp, the signatures stop
  being valid when the certificate expires, and the set-up tool then refuses the files.
- **The certificate chains to a root that Windows trusts.** A self-signed certificate fails
  on every PC that does not trust it.
- **One build for all files.** The service's copy and the app must have the same version
  (`version` in `Cargo.toml`, written into each program's version resource). If the versions
  differ, the window reports that the service needs an update.
- **The uninstall entry names the folder.** The agent finds the user's `bluecaster.exe`
  through Setup's `InstallLocation` value. Inno Setup writes that value, so keep the AppId
  unchanged.

The set-up tool copies these files from the per-user folder:

| File | Role in the service folder |
| --- | --- |
| `bluecaster-core.exe` | The service, the session agent, the input helper and the elevated helper |
| `bluecaster-driver.exe` | The driver helper: assigns an adapter to WinUSB or the BlueCaster driver, restores, repairs and updates its driver, and uninstalls VB-Audio's cables |
| `licenses\` | The licence files; data, so compared but not signed |
| `driver\` | BlueCaster driver's package, if the release has one; compared here, and Windows checks its signature when it installs the driver |

`bluecaster.exe` (the window) stays in the per-user folder only. The list is
`SERVICE_PROGRAMS` and `SERVICE_DIRS` in `app/src/core/src/service_setup.rs`; a new program the
service runs must be added there and signed here.

To sign, set these before running `build-release.ps1`:

```powershell
$env:BLUECASTER_SIGN_THUMBPRINT = '<SHA-1 thumbprint of the certificate in Cert:\CurrentUser\My>'
$env:BLUECASTER_SIGN_TIMESTAMP_URL = '<RFC 3161 time-stamp server of the certificate authority>'
```

The script signs the three programs with `signtool` (Windows SDK, or `$env:SIGNTOOL`) before it
builds the zip and the installer. It then checks that each program is valid, signed by that
certificate and time-stamped. Without `BLUECASTER_SIGN_THUMBPRINT` it warns and builds unsigned
programs, as all releases up to 3.2.0-beta.1.alpha.1 were. The installer itself and its uninstaller stay unsigned.

### Release check for the add-on

Before publishing, run these checks on a test PC or virtual machine with a spare adapter, a USB
keyboard and a USB mouse. The detailed steps are in [docs/hid-host-dev.md](../docs/hid-host-dev.md),
"Test plan".

- [ ] **Signatures**: in the zip, the three programs show the same signer under **Properties >
      Digital Signatures**, with a time stamp.
- [ ] **Add**: install the previous release, add the service (developer mode, **Tools >
      Peripherals > Bluetooth keyboards and mice > Add**). One UAC prompt; `sc qc BlueCaster` names
      `Program Files\BlueCaster Service\bluecaster-core.exe`.
- [ ] **Update from the previous version**: run the new setup. It asks for no administrator
      rights, the service keeps running, and the window says that the service needs an update.
      Click **Update**: one UAC prompt, then playback works. The service folder's core has the
      new version.
- [ ] **Remove**: click **Remove** in the app. One UAC prompt; the service and its folder are
      gone, and the app plays through its own core again.
- [ ] **Uninstall with the service**: add the service again, then uninstall. **No** in the UAC prompt
      stops the uninstall with nothing removed; **Yes** removes the service, its folder and the
      app.

## BlueCaster driver (signed package)

No release ships BlueCaster's own USB driver yet. Windows loads a kernel driver only when Microsoft
signed the package (see [docs/driver-method-dev.md](../docs/driver-method-dev.md), "Once driver
signing is available"). Once a signed package exists, pass its folder to the build. Each
architecture needs its own package:

```powershell
pwsh installer/build-release.ps1 -Arch x64 -DriverPackageDir <folder with bluecasterusb.inf, .sys and .cat>
```

The script checks the package before it builds anything (`installer/driver-package.ps1`) and stops if
a check fails:

- The `.inf`, `.sys` and `.cat` are all there, and the `.sys` is built for `-Arch`.
- The INF names this catalog, has a `DriverVer` and lists models for the architecture.
- The catalog has a valid signature with a time stamp from **Microsoft Windows Hardware Compatibility
  Publisher**. The script refuses a test certificate and the certificate used for the submission.
- `signtool verify /kp` (Windows' kernel-mode policy) accepts the `.sys` and the `.inf` against the
  catalog, so neither file changed after signing. `signtool` comes with the Windows SDK.

The three files then go into the `driver` folder beside `bluecaster-driver.exe`, in the installer and
the portable zip. `licenses\third-party\driver-rust-crates.txt` lists the driver's Rust crates.
Without `-DriverPackageDir`, the release has no `driver` folder, and the app reports that the driver
package is missing.

- `-DriverPackageDir` belongs to the Package step, so it works with `-Step All` and `-Step Package`.
  The `release` workflow does not pass it yet. Build a release with the driver on the release machine.
- After one release has shipped the driver, ship it in every later release too. Setup and the service
  update do not delete the folder of an earlier version.
- Use the same signed package for every release until the driver changes. Adapters on the BlueCaster driver
  are offered an update when `DriverVer` is newer, and a rebuild alone can change it (see "Building" in
  [drivers/bluecaster-usb/README.md](../drivers/bluecaster-usb/README.md#building)).
- The checks do not look for a revoked certificate and do not load the driver.
- `pwsh installer/test-driver-package.ps1` tests the checks. It uses a driver from the PC's driver
  store that carries the same Microsoft signature.

### Audio cable driver (checked only)

No release ships the driver of BlueCaster's own virtual audio cable. The cable is a feature of
developer mode, and Setup does not install, update or remove it. `-AudioDriverPackageDir` checks a
signed package without adding it to the release:

```powershell
pwsh installer/build-release.ps1 -Arch x64 -AudioDriverPackageDir <folder with bluecasteraudio.inf, .sys and .cat>
```

- The checks are the same as for the USB driver. The INF must also be for the hardware ID
  `ROOT\BlueCasterAudio`, which every existing cable has.
- An installer that ships this driver must update it in place. Removing and adding the cables gives
  them new stable endpoint IDs, and profiles then lose their cables.
- `test-driver-package.ps1` tests the checks with the driver's real INF. `test-installer.ps1` checks
  that Setup does not include the driver.

## How updates find a release

```mermaid
sequenceDiagram
    participant G as GitHub
    participant C as Core
    participant W as Window
    participant S as Setup
    C->>G: Check for a release, once a day
    C->>W: Release and manifest URL
    Note over W: The user clicks "Update now"
    W->>G: Download the manifest and the installer
    W->>W: Check the signature
    W->>C: app.quit_for_update
    W->>S: Start, then exit
    S->>W: Start again
    W->>C: Start
```

- The resident core checks GitHub once a day (`crates/app/core/src/update.rs`): the latest release,
  or with "include pre-releases" the highest version of the last 100 releases. It reports the
  release with its manifest URL, `https://github.com/SeiyaFunaokaJP/BlueCaster/releases/download/<tag>/latest.json`.
- Every release carries its own `latest.json`, so a pre-release's manifest is separate from the
  stable one's and only reaches the pre-release channel. `x64` and `ARM64` are two platforms of the
  same manifest (`windows-x86_64`, `windows-aarch64`), which is why both builds write into the same
  output folder.
- "Update now" (Settings) in an installed copy downloads the installer from the manifest
  (`crates/app/ui-host/src/update.rs`) and checks its signature. While something streams, the
  window waits. Then it asks the core to exit (`app.quit_for_update`, refused while streaming), runs the
  installer with `/UPDATE /SILENT /NORESTART` (progress only) and exits. The installer starts
  the window again, which starts the core.
- Copies with the Tauri window (3.0.4 and earlier) do the same through tauri-plugin-updater. It
  reads the same manifest, runs the same signature check and starts the installer with the
  same arguments. The window of 2.0.2-beta.5 and earlier passes NSIS's `/P /UPDATE /R /ARGS`.
  With `/P`, the installer skips its pages and shows only a progress bar, like NSIS's passive
  mode, so those copies update as before.
- The portable copy (no `unins000.exe` next to `bluecaster.exe`) and builds without a key only
  open the release page.

## What the installer does (`BlueCaster.iss`)

Up to 2.0.x the app was A2DP Windows Bridge (A2DPWB). BlueCaster 3.0.0 has a new name, a new
Inno Setup AppId (`{C7A109ED-…}`), a new folder and a new Apps entry; the setup uninstalls the
earlier versions first, and the app takes their settings over at its first start.

- Installs for the current user (no administrator rights), in 12 languages, into
  `%LOCALAPPDATA%\BlueCaster`. Every run writes a log, `%TEMP%\Setup Log <date> #<n>.txt`.
  Up to 3.0.4 the setup also installed the WebView2 Runtime where it was missing. The window no
  longer needs it.
- A new installation asks for the language (preselected from the one chosen for 2.0.x, else from
  the Windows display language); an update uses the one chosen before, and so do `/SILENT`,
  `/VERYSILENT`, `/P` and `/LANG=`. Setup writes it to `HKCU\Software\BlueCaster`, value
  `SetupLanguage`, which the core uses while its settings have no language yet. A silent update
  from 2.0.x (its in-app update) keeps 2.0.x's choice there; 2.0.x's `HKCU\Software\A2DPWB` goes.
- Tasks: a Start menu shortcut and a desktop icon, both checked; an update keeps the previous
  choice (from 2.0.x too).
- Closes a running core with `bluecaster-core.exe --quit` (stream stopped, adapter released),
  ends what still runs from the folder (Restart Manager) and starts the core again afterwards.
  It waits for the core and the window of BlueCaster (`Local\BlueCaster_Core`,
  `io.github.seiyafunaokajp.bluecaster-sim`) and of 2.0.x (`Local\A2DPWB_v2_Core`,
  `io.github.seiyafunaokajp.a2dpwb-sim`).
- Uninstalls A2DP Windows Bridge 2.0.2-beta.6 – 2.0.x (this setup before 3.0.0, AppId
  `{DE4C0AE2-…}`, in `%LOCALAPPDATA%\A2DP Windows Bridge`): asks its core to exit
  (`a2dpwb-core.exe --quit` in its folder), then runs its uninstaller with
  `/SILENT /NORESTART /SUPPRESSMSGBOXES`. In silent mode that uninstaller shows no page and
  chooses nothing: the adapters stay on WinUSB and `%APPDATA%\A2DPWB` stays, for the app to take
  over. Its folder is not reused. If it cannot be uninstalled, the setup says so and installs
  anyway (Settings > Apps can remove it later).
- Asks a running v1 to exit (its mutex `A2DPWB_SingleInstance`) and uninstalls v1 (Inno Setup,
  AppId `{4D8EA889-…}`, for the user or for all users). `%APPDATA%\A2DPWB` stays; the app takes
  it over at its first start (v1's settings: copied to `backup-v1\`, `schema_version` added to
  `settings.json`, `crates/app/core/src/migrate.rs`).
- Uninstalls an installation of 2.0.0 – 2.0.2-beta.5 (Tauri's NSIS installer, registered as
  `HKCU\…\Uninstall\A2DP Windows Bridge`) before installing the files: it runs that
  installation's `uninstall.exe /S /UPDATE`, which removes its files and registration, and then
  deletes what is left of its registry keys. In update mode the NSIS uninstaller keeps the
  adapters on WinUSB, the settings, the shortcuts and the Run value. An installation that fails
  or is cancelled after this leaves nothing installed; running the setup again installs it. The
  core or, after an update, `bluecaster.exe` is started at the end of the installation
  (`CurStepChanged`), not from `[Run]`.
- Deletes the shortcuts of 2.0.x (`A2DP Windows Bridge.lnk` in the Start menu and on the desktop,
  the Start menu folder `A2DP Windows Bridge`); BlueCaster's are made where they were.
- Points "start with Windows" (HKCU Run, value `BlueCaster`) at `bluecaster-core.exe --background` when
  it was on: when `BlueCaster` was set, when 2.0.x's value `A2DPWB` started a core of an
  installation replaced here (then `A2DPWB` is deleted), or when `A2DPWB` started v1 (v1's
  uninstaller deletes it). An `A2DPWB` value that starts anything else stays. The uninstaller
  removes `BlueCaster` when it points at that installation.
- The uninstall wizard has a page with these choices:
  - **Restore the original Bluetooth driver** (on when there are records): the core
    keeps one record per adapter it put on WinUSB or the BlueCaster driver in `%APPDATA%\BlueCaster\adapters\driver\` (the
    `assign` result, deleted by **Restore driver**; before 3.0.0 `driver\` in the settings folder,
    which the uninstaller still reads when it has the records); the uninstaller runs
    `bluecaster-driver.exe restore --records <folder>` elevated: one UAC prompt for all adapters, and
    the records of the adapters given back are deleted. An unplugged adapter keeps its record and
    the uninstaller points to Device Manager. An adapter that already had WinUSB (Zadig) when
    BlueCaster was asked to assign it is left alone.
  - Without records, the same choice is shown **off** when Bluetooth adapters are on WinUSB
    or the BlueCaster driver anyway (Zadig, v1, by hand): `bluecaster-driver.exe unrecorded --records <folder>` lists them
    without a UAC prompt (exit code 0 when there is one; a Bluetooth class ID or an HCI interface
    read through WinUSB, not any WinUSB device). Chosen, the uninstaller adds `--unrecorded` and
    Windows chooses their driver. Off by default: an adapter may be on WinUSB for another program.
  - With the service installed, the records of adapters assigned while it ran are in
    `%ProgramData%\BlueCaster\adapters\driver`, which the uninstaller cannot read. The choice then has
    its own text, and is off unless the user's own folder has records too. When the
    user chooses it, removing the service also restores those adapters from their records
    (`--restore-adapters`), under the same UAC prompt. A second prompt appears only if other adapters
    still need restoring. Restoring from the records needs the installation's copy of the core.
    Without that copy, Windows chooses the drivers.
  - **Delete user data**: `%APPDATA%\BlueCaster` (settings, codecs, pairings, firmware; not a folder
    that `BLUECASTER_CONFIG_DIR` names), and what 2.0.x may have left (`%APPDATA%\A2DPWB`,
    `%LOCALAPPDATA%\io.github.seiyafunaokajp.a2dpwb`). It also deletes
    `%LOCALAPPDATA%\io.github.seiyafunaokajp.bluecaster`, where the WebView2 window of 3.0.4 and
    earlier kept its data. The current window keeps nothing there and removes that data itself
    when it starts. The uninstaller still deletes the folder in case BlueCaster is uninstalled before
    that first start.
  - **Remove VB-CABLE** / **Remove Hi-Fi Cable** (issue #86): shown only when installed, **off** by
    default (other apps may use them). They run after the core has closed, each with its own UAC
    prompt, through VB-Audio's own setup without its window:
    - VB-CABLE: the setup its Uninstall entry names (`HKLM\…\Uninstall\VB:VBCABLE
      {87459874-1236-4469}`, normally `C:\Program Files\VB\CABLE\VBCABLE_Setup_x64.exe`) with
      `-u -h` (the counterpart of `-i -h`, which the app installs it with). Removed = that entry
      has gone.
    - Hi-Fi Cable (installed when `%WINDIR%\System32\drivers\vbaudio_hfvaio*.sys` exists): the
      setup of the package it came in (ASIO Bridge's Uninstall entry, 32-bit view:
      `HiFiCableAsioBridgeSetup.exe`) with `-r -h -u`, which removes the cable, ASIO Bridge and
      their Apps entries, as uninstalling "ASIO Bridge and Hi-Fi Cable" in Windows does. Without
      that entry, the cable's own setup (`VB:VBHIFI` entry, else
      `C:\Program Files\VB\CABLEHiFi\VBCABLE_Setup_x64.exe`) with `-h -u -H`, the arguments ASIO
      Bridge's setup removes it with. Removed = the driver file has gone. The cable's own setup
      leaves its Apps entry (`VB:VBHIFI`), which then only opens the setup again: the helper
      deletes it once the driver file has gone.

    When one is still there afterwards, the uninstaller says so (close the apps using it, remove it
    in Settings > Apps, restart). After a removal it offers to restart Windows, as VB-Audio's setup
    asks. Neither has been run on a machine yet: the flags come from VB-Audio's setups, not their
    documentation.

  - **Remove the BlueCaster service**: shown only while the keyboard and mouse service is
    installed. The uninstaller reads `HKLM\SYSTEM\CurrentControlSet\Services\BlueCaster` without
    elevation to find out. The choice is on by default and first in the list. The removal runs
    first, before the core closes and before the driver and cable steps. The uninstaller runs
    `bluecaster-core.exe --service-setup remove` elevated, with one UAC prompt. It uses the
    installation's copy of the core, or the service folder's copy when the installation's copy is
    missing. That copy removes the service but cannot delete its own folder, so the uninstall
    goes on whenever the service is gone. With **Delete user data** checked, the uninstaller adds `--remove-data`, and the
    data line also names `%ProgramData%\BlueCaster`. If the user declines the prompt or the
    removal fails, the uninstall stops with a message before removing anything. A service without
    its app would keep the adapter and keep running as SYSTEM. A silent uninstall cannot show a
    prompt, so it removes the service only when it already runs elevated, and stops otherwise.
    Once the service is gone, the window closes on the service's Bye, and the uninstaller ends any
    window still running from the installation folder.

  Setup itself never elevates and never touches the service. The service runs its own copy from
  `Program Files\BlueCaster Service`. `--quit` reaches only the user's own pipe. Restart Manager
  closes only what uses the installation's files, which here means the window. After an update
  the service is older than the app, and the app asks the user to update the service.

  Silent mode (`/SILENT`, `/VERYSILENT`) shows no page: the adapters stay on WinUSB, and the data
  and the cables stay. Updates do not run the uninstaller. The download cache `%TEMP%\A2DPWB_cache` always
  stays.
- `/KEEPV1` on the command line leaves v1, a running v1 and the Run value alone. Only for testing
  v2 beside an installed v1 (both use the same settings folder). The core still replaces v1 when it
  starts, as in a normal install: it asks a running v1 to exit and takes over v1's Run value.
  For example, a throwaway install:
  `BlueCaster-<ver>-win64-setup.exe /VERYSILENT /NOICONS /KEEPV1 /DIR=C:\temp\bluecaster-test`.
  Remove it with its `unins000.exe /VERYSILENT`.
- Kept only for the step from A2DP Windows Bridge (2.0.x, its NSIS installer, v1): the old AppId,
  the old Run value, mutexes and registry keys, the old shortcuts and data folders (the `Old*`,
  `Nsis*` and `V1*` names in `[Code]`, the `A2DP Windows Bridge` entries of `[InstallDelete]`).
  They can go 6 to 12 months after 3.0.0, once nobody updates from 2.0.x any more.

## Portable copy

`BlueCaster-<ver>/` in the zip (the same files as the installed copy):

```
bluecaster.exe  bluecaster-core.exe  bluecaster-driver.exe
licenses\
  README.txt     what is where; the source (commit, submodules) and the LGPL written offer
  bluecaster\    LICENSE  LICENSE-APACHE  LICENSE-MIT
  third-party\   THIRD_PARTY_LICENSES.md, each component's licence, rust-crates.txt (cargo-about)
```

The About page opens `licenses\` next to the program. The portable copy uses the same settings
folder as the installed copy. The portable copy's update check only opens the release page.

## First release with the GPUI window: update test

The GPUI window first shipped in 3.0.5-beta.1 (2026-11-26). No result of this test is recorded.
Copies of 3.0.4 and earlier can still update to a current release, so the procedure stays here.

3.0.4 and earlier have the Tauri window. They check a new installer with tauri-plugin-updater
2.14, which runs the same signature check as the new window (`verify_signature` in
`crates/app/ui-host/src/update.rs` follows the plugin's). The tests of `tools/sign-update`
check its signatures against that code. To test the update from 3.0.4 on a
real installation, follow these steps (as in step 6 of the 3.0.0 runbook below):

1. Create a release under a tag that is not a version, for example `upgrade-test-<ver>`, with
   `--prerelease --latest=false`. Upload the setups, the `.sig` files and a copy of `latest.json`
   whose URLs point at that tag.
2. On a PC with 3.0.4 installed, exit BlueCaster (tray icon > Exit). Start the installed
   `bluecaster.exe` with `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222`.
3. In the page, run
   `window.__TAURI_INTERNALS__.invoke('update_install', {manifestUrl: '<that latest.json URL>'})`.
4. Check: the setup runs with its progress only, the new window opens and starts the core, the
   settings and the adapter are kept, and Settings > Apps shows the new version.
   `%LOCALAPPDATA%\io.github.seiyafunaokajp.bluecaster\EBWebView` is gone after the first start.
5. Repeat on arm64, then delete that release and its tag.

## Development: a second core

`BLUECASTER_INSTANCE=<name>` gives a core its own pipe and instance mutex, so it runs beside the
installed one, e.g. for measurements; set `BLUECASTER_CONFIG_DIR` to a test folder as well, or it
uses the real settings folder.

```powershell
$env:BLUECASTER_CONFIG_DIR = "$env:TEMP\bluecaster-test"; $env:BLUECASTER_INSTANCE = 'test'
target\release\bluecaster-core.exe --background
target\release\bluecaster-core.exe --quit
```

## 3.0.0, the rename release: runbook

Done, and kept as a record: 3.0.0-beta.1 came out on 2026-11-07, and the stable release followed as
3.0.1 on 2026-11-17. There is no stable 3.0.0. The paths and versions below date from
that time.

What the old app does with a v3 release (read from 2.0.x's `update.rs` and the Tauri updater):

- A 2.0.2-beta.x copy has "include pre-releases" on by default. It takes the highest version of
  the last 20 releases, drafts skipped, tags that are not a version (`le-audio-preview`) skipped.
  Any published `v3.0.0*` is offered to it at once, pre-release or not.
- A 2.0.1 copy (the only stable 2.x release, "Latest") reads `/releases/latest`, which never
  returns a pre-release. It sees 3.0.0 only once the release is marked Latest.
- The redirects after the repository rename are followed (ureq and reqwest both follow 301s), and
  the manifest URL is checked against the old prefix, which the redirect keeps. **Never create a
  repository under the old name**: the redirects die and 2.0.x cannot update any more.
- `latest.json` is read by platform key (`windows-x86_64`, `windows-aarch64`; 2.0.1 tries
  `windows-x86_64-nsis` first and falls back). The signature covers the file and the version
  (`--app-version`), with the unchanged key. The setup is started with `/UPDATE /SILENT /NORESTART`
  (2.0.1 and older betas: `/P /UPDATE /R /ARGS`), which `BlueCaster.iss` handles.
- There is no manifest URL override in 2.0.x, so an in-app test needs the trick in step 6.

Steps, in order:

1. **Bump**: `version = "3.0.0"` in `Cargo.toml` and `app/src/ui/package.json`, then
   `cargo update --workspace --offline` (the release script and CI build `--locked`). PR, CI green.
2. **Setups by hand**, on test machines or VMs, each followed by the checks below: the v3 setup
   over 2.0.2-beta.18 (Inno), over 2.0.1 (NSIS), over v1.1.1, and over 2.0.x while it streams.
   Checks: `%APPDATA%\BlueCaster` has `pairing\`, `devices\`, `profiles.json`, `firmware\` and
   `backup\v2\`; `%APPDATA%\A2DPWB` is gone; the Run value is `BlueCaster` (and still disabled in
   Task Manager if it was); the old entry in Apps is gone; the adapter is still on WinUSB;
   uninstalling leaves no Run value, shortcuts or Uninstall entry.
3. **Rename the repository** (Settings → Rename → `BlueCaster`) and, the same minute, merge the PR
   that brings `docs/_config.yml` (`baseurl: /BlueCaster`) and `.github/` to `main`: Pages and the
   issue forms are served from `main`, and the old Pages URLs are not redirected (the links in
   2.0.x and in old release notes break; a user site `SeiyaFunaokaJP.github.io` with redirect
   stubs under `A2DP-Windows-Bridge/` is the only way to catch them, optional). Verify:
   `curl -sI https://api.github.com/repos/SeiyaFunaokaJP/A2DP-Windows-Bridge/releases/latest` → 301,
   `curl -sIL https://github.com/SeiyaFunaokaJP/A2DP-Windows-Bridge/releases/download/v2.0.2-beta.18/latest.json` → 200,
   and that `https://seiyafunaokajp.github.io/BlueCaster/` renders with its CSS. Then
   `git remote set-url origin https://github.com/SeiyaFunaokaJP/BlueCaster.git` in every checkout.
4. **Build** x64, then arm64 into the same `-OutDir`, with `TAURI_SIGNING_PRIVATE_KEY`,
   `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` and `BLUECASTER_UPDATER_PUBKEY` set. `latest.json` must
   list both platforms and version 3.0.0; `licenses\README.txt` in the zip must name the commit
   without "local changes".
5. **Defender and VirusTotal** on both setups and both portable zips; silent install, wait 80 s,
   `Get-MpThreatDetection`.
6. **In-app upgrade test that reaches nobody**: create a release under a tag that is not a version,
   e.g. `upgrade-test-3.0.0`, with `--prerelease --latest=false` (both update checks skip such
   tags, and a pre-release never becomes `/releases/latest`); upload the setups, `.sig` files and
   a copy of `latest.json` whose URLs point at that tag (the signature covers the file and the
   version only). On a PC with 2.0.2-beta.18, start `a2dpwb.exe` with
   `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222` and run
   `window.__TAURI_INTERNALS__.invoke('update_install', {manifestUrl: '<that latest.json URL>'})`
   in the page (the manifest prefix check passes through the redirect). Repeat on a 2.0.1 VM and
   on arm64. Then run the checks of step 2, and delete that release and its tag.
7. **Publish** `gh release create v3.0.0 <files> latest.json --target <built sha> --prerelease`.
   The notes: the `<!-- in-app -->` block first (the new name, replaced automatically, settings
   kept, install over 2.0.x without uninstalling it first (its uninstaller offers to delete the
   settings), the pinned taskbar icon and window state start afresh, headphones may still show
   "A2DPWB" until paired again), then the #239 false-positive line, the changes with
   `@contributors`, and the new documentation URL. As a pre-release it reaches the beta channel
   (every 2.0.2-beta.x copy) at once and 2.0.1 copies not at all. After a few days without
   upgrade reports, `gh release edit v3.0.0 --prerelease=false --latest` brings it to 2.0.1 users.
   2.0.2-beta.18 was the last 2.0.x release (decided 2026-11-06); should one ever be needed
   after all, create it with `--latest=false`.
8. **Afterwards**: pin the "A2DP Windows Bridge is now BlueCaster" issue, add the pointer to the
   old release notes, post the compatibility note in #194 (EncoDeck), and note in CLAUDE.md and
   the memory notes that the remote is `BlueCaster` now.

The compatibility code (old AppId, mutex, pipe name, Run value, settings folder, environment
variables: `crates/app/core/src/compat.rs`) can go 6–12 months after 3.0.0; the old pipe name and the
old mutex go together, announced in the release notes one release ahead (#194).
