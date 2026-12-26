# AGENTS.md — KikuLink Project Development Rules

## Project Branches

| Branch | Description |
|--------|-------------|
| `upstream-main` | Upstream source code branch from [BlueCaster](https://github.com/SeiyaFunaokaJP/BlueCaster). Used only to pull upstream code. Never develop directly on this branch. |
| `dev-main` | Development branch. Used for development, testing, and bug fixing. All feature work and upstream merges land here first. |
| `main` | Release branch. Protected: never commit or push directly. Changes arrive only through a tested merge from `dev-main`. |

## Important Rules

1. **Never merge code directly from `upstream-main` to `main`.** Upstream changes must go through `dev-main` first.
2. Test changes on `dev-main`; promote them to `main` only when ready for release.
3. Build and publish releases from the tested release commit on `main`, following the release workflow below. Do not publish a development build as a production release.
4. Primary release storage is **Cloudflare R2**, bucket `kikulink-releases`, served via Worker `https://kikulink-releases.themehackers.workers.dev` (zero egress). Legacy **Supabase Storage** on project `nkmtfozqyohlzzrqjzwt` is kept temporarily as a transition mirror for existing `v0.4.0` clients and dashboard parity checks; Supabase still hosts **Auth / Database / Edge Function** (`dashboard_admins`, `compat_matrix_summary`, `submit-compat`).
5. The updater signing private key is required for an in-app-update-capable release. Keep private keys and publish tokens out of the repository. The publish machine uses DPAPI-protected credentials under `%USERPROFILE%\.kikulink\`; `KIKULINK_PUBLISH_TOKEN` lives server-side as a Cloudflare Worker secret (and Supabase Edge Function secret only if using legacy `publish-supabase.ps1`).
6. `main` is protected: no direct commits or pushes.

## Development and Release Flow

```
upstream-main → dev-main → tested merge to main → root release.ps1
                                                  ├─ build/sign x64 + arm64
                                                  ├─ upload once to Cloudflare R2
                                                  ├─ promote channel pointers
                                                  └─ verify public release
```

- Pull upstream code from BlueCaster into `upstream-main`.
- Merge `upstream-main` into `dev-main` for development, testing, and bug fixing.
- Test and review on `dev-main`; merge to `main` when the release is approved.
- Build artifacts for both architectures from the release commit on `main`.
- Do not publish an artifact unless the updater manifest and installer signatures validate.

## Release Publishing (Windows / PowerShell 7.2+)

Use the single root entry point, `release.ps1`. It composes the existing scripts rather than duplicating their build/publish logic. The default run builds and signs **both architectures first**, publishes the completed `target/dist` once to Cloudflare R2 (`https://kikulink-releases.themehackers.workers.dev/publish-release`), then verifies public channel pointers, manifest signatures, and installer URLs. This avoids promoting a release after only one architecture has been built. The script refuses to build/publish a release unless the current Git branch is `main` and the working tree is clean (credential setup modes are allowed from any branch). The Worker uses best-effort rollback if a channel pointer update fails; object storage does not provide a multi-file transaction.

### One-time credential setup

1. Put the updater key pair at `%USERPROFILE%\.kikulink\updater.key` and `updater.pub`, then run:
   ```powershell
   pwsh ./release.ps1 -ImportUpdaterKey
   ```
   The script checks the key pair and stores the private key/password using Windows DPAPI (CurrentUser).
2. Generate the 256-bit publish token and save it locally with DPAPI:
   ```powershell
   pwsh ./release.ps1 -GeneratePublishToken
   ```
   Copy the printed token into the Cloudflare Worker secret (and redeploy if needed):
   ```powershell
   cd cloudflare/publish-release
   npx wrangler deploy
   npx wrangler secret put KIKULINK_PUBLISH_TOKEN
   ```
   The token is stored locally as `%USERPROFILE%\.kikulink\publish-token.dpapi`; never commit it. (If intentionally mirroring to the legacy Supabase Edge Function, also set `KIKULINK_PUBLISH_TOKEN` via `supabase secrets set` for project `nkmtfozqyohlzzrqjzwt`.)
3. Authenticode signing is separate from updater signing. Set `KIKULINK_SIGN_THUMBPRINT` and `KIKULINK_SIGN_TIMESTAMP_URL` when producing code-signed Windows executables. Without them a local build warns and executables are unsigned (this is not the updater signature); publishing refuses to run unsigned unless `-AllowUnsigned` is passed explicitly — an unsigned release disables the service installer's same-signer check on user machines. The configured certificate may be the publisher's own self-signed code-signing certificate (`set-thumbprint.ps1`): the same-signer check accepts it by thumbprint consistency regardless of chain trust, while Windows still treats the chain as untrusted (UAC/SmartScreen warn) until a CA-issued certificate takes over.

### Publish a release

From the repository root, on the approved release commit on `main`:

```powershell
pwsh ./release.ps1                         # x64 + arm64, one publish (recommended)
pwsh ./release.ps1 -Arch x64               # x64 only
pwsh ./release.ps1 -Arch arm64             # arm64 only
```

The version and `v<version>` tag come from `[workspace.package].version` in `Cargo.toml`. Both architecture builds write to the same output directory (`target/dist` by default), so `latest.json` is assembled as each target is built. Run the default `both` flow for normal releases. Single-architecture publishing is intended for a deliberate architecture-only release or a follow-up build that reuses the same `-OutDir` and manifest.

Useful options:

- `-OutDir <path>` — use a different shared build/output directory.
- `-NoPromote` — upload artifacts without changing stable/beta/alpha channel pointers; post-upload verification checks the manifest and artifacts but not channel pointers.
- `-ForceChannels` — allow the Edge Function to replace channel pointers even if they currently point to a newer version. Use only for an intentional rollback/correction.
- `-SkipSymbols` — accepted for CLI compatibility; `*-symbols.7z` archives are built locally in `target/dist` and are never uploaded to object storage.
- `-KeepVersions <0..20>` — retain this many newest release folders, in addition to releases referenced by channels. Default is **`5`** in `release.ps1` and `installer/publish-r2.ps1` (~135–165 MB per dual-arch release; shares the 10 GB R2 free pool with `kiku-media`), `2` in legacy `installer/publish-supabase.ps1`; `0` disables pruning.
- `-NewSession` — clear any saved `release-session.json` checkpoint state in `-OutDir` and start from scratch (by default `release.ps1`, `publish-r2.ps1`, and `publish-supabase.ps1` resume from completed verified build/upload/promote steps for the same commit and signing configuration).

The publish script requests short-lived signed upload tickets from `cloudflare/publish-release` (`POST /publish-release` + streaming `PUT /publish-release/upload`); the workstation does not need Cloudflare/R2 keys. The Worker authenticates requests using HMAC-SHA256 and the publish token, validates version/tag and allowed filenames, checks uploaded files and `latest.json`, promotes channel JSON, rebuilds `channels/releases.json`, and prunes old version folders after successful promotion. Default `KIKULINK_MAX_UPLOAD_BYTES` on R2 is **256 MB** (vs. 50 MB on Supabase Free); `*-symbols.7z` files are excluded from upload (kept locally only).

`installer/build-release.ps1`, `installer/publish-r2.ps1`, and legacy `installer/publish-supabase.ps1` remain available for focused/manual operations. Prefer `release.ps1` for the normal complete release so build, publish, and verification stay coordinated.

## Current Infrastructure & Transition State (2026-12-26)

- **KikuLink (`nkmtfozqyohlzzrqjzwt` — R2 PRIMARY / SUPABASE BACKUP):**
  - Primary releases, channels, news JSON (`content/news.json`), and web icons (`kikulink-icon/kikulink-icon.png`, `apple-touch-icon.png`) live on **Cloudflare R2** bucket `kikulink-releases` via `https://kikulink-releases.themehackers.workers.dev`. `v0.5.0-beta.4` (x64 + ARM64) is live on R2 (`beta` & `alpha` channels); `stable` remains on `v0.4.0`.
  - Worker `kikulink-releases` binds only `RELEASES_BUCKET` (`kikulink-releases`) and manages KikuLink infrastructure (`kikulinkReleases`, `kikulinkDb`) exclusively — decoupled from `kiku-media`.
  - **Do NOT delete** `v0.4.0/`, `v0.5.0-beta.3/`, `channels/*.json`, or `content/news.json` on legacy Supabase Storage (`nkmtfozqyohlzzrqjzwt`) until a **stable** R2-pointed release ships and existing `v0.4.0` clients (which enforce `same_origin` against the Supabase URL) migrate off `v0.4.0`. Already deleted from Supabase Storage: `kikulink-icon/*`, `nonces/*`, and releases older than `v0.4.0`.
  - Keep **Auth / Database / Edge Function** (`dashboard_admins`, `compat_matrix_summary`, `submit-compat`) on Supabase `nkmtfozqyohlzzrqjzwt`.
  - Website (`dashsecurity.kpltgroup.com` / repo `themehackers.github.io`, remote `dashsecurity.kpltgroup.com.git`) serves icons, `news.json`, and release links (`v0.4.0`, `v0.5.0-beta.3`, `v0.5.0-beta.4`) from R2 (`0` Supabase Storage refs); `/kikulink/dashboard` manages KikuLink storage/DB only.
- **`jujingyi_kikuuu` (`emkfjbhdfcnekkqadisc` — SEPARATED & MEDIA MIGRATION COMPLETE):**
  - Live site (`jujingyi-kikuuu.vercel.app`) serves all media from **Cloudflare R2** via its own Worker `https://kiku-media.themehackers.workers.dev` and manages its own Media CDN & DB Backup console at standalone `/admin` (`/api/infra`, `/infra/active.json`). Supabase Storage `kiku-media/` is already emptied (`R2-only`); Supabase DB schema stays as backup only. Do not re-upload media to Supabase unless explicitly asked.

## Technologies Used

- Primary language: Rust (`Cargo.toml`, `Cargo.lock`)
- Build system: `build.bat` (Windows CMD), `build.ps1` (Windows PowerShell)
- Release orchestration: root `release.ps1`
- Installer/package: `installer/` folder
- Update management and release publisher: `cloudflare/publish-release/` (primary R2 Worker) and `supabase/` (Auth/DB/telemetry + legacy transition mirror)
- Additional tools: `tools/`, `extern/`, `compat/` folders
- Own USB driver: `drivers/kikulink-usb/` (KMDF kernel driver, its own Cargo workspace, not built with the app; contract crate `crates/transport/driver-proto`)
- App source: `app/` and `crates/` folders
- Docs: `docs/` folder
- CI config: `.github/` folder

## Repository Structure

```
kiku-link/
├── app/            # Main application source code
├── cloudflare/     # Cloudflare R2 release Worker (kikulink-releases)
├── compat/         # Compatibility shims and bindings
├── crates/         # Layered workspace crates
├── docs/           # Documentation
├── drivers/        # Own USB pass-through driver crate (its own Cargo workspace)
├── extern/         # External dependencies
├── installer/      # Build, signing, packaging, and R2/Supabase publish scripts
├── supabase/       # Auth/DB migrations, submit-compat, and legacy release mirror
├── tools/          # Developer and build helper tools
├── .github/        # CI/CD workflows
├── release.ps1     # Root release/build/sign/publish/verify entry point
├── build.bat       # Windows batch build script
├── build.ps1       # Windows PowerShell build script
├── Cargo.toml      # Rust manifest
├── Cargo.lock      # Locked dependency tree
└── AGENTS.md       # This file
```

## Build & Test Commands

- `cargo check` — typecheck without building
- `cargo build` — build debug artifact
- `cargo build --release` — build release artifact
- `cargo test` — run tests
- `cargo clippy` — run lints
- `cargo fmt --check` — check formatting
- `cargo fmt` — apply formatting
- `tools/check_identity.ps1` — verify KikuLink installer/app identity (AppId, names, service, paths, updater)
- `tools/check.ps1` — all pull-request checks (identity, fmt, clippy, tests, language files)
- `build.bat` / `build.ps1` — full Windows build pipeline; `build.ps1 -Test` also runs the pull-request checks
- `pwsh ./release.ps1 -?` — show release entry-point options; do not run a real publish as a test

## Syncing Upstream (BlueCaster)

1. `git fetch upstream` — fetch latest from BlueCaster
2. `git checkout upstream-main`
3. `git merge upstream/<branch>` — merge desired upstream branch into `upstream-main`
4. `git checkout dev-main`
5. `git merge upstream-main` — bring upstream changes into development
6. Run the **Upstream Merge Audit** below and fix any fork incompatibilities on `dev-main`
7. Test in `dev-main` (`pwsh tools/check.ps1` or `pwsh tools/dev.ps1 -Mode check`)
8. When ready for release, merge tested `dev-main` into `main`
9. Build, sign, publish using `pwsh ./release.ps1` on `main`

## Upstream Merge Audit & Fork-Compatibility Rules

KikuLink is a fork of BlueCaster with KikuLink-only infrastructure and features (Cloudflare R2 releases + Supabase Auth/DB/telemetry, KikuLink Island, Local AI / LM Studio, read-only iSUPER monitor, Multi-Adapter secondary stream, and Verify tab). Every time `upstream-main` is merged into `dev-main`, check all six boundaries below before committing or merging to `main`:

1. **Identity, Links, Templates & Docs**
   - Verify no BlueCaster branding, repo URLs, or upstream-only release instructions leaked into `app/src/`, `crates/`, `app/lang/`, `.github/ISSUE_TEMPLATE/`, `docs/`, `installer/README.md`, or `crates/app/ui-model/src/links.rs`.
   - Keep the own USB driver feature on KikuLink names: helper `kikulink-driver.exe`, service `KikuLinkUsb`, INF `kikulinkusb.inf`, package folder `drivers/kikulink-usb`, placeholder ID `USB\KIKULINK_USB_PASSTHROUGH`, and crate names `kikulink-core`, `kikulink-ui`, `kikulink-driver`. Keep the virtual audio driver on KikuLink names too: folder `drivers/kikulink-audio`, crate `kikulinkaudio`, service/hardware ID `KikuLinkAudio` / `ROOT\KikuLinkAudio`, INF `kikulinkaudio.inx`. `tools/check_identity.ps1` checks the `driver-proto` and `audio-driver-proto` constants, the driver INX/Cargo names, the two `Cargo.toml` descriptions, and scans `drivers/kikulink-usb` and `drivers/kikulink-audio` for the old name.
   - Keep upstream developer/test/Linux helper tools on KikuLink names too: `tools/kikulink-emu`, `tools/kikulink-emu-host`, `tools/kikulink-emu-peer`, `tools/kikulink-emu-test` (including binary `kikulink-emu-scenario`), `kikulink-hci-open` (`app/src/hci-open`), and `packaging/linux/60-kikulink.rules`.
   - Sweep new upstream files too: `docs/architecture*.md`, developer notes, `rust-toolchain.toml`, installer strings (`RestoreChoiceUnrecordedText`), and `tools/emu` (log name `kikulink.log`, argument name `kikulink_args`, env vars `KIKULINK_*`).
   - The BlueCaster name may stay only in fork credit (README, about page, docs index), 3.0.x upgrade/migration notes, the legacy WebView2 identifier, and the copyright/licence files.
   - `pwsh tools/check_identity.ps1` must pass (and add new regression checks there whenever a new leak pattern is discovered).
2. **Release & Updater Boundary (Cloudflare R2 vs. GitHub Releases)**
   - KikuLink publishes updates to Cloudflare R2 (`kikulink-releases`, `https://kikulink-releases.themehackers.workers.dev`) via `pwsh ./release.ps1`, not GitHub Releases (`gh release create`).
   - Keep `installer/build-release.ps1` optional `-DriverPackageDir` support alongside KikuLink's R2 defaults (`UpdateBaseUrl`) and `channel-release.json`.
   - Whenever upstream changes update UI (`status.rs`, `settings.rs`, `update.rs`), ensure `UpdatePhase::Unavailable` (Portable or unsigned builds) opens `LINKS.releases` via `host::open_url` and never calls `host::update_install`.
3. **Privacy, Secrets & Settings Backup Boundary**
   - Whenever upstream adds or changes backup/export, diagnostic bundle, settings reset, or settings IPC handlers (`settings_backup.rs`, `bundle.rs`, `server.rs`), verify KikuLink-only credentials and secrets (such as `lm_studio_api_key`) are never exported in plaintext and behave cleanly on restore/reset.
4. **Vendor Protocol Isolation (Read-Only vs. Write-Capable)**
   - KikuLink's `isuper.rs` monitor is strictly read-only because writing to SoundPEATS/WuQi/iSUPER GATT services can lock or misconfigure earbuds.
   - Whenever upstream adds or modifies write-capable vendor modules (such as `qcy.rs` codec-switch or control writes), check for overlapping Bluetooth company IDs (`0x521C`), SDP UUIDs, or GATT service UUIDs (`0xA001`) and guard write paths so they never execute against iSUPER-protected devices.
5. **KikuLink-Only Surface Parity (Island, Hotkeys, Developer Search, Packaging)**
   - **Island & Tray Flyout**: Check new upstream `BudsStatus` / `StreamStatus` fields (e.g., `eq`, `ear`, `low_latency`) against `ui_model::view::stream::bud_details` and `app/src/island/` so KikuLink Island stays in sync with Home.
   - **Hotkeys**: Any upstream shortcut validation change (`shortcut_keys.rs`, `settings.rs`) must preserve bidirectional conflict checks with `island_hotkey`.
   - **Packaging & Symbols**: Keep `kikulink-island.exe` and `kikulink_island.pdb` included in `installer/build-release.ps1`, `installer/KikuLink.iss`, Authenticode signing, and `service_files.rs`. Keep the own driver helper `kikulink-driver.exe` and its `driver\kikulinkusb.inf` package consistent with `driver-proto` and `drivers/kikulink-usb`.
   - **Developer Search**: Keep KikuLink's `Tab::Verify` searchable inside `app/src/ui/src/screens/developer.rs`.
   - **Multi-Adapter**: Verify upstream `multi_out` (`More headphones`) / `tws` changes do not conflict with KikuLink's `SecondaryStream` (`home.rs` / `worker.rs`).
6. **Upstream Lab & Experimental Features Boundary**
   - Keep upstream lab/experimental tools that are outside KikuLink's standard consumer UX (`Receiver test`, `Chip tools`, `Auracast`, `TWS`, `More headphones`, `A2DP sink`, `PC audio link`, `Opus 05`, `Verify`) gated behind Developer Mode.
   - Do **not** delete upstream crates (`lan-audio`, `a2dp-sink`, `tools/emu`, etc.) solely because they are unused in standard mode — keeping them gated preserves clean upstream merges without exposing them to normal users.

## Pull Request & Merge Workflow

1. Create feature/bugfix branch from `dev-main`.
2. Implement changes, then run `pwsh tools/check.ps1` (identity, fmt, clippy, tests, language files) or `pwsh build.ps1 -Test`.
3. Open PR targeting `dev-main`.
4. Review and merge into `dev-main` after tests pass.
5. When ready for release, merge `dev-main` into `main`.
6. Publish from `main` using `pwsh ./release.ps1`; do not commit directly to `main`.

## AI Agent Guidelines

- Always check the current branch before modifying code (`git branch --show-current`).
- Never edit or commit directly to `main` unless it has been tested in `dev-main`.
- If you need to pull new upstream code, pull it into `upstream-main` first, then merge into `dev-main` and complete the **Upstream Merge Audit** above before merging to `main`.
- Before creating a PR or merge, ensure it has been tested in `dev-main`.
- Run `pwsh tools/check.ps1` (or `pwsh tools/dev.ps1 -Mode check` when live Bluetooth audio is active) before marking code work complete (or `pwsh build.ps1 -Test` for the full build-plus-checks path).
- Do not change the installer AppId, AppName, AppUserModelId, service name, mutex/pipe identity, or install paths without updating `tools/check_identity.ps1` and the migration notes in `docs/upgrading.md`.
- Do not commit secrets or keys to the repository.
- Do not run a real release/publish command unless the user explicitly requested a publish and the correct release branch/credentials are confirmed.
- Do not skip the `upstream-main → dev-main → main` ordering.
