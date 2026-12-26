# KikuLink Releases — Cloudflare R2 Worker

Serves public `GET`/`HEAD`/`Range` (`206`)/`If-None-Match` (`304`) downloads from the `kikulink-releases` R2 bucket with zero egress fees, and exposes HMAC-SHA256-authenticated `POST /publish-release` (`sign` / `promote` / `prune`) plus short-lived signed `PUT /publish-release/upload` streaming straight to R2 (no 50 MB Supabase Free limit).

## One-time deploy

From `cloudflare/publish-release/`:

```powershell
npx wrangler login
npx wrangler deploy
npx wrangler secret put KIKULINK_PUBLISH_TOKEN
```

Enter the same 256-bit token stored in `%USERPROFILE%\.kikulink\publish-token.dpapi` (or generate a new one with `pwsh release.ps1 -GeneratePublishToken`).

If your DPAPI token lives on another machine, you can still run `npx wrangler deploy` and `node scripts/migrate-from-supabase.mjs --wrangler` first: public `GET`/`HEAD`/`Range` reads work immediately, while `POST /publish-release` fails closed (`HTTP 500`) until `KIKULINK_PUBLISH_TOKEN` is set.

## Copy existing releases from Supabase (zero-downtime)

Keep Supabase untouched while copying and verifying every binary SHA-256 on R2 (symbol archives are skipped by default):

```powershell
node scripts/migrate-from-supabase.mjs --dry-run
node scripts/migrate-from-supabase.mjs --wrangler
```

Verify the public URLs:

```powershell
curl.exe -sI https://kikulink-releases.themehackers.workers.dev/channels/stable.json
curl.exe -s -r 0-1 -D - -o NUL https://kikulink-releases.themehackers.workers.dev/v0.4.0/KikuLink-0.4.0-win64-setup.exe
```

## Cutover (after R2 is populated and verified)

1. Point `KIKULINK_UPDATE_BASE_URL` / `KIKULINK_PUBLISH_URL` (or update defaults on `dev-main` -> `main`):
   - `KIKULINK_UPDATE_BASE_URL=https://kikulink-releases.themehackers.workers.dev`
   - `KIKULINK_PUBLISH_URL=https://kikulink-releases.themehackers.workers.dev/publish-release`
2. Publish future releases with `pwsh ./release.ps1` (or `pwsh installer/publish-r2.ps1 -DistDir target/dist`). Default `KeepVersions` is `5` (~135–165 MB per dual-arch release; shares the 10 GB R2 free pool with `kiku-media`).
3. Website/dashboard icons live in R2 under `kikulink-icon/kikulink-icon.png` and `kikulink-icon/apple-touch-icon.png` (already removed from Supabase Storage).
4. **Transition state (2026-12-26):** Cloudflare R2 (`kikulink-releases`) is **primary** (`v0.5.0-beta.4` x64 + ARM64 live on `beta`/`alpha`; `v0.4.0` on `stable`). Keep `v0.4.0/`, `v0.5.0-beta.3/`, `channels/*.json`, and `content/news.json` on legacy Supabase Storage (`nkmtfozqyohlzzrqjzwt`) as backup only until an R2-pointed **stable** release ships and existing `v0.4.0` clients (which enforce `same_origin` against the Supabase URL) migrate off `v0.4.0`. `kikulink-icon/`, `nonces/`, and releases older than `v0.4.0` are already removed from Supabase Storage.
5. `jujingyi_kikuuu` (`emkfjbhdfcnekkqadisc`) media CDN and DB backup management are separated into the `jujingyi_kikuuu` repository (`cloudflare/kiku-media` Worker + standalone `/admin`).

## Bindings & Admin Infra Probe

- `RELEASES_BUCKET` → R2 bucket `kikulink-releases` (read/write for publish & serving).
- `GET /admin/infra/probe` reads KikuLink's `kikulinkReleases` resources directly from `env.RELEASES_BUCKET` and compares against the legacy Supabase Storage backup. Do **not** `fetch()` same-account `*.workers.dev` URLs from inside a Worker (Cloudflare returns `404`).

## Tests

```powershell
node --test src/logic.test.js
```
