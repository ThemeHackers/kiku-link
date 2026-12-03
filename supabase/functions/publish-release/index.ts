// Secure BlueCaster Release Publisher Edge Function.
//
// Keeps `SUPABASE_SERVICE_ROLE_KEY` strictly server-side and protects publishing
// with HMAC-SHA256 request signing (`BLUECASTER_PUBLISH_TOKEN` never travels on
// the wire) + +-5 minute replay protection + strict artifact/SemVer validation.
//
// Two-step flow (avoids Edge Function body/RAM limits for large .exe binaries):
//   1. POST { action: "sign", version, tag, files }
//      -> returns short-lived Signed Upload URLs for `v<ver>/<file>` only.
//   2. Client streams each file via HTTP PUT directly to its Signed Upload URL.
//   3. POST { action: "promote", version, tag, url, notes, expectedFiles, forceChannels }
//      -> verifies every file exists in `v<ver>/`, validates `latest.json`,
//         checks SemVer precedence, and atomically updates `channels/*.json`.

import { createClient } from "@supabase/supabase-js";
import {
  MAX_FILES_PER_RELEASE,
  MAX_PRUNE_KEEP,
  cacheControlSecondsForFile,
  channelsForVersion,
  compareSemVer,
  contentTypeForFile,
  isAllowedHttpsUrl,
  isAllowedReleaseFile,
  isReleaseTag,
  parseSemVer,
  releaseTagsFromListing,
  sanitizeNotes,
  selectTagsToDelete,
  verifySignedRequest,
} from "./logic.ts";

const DEFAULT_BUCKET = "bluecaster-releases";
const DEFAULT_RELEASES_PAGE = "https://github.com/ThemeHackers/BlueCaster/releases";

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      "Content-Type": "application/json; charset=utf-8",
      "Cache-Control": "no-store",
    },
  });
}

function validateVersionAndTag(version: unknown, tag: unknown): { version: string; tag: string } | string {
  if (typeof version !== "string" || !parseSemVer(version)) {
    return "Invalid SemVer `version`";
  }
  const cleanVer = version.trim().replace(/^[vV]/, "");
  const expectedTag = `v${cleanVer}`;
  if (typeof tag !== "string" || tag.trim() !== expectedTag) {
    return `Tag must match ${expectedTag}`;
  }
  return { version: cleanVer, tag: expectedTag };
}

Deno.serve(async (req: Request): Promise<Response> => {
  if (req.method !== "POST") {
    return jsonResponse({ error: "Method not allowed" }, 405);
  }

  const supabaseUrl = Deno.env.get("SUPABASE_URL")?.replace(/\/+$/, "");
  const serviceRoleKey = Deno.env.get("SUPABASE_SERVICE_ROLE_KEY");
  const publishToken = Deno.env.get("BLUECASTER_PUBLISH_TOKEN") ?? "";
  const bucket = (Deno.env.get("BLUECASTER_RELEASE_BUCKET") ?? DEFAULT_BUCKET).trim();
  const publicBase = (
    Deno.env.get("BLUECASTER_UPDATE_BASE_URL") ??
    `${supabaseUrl}/storage/v1/object/public/${bucket}`
  ).replace(/\/+$/, "");

  if (!supabaseUrl || !serviceRoleKey) {
    return jsonResponse({ error: "Supabase server environment is not configured" }, 500);
  }

  // Keep JSON control payloads small (< 64 KB); binaries upload via Signed Upload URLs
  const rawBody = await req.text();
  if (rawBody.length > 65_536) {
    return jsonResponse({ error: "Payload too large" }, 413);
  }

  const auth = await verifySignedRequest(
    publishToken,
    req.headers.get("x-publish-timestamp"),
    req.headers.get("x-publish-signature"),
    rawBody,
  );
  if (!auth.ok) {
    return jsonResponse({ error: auth.error }, auth.status);
  }

  let payload: Record<string, unknown>;
  try {
    payload = JSON.parse(rawBody);
  } catch {
    return jsonResponse({ error: "Invalid JSON body" }, 400);
  }

  const action = payload.action;
  const vt = validateVersionAndTag(payload.version, payload.tag);
  if (typeof vt === "string") {
    return jsonResponse({ error: vt }, 400);
  }
  const { version, tag } = vt;

  const supabase = createClient(supabaseUrl, serviceRoleKey, {
    auth: { persistSession: false, autoRefreshToken: false },
  });

  // ---- Action 1: Issue short-lived Signed Upload URLs ----
  if (action === "sign") {
    const rawFiles = payload.files;
    if (!Array.isArray(rawFiles) || rawFiles.length === 0 || rawFiles.length > MAX_FILES_PER_RELEASE) {
      return jsonResponse({ error: `files must contain 1..${MAX_FILES_PER_RELEASE} entries` }, 400);
    }
    const files: string[] = [];
    const seen = new Set<string>();
    for (const item of rawFiles) {
      if (typeof item !== "string" || !isAllowedReleaseFile(version, item)) {
        return jsonResponse({ error: `Disallowed release file name: ${String(item)}` }, 400);
      }
      if (!seen.has(item)) {
        seen.add(item);
        files.push(item);
      }
    }

    const uploads = [];
    for (const name of files) {
      const objectPath = `${tag}/${name}`;
      const { data, error } = await supabase.storage.from(bucket).createSignedUploadUrl(objectPath, {
        upsert: true,
      });
      if (error || !data?.signedUrl) {
        return jsonResponse(
          { error: `Failed to create signed upload URL for ${objectPath}: ${error?.message ?? "unknown"}` },
          500,
        );
      }
      const signedUrl = data.signedUrl.startsWith("http")
        ? data.signedUrl
        : new URL(data.signedUrl, `${supabaseUrl}/storage/v1/`).toString();
      uploads.push({
        name,
        path: objectPath,
        signedUrl,
        token: data.token,
        contentType: contentTypeForFile(name),
        cacheControl: `max-age=${cacheControlSecondsForFile(name)}`,
      });
    }

    return jsonResponse({ ok: true, bucket, version, tag, uploads });
  }

  // ---- Action 2: Verify uploaded artifacts & atomically promote channels ----
  if (action === "promote") {
    const rawExpected = payload.expectedFiles;
    if (!Array.isArray(rawExpected) || rawExpected.length === 0 || rawExpected.length > MAX_FILES_PER_RELEASE) {
      return jsonResponse({ error: "expectedFiles must be a non-empty list of uploaded files" }, 400);
    }
    const expectedFiles: string[] = [];
    for (const item of rawExpected) {
      if (typeof item !== "string" || !isAllowedReleaseFile(version, item)) {
        return jsonResponse({ error: `Disallowed expected file name: ${String(item)}` }, 400);
      }
      expectedFiles.push(item);
    }

    // 1. Confirm every expected artifact actually exists in `<bucket>/<tag>/`
    const { data: listed, error: listErr } = await supabase.storage.from(bucket).list(tag, { limit: 100 });
    if (listErr) {
      return jsonResponse({ error: `Failed to verify uploaded files: ${listErr.message}` }, 500);
    }
    const present = new Set((listed ?? []).map((entry) => entry.name));
    const missing = expectedFiles.filter((name) => !present.has(name));
    if (missing.length > 0) {
      return jsonResponse(
        { error: `Cannot promote ${tag}: missing uploaded file(s): ${missing.join(", ")}` },
        409,
      );
    }

    // 2. If `latest.json` was uploaded, validate its version & platform URLs
    if (expectedFiles.includes("latest.json")) {
      const { data: blob, error: dlErr } = await supabase.storage.from(bucket).download(`${tag}/latest.json`);
      if (dlErr || !blob) {
        return jsonResponse({ error: `Failed to read ${tag}/latest.json: ${dlErr?.message ?? "unknown"}` }, 500);
      }
      let latestObj: { version?: unknown; platforms?: Record<string, { url?: unknown; signature?: unknown }> };
      try {
        latestObj = JSON.parse(await blob.text());
      } catch {
        return jsonResponse({ error: `${tag}/latest.json is not valid JSON` }, 400);
      }
      if (typeof latestObj.version !== "string" || compareSemVer(latestObj.version, version) !== 0) {
        return jsonResponse(
          { error: `${tag}/latest.json version (${String(latestObj.version)}) does not match ${version}` },
          400,
        );
      }
      const platforms = latestObj.platforms ?? {};
      const expectedPrefix = `${publicBase}/${tag}/`;
      for (const [plat, info] of Object.entries(platforms)) {
        if (typeof info?.url !== "string" || !info.url.startsWith(expectedPrefix)) {
          return jsonResponse(
            { error: `${tag}/latest.json platform ${plat} url must start with ${expectedPrefix}` },
            400,
          );
        }
        if (typeof info?.signature !== "string" || info.signature.trim().length === 0) {
          return jsonResponse({ error: `${tag}/latest.json platform ${plat} has no signature` }, 400);
        }
      }
    }

    // 3. Build canonical channel manifest server-side
    const releasePage =
      typeof payload.url === "string" && isAllowedHttpsUrl(payload.url.trim())
        ? payload.url.trim()
        : DEFAULT_RELEASES_PAGE;
    const prerelease = (parseSemVer(version)?.pre.length ?? 0) > 0;
    const manifestUrl = `${publicBase}/${tag}/latest.json`;
    const channelJson = JSON.stringify(
      {
        version,
        tag,
        url: releasePage,
        manifest_url: manifestUrl,
        prerelease,
        notes: sanitizeNotes(payload.notes),
      },
      null,
      2,
    ) + "\n";

    // 4. Update eligible channel pointers with SemVer downgrade protection
    const forceChannels = payload.forceChannels === true;
    const channels = channelsForVersion(version);
    const updatedChannels: string[] = [];
    const skippedChannels: Array<{ channel: string; currentVersion: string }> = [];

    for (const ch of channels) {
      const chPath = `channels/${ch}.json`;
      if (!forceChannels) {
        const { data: existingBlob } = await supabase.storage.from(bucket).download(chPath);
        if (existingBlob) {
          try {
            const existing = JSON.parse(await existingBlob.text());
            if (typeof existing?.version === "string" && compareSemVer(version, existing.version) < 0) {
              skippedChannels.push({ channel: ch, currentVersion: existing.version });
              continue;
            }
          } catch {
            // Unreadable existing manifest -> replace it
          }
        }
      }

      const { error: upErr } = await supabase.storage.from(bucket).upload(
        chPath,
        new TextEncoder().encode(channelJson),
        {
          contentType: "application/json",
          cacheControl: "60",
          upsert: true,
        },
      );
      if (upErr) {
        return jsonResponse({ error: `Failed to update ${chPath}: ${upErr.message}` }, 500);
      }
      updatedChannels.push(ch);
    }

    return jsonResponse({
      ok: true,
      version,
      tag,
      manifestUrl,
      updatedChannels,
      skippedChannels,
    });
  }

  // ---- Action 3: Delete old release folders (storage retention) ----
  // Keeps the newest `keep` releases, plus the release just published and any
  // tag a channel still points at. Only `v<SemVer>/` folders are considered, so
  // `channels/` and other objects are never touched.
  if (action === "prune") {
    const keepRaw = payload.keep;
    const keep = typeof keepRaw === "number" ? keepRaw : Number.NaN;
    if (!Number.isInteger(keep) || keep < 1 || keep > MAX_PRUNE_KEEP) {
      return jsonResponse({ error: `keep must be an integer between 1 and ${MAX_PRUNE_KEEP}` }, 400);
    }

    const { data: rootEntries, error: rootErr } = await supabase.storage
      .from(bucket)
      .list("", { limit: 1000 });
    if (rootErr) {
      return jsonResponse({ error: `Failed to list bucket ${bucket}: ${rootErr.message}` }, 500);
    }
    const tags = releaseTagsFromListing((rootEntries ?? []).map((entry) => entry.name));

    // A channel pointer must never dangle: protect the tags it still serves,
    // even when they are older than the newest `keep` releases.
    const protectedTags = new Set<string>([tag]);
    for (const channel of ["stable", "beta", "alpha"]) {
      const { data: blob } = await supabase.storage.from(bucket).download(`channels/${channel}.json`);
      if (!blob) continue;
      try {
        const manifest = JSON.parse(await blob.text());
        if (typeof manifest?.tag === "string" && isReleaseTag(manifest.tag)) {
          protectedTags.add(manifest.tag);
        }
      } catch {
        // A malformed pointer is not a reason to delete its release.
      }
    }

    const deleteTags = selectTagsToDelete(tags, keep, [...protectedTags]);
    const deletedTags: string[] = [];
    const failedTags: Array<{ tag: string; error: string }> = [];
    let deletedFiles = 0;

    for (const oldTag of deleteTags) {
      const { data: listed, error: listErr } = await supabase.storage
        .from(bucket)
        .list(oldTag, { limit: 1000 });
      if (listErr) {
        failedTags.push({ tag: oldTag, error: listErr.message });
        continue;
      }
      const paths = (listed ?? []).map((entry) => `${oldTag}/${entry.name}`);
      let failed = false;
      // The Storage API accepts a bounded number of paths per remove call.
      for (let i = 0; i < paths.length; i += 100) {
        const chunk = paths.slice(i, i + 100);
        const { error: rmErr } = await supabase.storage.from(bucket).remove(chunk);
        if (rmErr) {
          failedTags.push({ tag: oldTag, error: rmErr.message });
          failed = true;
          break;
        }
        deletedFiles += chunk.length;
      }
      if (!failed) deletedTags.push(oldTag);
    }

    return jsonResponse({
      ok: failedTags.length === 0,
      keptTags: tags.filter((candidate) => !deletedTags.includes(candidate)),
      protectedTags: [...protectedTags].filter(isReleaseTag),
      deletedTags,
      deletedFiles,
      failedTags,
    });
  }

  return jsonResponse({ error: `Unknown action: ${String(action)}` }, 400);
});
