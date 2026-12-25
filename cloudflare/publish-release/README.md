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
2. Publish future releases with `pwsh installer/publish-r2.ps1 -DistDir target/dist` (or `release.ps1` once switched over).
3. Keep Supabase `channels/*.json` live during transition for existing `v0.4.0` clients (which enforce `same_origin` against the Supabase URL).

## Tests

```powershell
node --test src/logic.test.js
```
