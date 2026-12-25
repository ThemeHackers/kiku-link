import {
  ALL_CHANNELS,
  INFRA_CANONICAL,
  INFRA_PUBLIC_CACHE_SECONDS,
  INFRA_STATE_KEY,
  MANIFEST_PLATFORMS,
  MAX_HASH_VERIFY_BYTES,
  MAX_PRUNE_KEEP,
  MAX_UPLOAD_TICKET_TTL_SECONDS,
  bytesToHex,
  cacheControlForKey,
  channelsForVersion,
  compareSemVer,
  contentTypeForFile,
  isPrerelease,
  isReleaseTag,
  isSafePublicKey,
  normalizeInfraState,
  parseExpectedBinding,
  parseRangeHeader,
  parseSemVer,
  primaryChannelForVersion,
  readBodyLimited,
  releaseTagsFromListing,
  sanitizeNotes,
  selectTagsToDelete,
  signUploadTicket,
  sortReleaseIndexEntries,
  toPublicInfraSnapshot,
  validateInfraUpdatePayload,
  validateManifestPlatform,
  validateReleaseFileList,
  validateVersionAndTag,
  verifySignedRequest,
  verifyUploadTicket,
} from "./logic.js";

const RELEASE_INDEX_PATH = "channels/releases.json";
const MAX_BODY_BYTES = 65_536;
const DELETE_BATCH_SIZE = 100;
const NONCE_TTL_MS = 10 * 60 * 1000;
const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const ALLOWED_ADMIN_ORIGINS = new Set([
  "https://dashsecurity.kpltgroup.com",
  "https://dashsecurity.netlify.app",
  "https://themehackers.github.io",
]);
const DEFAULT_SUPABASE_URL = "https://nkmtfozqyohlzzrqjzwt.supabase.co";
const DEFAULT_SUPABASE_PUBLISHABLE_KEY = "sb_publishable_BExUCtSplUaCXBzJeE3AmQ_h5UfB3HX";

function adminCorsHeaders(req) {
  const origin = req.headers.get("Origin") || "";
  if (!ALLOWED_ADMIN_ORIGINS.has(origin)) return {};
  return {
    "Access-Control-Allow-Origin": origin,
    "Access-Control-Allow-Methods": "GET, PUT, OPTIONS",
    "Access-Control-Allow-Headers": "Authorization, Content-Type",
    "Access-Control-Max-Age": "86400",
    "Vary": "Origin",
  };
}

async function loadInfraState(bucket) {
  const raw = await downloadJson(bucket, INFRA_STATE_KEY);
  return normalizeInfraState(raw);
}

async function verifyDashboardAdmin(req, env) {
  const authHeader = req.headers.get("Authorization") || "";
  const match = /^Bearer\s+(\S+)$/i.exec(authHeader.trim());
  if (!match) return { ok: false, status: 401, error: "Missing bearer token" };
  const token = match[1];
  const supabaseUrl = (env.KIKULINK_SUPABASE_URL || DEFAULT_SUPABASE_URL).replace(/\/+$/, "");
  const apiKey = env.KIKULINK_SUPABASE_PUBLISHABLE_KEY || DEFAULT_SUPABASE_PUBLISHABLE_KEY;

  let userRes;
  try {
    userRes = await fetch(`${supabaseUrl}/auth/v1/user`, {
      method: "GET",
      headers: { apikey: apiKey, Authorization: `Bearer ${token}`, Accept: "application/json" },
    });
  } catch {
    return { ok: false, status: 503, error: "Auth verifier unreachable" };
  }
  if (!userRes.ok) return { ok: false, status: 401, error: "Invalid or expired session" };
  const userData = await userRes.json().catch(() => null);
  const userId = userData?.id;
  if (typeof userId !== "string" || !UUID_RE.test(userId)) {
    return { ok: false, status: 401, error: "Invalid authenticated user" };
  }

  let adminRes;
  try {
    adminRes = await fetch(
      `${supabaseUrl}/rest/v1/dashboard_admins?select=username,active&user_id=eq.${encodeURIComponent(userId)}&active=eq.true&limit=1`,
      {
        method: "GET",
        headers: { apikey: apiKey, Authorization: `Bearer ${token}`, Accept: "application/json" },
      },
    );
  } catch {
    return { ok: false, status: 503, error: "Admin lookup unreachable" };
  }
  if (!adminRes.ok) return { ok: false, status: 403, error: "Admin verification failed" };
  const rows = await adminRes.json().catch(() => []);
  if (!Array.isArray(rows) || rows.length === 0 || rows[0]?.active !== true) {
    return { ok: false, status: 403, error: "Account is not an active dashboard admin" };
  }
  return {
    ok: true,
    userId,
    username: typeof rows[0].username === "string" ? rows[0].username : "admin",
  };
}

function summarizeProbeJson(json, status, latencyMs) {
  const marker = json?.version || json?.revision || json?.updatedAt || json?.generated_at || (Array.isArray(json?.releases) ? `${json.releases.length} releases` : null);
  return {
    ok: true,
    status,
    latencyMs,
    marker: marker ? String(marker) : null,
    count: Array.isArray(json?.clips)
      ? json.clips.length
      : Array.isArray(json?.releases)
        ? json.releases.length
        : Array.isArray(json?.items)
          ? json.items.length
          : null,
  };
}

async function probeR2BucketTarget(bucket, key) {
  const start = Date.now();
  try {
    const obj = await bucket.get(key);
    const latencyMs = Date.now() - start;
    if (!obj) {
      return { ok: false, status: 404, latencyMs };
    }
    const json = await obj.json().catch(() => null);
    return summarizeProbeJson(json, 200, latencyMs);
  } catch {
    return {
      ok: false,
      status: 0,
      latencyMs: Date.now() - start,
      error: "r2_error",
    };
  }
}

async function probeJsonTarget(url, fetcher = fetch) {
  const start = Date.now();
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 8000);
  try {
    const res = await fetcher(url, {
      method: "GET",
      signal: controller.signal,
      headers: { "Cache-Control": "no-cache" },
    });
    const latencyMs = Date.now() - start;
    if (!res.ok) {
      return { ok: false, status: res.status, latencyMs };
    }
    const json = await res.json().catch(() => null);
    return summarizeProbeJson(json, res.status, latencyMs);
  } catch (e) {
    return {
      ok: false,
      status: 0,
      latencyMs: Date.now() - start,
      error: e?.name === "AbortError" ? "timeout" : "fetch_error",
    };
  } finally {
    clearTimeout(timer);
  }
}

async function handlePublicInfra(req, env) {
  const state = await loadInfraState(env.RELEASES_BUCKET);
  const snapshot = toPublicInfraSnapshot(state);
  return new Response(`${JSON.stringify(snapshot, null, 2)}\n`, {
    status: 200,
    headers: {
      "Content-Type": "application/json; charset=utf-8",
      "Cache-Control": `public, max-age=${INFRA_PUBLIC_CACHE_SECONDS}`,
      "X-Content-Type-Options": "nosniff",
      ...CORS_HEADERS,
    },
  });
}

async function handleAdminInfraProbe(req, env) {
  const cors = adminCorsHeaders(req);
  if (req.method === "OPTIONS") return new Response(null, { status: 204, headers: cors });
  if (req.method !== "GET") return jsonResponse({ error: "Method not allowed" }, 405, cors);
  const auth = await verifyDashboardAdmin(req, env);
  if (!auth.ok) return jsonResponse({ error: auth.error }, auth.status, cors);

  const checks = [
    { group: "kikulinkReleases", key: "channels/stable.json", label: "Stable Channel" },
    { group: "kikulinkReleases", key: "channels/beta.json", label: "Beta Channel" },
    { group: "kikulinkReleases", key: "channels/releases.json", label: "Release Index" },
    { group: "kikulinkReleases", key: "content/news.json", label: "Site News JSON" },
    { group: "kikuMedia", key: "douyin-update/manifest.json", label: "Douyin Manifest" },
    { group: "kikuMedia", key: "xiaoju-update/updates.json", label: "XiaoJu Updates" },
  ];

  const results = await Promise.all(checks.map(async (item) => {
    const origins = INFRA_CANONICAL[item.group];
    // Read same-account R2 / Worker resources via bindings rather than public
    // *.workers.dev URLs (same-account workers.dev subrequests return 404).
    const r2Probe = item.group === "kikulinkReleases"
      ? probeR2BucketTarget(env.RELEASES_BUCKET, item.key)
      : env.KIKU_MEDIA
        ? probeJsonTarget(`https://kiku-media.internal/${item.key}`, (u, init) => env.KIKU_MEDIA.fetch(u, init))
        : probeJsonTarget(`${origins.r2}/${item.key}`);
    const [r2, supabase] = await Promise.all([
      r2Probe,
      probeJsonTarget(`${origins.supabase}/${item.key}`),
    ]);
    const parity = r2.ok && supabase.ok && (
      (r2.marker && supabase.marker && r2.marker === supabase.marker)
      || (r2.count !== null && supabase.count !== null && r2.count === supabase.count)
    );
    return {
      group: item.group,
      key: item.key,
      label: item.label,
      backup_policy: item.group === "kikuMedia" ? "r2_only" : "mirrored",
      r2,
      supabase,
      parity: Boolean(parity),
    };
  }));

  return jsonResponse({
    ok: true,
    checked_at: new Date().toISOString(),
    results,
  }, 200, cors);
}

async function handleAdminInfra(req, env) {
  const cors = adminCorsHeaders(req);
  if (req.method === "OPTIONS") return new Response(null, { status: 204, headers: cors });
  if (req.method !== "GET" && req.method !== "PUT") {
    return jsonResponse({ error: "Method not allowed" }, 405, cors);
  }
  const auth = await verifyDashboardAdmin(req, env);
  if (!auth.ok) return jsonResponse({ error: auth.error }, auth.status, cors);

  if (req.method === "GET") {
    const state = await loadInfraState(env.RELEASES_BUCKET);
    return jsonResponse({ ok: true, state, admin: auth.username }, 200, cors);
  }

  const rawBytes = await readBodyLimited(req, MAX_BODY_BYTES);
  if (!rawBytes) return jsonResponse({ error: "Payload too large" }, 413, cors);
  let parsed;
  try {
    parsed = JSON.parse(new TextDecoder().decode(rawBytes));
  } catch {
    return jsonResponse({ error: "Invalid JSON body" }, 400, cors);
  }

  const current = await loadInfraState(env.RELEASES_BUCKET);
  const validated = validateInfraUpdatePayload(parsed, current, auth.username);
  if (!validated.ok) return jsonResponse({ error: validated.error }, 400, cors);

  await env.RELEASES_BUCKET.put(
    INFRA_STATE_KEY,
    `${JSON.stringify(validated.value, null, 2)}\n`,
    {
      httpMetadata: {
        contentType: "application/json; charset=utf-8",
        cacheControl: "no-store",
      },
    },
  );
  console.log(JSON.stringify({
    event: "infra_state_updated",
    revision: validated.value.revision,
    by: auth.username,
    changes: validated.value.audit[0]?.changes || [],
  }));
  return jsonResponse({ ok: true, state: validated.value }, 200, cors);
}

const CORS_HEADERS = {
  "Access-Control-Allow-Origin": "*",
  "Access-Control-Expose-Headers": "ETag, Content-Length, Content-Range, Accept-Ranges",
};

function withCors(headers) {
  for (const [k, v] of Object.entries(CORS_HEADERS)) {
    headers.set(k, v);
  }
  return headers;
}

function jsonResponse(body, status = 200, extraHeaders = null) {
  const headers = new Headers({
    "Content-Type": "application/json; charset=utf-8",
    "Cache-Control": "no-store",
  });
  if (extraHeaders) {
    for (const [k, v] of Object.entries(extraHeaders)) headers.set(k, v);
  }
  return new Response(JSON.stringify(body), { status, headers });
}

function isPlainObject(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function etagMatches(header, etag) {
  if (!header || !etag) return false;
  const cleanTarget = etag.replace(/^W\//i, "").replace(/^"|"$/g, "");
  return header.split(",").some((part) => {
    const token = part.trim();
    if (token === "*") return true;
    return token.replace(/^W\//i, "").replace(/^"|"$/g, "") === cleanTarget;
  });
}

function getPublicBase(env, req) {
  const configured = typeof env.KIKULINK_UPDATE_BASE_URL === "string"
    ? env.KIKULINK_UPDATE_BASE_URL.trim().replace(/\/+$/, "")
    : "";
  if (configured.startsWith("https://")) return configured;
  return new URL(req.url).origin;
}

async function listAllReleaseTags(bucket) {
  const tags = [];
  let cursor;
  for (;;) {
    const res = await bucket.list({ delimiter: "/", cursor, limit: 1000 });
    for (const prefix of res.delimitedPrefixes || []) {
      const name = prefix.replace(/\/+$/, "");
      if (isReleaseTag(name)) tags.push(name);
    }
    if (!res.truncated || !res.cursor) break;
    cursor = res.cursor;
  }
  return releaseTagsFromListing(tags);
}

async function listAllObjects(bucket, prefix) {
  const objects = [];
  let cursor;
  for (;;) {
    const res = await bucket.list({ prefix, cursor, limit: 1000 });
    for (const obj of res.objects || []) objects.push(obj);
    if (!res.truncated || !res.cursor) break;
    cursor = res.cursor;
  }
  return objects;
}

async function downloadJson(bucket, key) {
  const obj = await bucket.get(key);
  if (!obj) return null;
  try {
    return await obj.json();
  } catch {
    return null;
  }
}

async function uploadJson(bucket, key, value) {
  const body = `${JSON.stringify(value, null, 2)}\n`;
  await bucket.put(key, body, {
    httpMetadata: {
      contentType: "application/json; charset=utf-8",
      cacheControl: cacheControlForKey(key),
    },
  });
}

async function claimNonce(bucket, timestamp, signature) {
  const digest = await crypto.subtle.digest(
    "SHA-256",
    new TextEncoder().encode(`${timestamp}.${signature}`),
  );
  const key = `nonces/${bytesToHex(digest)}`;
  try {
    const existing = await bucket.head(key);
    if (existing) return "replay";
    const stored = await bucket.put(key, new Uint8Array(0), {
      onlyIf: { etagDoesNotMatch: "*" },
      httpMetadata: { contentType: "application/octet-stream", cacheControl: "no-store" },
    });
    if (!stored) return "replay";
    return "ok";
  } catch (e) {
    if (/precondition|exists|412/i.test(String(e?.message || e))) return "replay";
    console.error(JSON.stringify({ event: "nonce_error", error: String(e?.message || e) }));
    return "unavailable";
  }
}

async function cleanupNonces(bucket) {
  try {
    const res = await bucket.list({ prefix: "nonces/", limit: 200 });
    const cutoff = Date.now() - NONCE_TTL_MS;
    const stale = (res.objects || [])
      .filter((obj) => obj.uploaded && obj.uploaded.getTime() < cutoff)
      .map((obj) => obj.key);
    if (stale.length > 0) await bucket.delete(stale);
  } catch {}
}

async function validateLatestManifest(bucket, tag, version, publicBase, expectedFiles) {
  const latestObj = await downloadJson(bucket, `${tag}/latest.json`);
  if (!latestObj) return jsonResponse({ error: `Failed to read ${tag}/latest.json` }, 400);
  if (!isPlainObject(latestObj)) return jsonResponse({ error: `${tag}/latest.json must be a JSON object` }, 400);
  if (typeof latestObj.version !== "string" || compareSemVer(latestObj.version, version) !== 0) {
    return jsonResponse(
      { error: `${tag}/latest.json version (${String(latestObj.version)}) does not match ${version}` },
      400,
    );
  }
  const platforms = isPlainObject(latestObj.platforms) ? latestObj.platforms : null;
  const entries = platforms ? Object.entries(platforms) : [];
  if (entries.length === 0) return jsonResponse({ error: `${tag}/latest.json has no platform entries` }, 400);
  for (const [plat, info] of entries) {
    if (!MANIFEST_PLATFORMS.includes(plat)) {
      return jsonResponse({ error: `${tag}/latest.json platform ${plat} is not a known Windows platform` }, 400);
    }
    const valid = validateManifestPlatform(plat, info, version, publicBase, tag, expectedFiles);
    if (!valid.ok) return jsonResponse({ error: `${tag}/latest.json ${valid.error}` }, 400);
  }
  return null;
}

async function rebuildReleaseIndex(bucket, publicBase, notesOverride = new Map()) {
  const existingNotes = new Map();
  const prevIndex = await downloadJson(bucket, RELEASE_INDEX_PATH);
  if (Array.isArray(prevIndex?.releases)) {
    for (const item of prevIndex.releases) {
      if (isPlainObject(item) && typeof item.tag === "string" && typeof item.notes === "string" && item.notes.trim()) {
        existingNotes.set(item.tag, sanitizeNotes(item.notes));
      }
    }
  }
  const tags = (await listAllReleaseTags(bucket)).slice(0, MAX_PRUNE_KEEP);
  const resolved = await Promise.all(
    tags.map(async (tag) => {
      const latestObj = await downloadJson(bucket, `${tag}/latest.json`);
      if (!latestObj) return null;
      const ver = typeof latestObj.version === "string" && parseSemVer(latestObj.version)
        ? latestObj.version.trim().replace(/^[vV]/, "")
        : tag.slice(1);
      const manifestNotes = typeof latestObj.notes === "string" && latestObj.notes.trim() ? latestObj.notes : "";
      const notes = sanitizeNotes(notesOverride.get(tag) || manifestNotes || existingNotes.get(tag) || "");
      const pubDate = typeof latestObj.pub_date === "string" && latestObj.pub_date.trim()
        ? latestObj.pub_date.trim()
        : undefined;
      return {
        version: ver,
        tag,
        channel: primaryChannelForVersion(ver),
        prerelease: isPrerelease(ver),
        ...(pubDate ? { pub_date: pubDate } : {}),
        manifest_url: `${publicBase}/${tag}/latest.json`,
        notes,
      };
    }),
  );
  const releases = sortReleaseIndexEntries(resolved.filter(Boolean));
  await uploadJson(bucket, RELEASE_INDEX_PATH, {
    generated_at: new Date().toISOString(),
    releases,
  });
  return { count: releases.length };
}

async function handleSign(ctx, payload) {
  const checked = validateReleaseFileList(payload.files, ctx.version, "files");
  if (!checked.ok) return jsonResponse({ error: checked.error }, 400);
  const exp = Math.floor(Date.now() / 1000) + MAX_UPLOAD_TICKET_TTL_SECONDS;
  const uploads = [];
  for (const name of checked.value) {
    const objectPath = `${ctx.tag}/${name}`;
    const contentType = contentTypeForFile(name);
    const cacheControl = cacheControlForKey(objectPath);
    const sig = await signUploadTicket(ctx.secret, { key: objectPath, exp, contentType, cacheControl });
    const params = new URLSearchParams({ key: objectPath, exp: String(exp), ct: contentType, cc: cacheControl, sig });
    uploads.push({
      name,
      path: objectPath,
      signedUrl: `${ctx.publicBase}/publish-release/upload?${params.toString()}`,
      contentType,
      cacheControl,
    });
  }
  return jsonResponse({ ok: true, bucket: ctx.bucketName, version: ctx.version, tag: ctx.tag, uploads });
}

async function handleUpload(req, env) {
  if (req.method !== "PUT") return jsonResponse({ error: "Method not allowed" }, 405);
  const url = new URL(req.url);
  const key = url.searchParams.get("key") || "";
  const exp = url.searchParams.get("exp") || "";
  const contentType = url.searchParams.get("ct") || "";
  const cacheControl = url.searchParams.get("cc") || "";
  const sig = url.searchParams.get("sig") || "";
  const auth = await verifyUploadTicket(env.KIKULINK_PUBLISH_TOKEN || "", { key, exp, contentType, cacheControl, sig });
  if (!auth.ok) return jsonResponse({ error: auth.error }, auth.status);
  if (!req.body) return jsonResponse({ error: "Missing upload body" }, 400);
  const rawContentLength = req.headers.get("content-length");
  if (rawContentLength === null || !/^\d+$/.test(rawContentLength.trim())) {
    return jsonResponse({ error: "Content-Length header is required" }, 411);
  }
  const contentLength = Number.parseInt(rawContentLength.trim(), 10);
  if (!Number.isSafeInteger(contentLength) || contentLength < 0) {
    return jsonResponse({ error: "Invalid Content-Length header" }, 400);
  }
  if (contentLength > MAX_HASH_VERIFY_BYTES) {
    return jsonResponse({ error: `Upload size ${contentLength} bytes exceeds ${MAX_HASH_VERIFY_BYTES} byte limit` }, 413);
  }
  await env.RELEASES_BUCKET.put(key, req.body, {
    httpMetadata: {
      contentType,
      cacheControl,
    },
  });
  return jsonResponse({ ok: true, key });
}

async function handlePromote(ctx, payload) {
  const checked = validateReleaseFileList(payload.expectedFiles, ctx.version, "expectedFiles");
  if (!checked.ok) return jsonResponse({ error: checked.error }, 400);
  const expectedFiles = checked.value;
  if (!expectedFiles.includes("latest.json")) {
    return jsonResponse({ error: `Cannot promote ${ctx.tag}: expectedFiles must include latest.json` }, 400);
  }
  const binding = parseExpectedBinding(payload.expectedHashes, payload.expectedSizes, expectedFiles);
  if (!binding.ok) return jsonResponse({ error: binding.error }, 400);
  const listed = await listAllObjects(ctx.bucket, `${ctx.tag}/`);
  const byName = new Map(listed.map((entry) => [entry.key.slice(ctx.tag.length + 1), entry]));
  const missing = expectedFiles.filter((name) => !byName.has(name));
  if (missing.length > 0) {
    return jsonResponse({ error: `Cannot promote ${ctx.tag}: missing uploaded file(s): ${missing.join(", ")}` }, 409);
  }
  const mismatched = [];
  for (const name of expectedFiles) {
    const expectedSize = binding.value.sizes.get(name) ?? 0;
    const listedSize = byName.get(name)?.size;
    if (listedSize !== expectedSize) {
      mismatched.push(`${name} (size)`);
      continue;
    }
    if (expectedSize > MAX_HASH_VERIFY_BYTES) {
      return jsonResponse({ error: `Cannot verify ${name}: ${expectedSize} bytes exceeds limit` }, 413);
    }
    const obj = await ctx.bucket.get(`${ctx.tag}/${name}`);
    if (!obj || !obj.body) return jsonResponse({ error: `Failed to read ${name} for hash verification` }, 500);
    let actualHex;
    if (typeof crypto.DigestStream === "function") {
      const digestStream = new crypto.DigestStream("SHA-256");
      await obj.body.pipeTo(digestStream);
      actualHex = bytesToHex(await digestStream.digest);
    } else {
      const bytes = await obj.arrayBuffer();
      if (bytes.byteLength !== expectedSize) {
        mismatched.push(`${name} (size)`);
        continue;
      }
      const digest = await crypto.subtle.digest("SHA-256", bytes);
      actualHex = bytesToHex(digest);
    }
    if (actualHex !== binding.value.hashes.get(name)) {
      mismatched.push(`${name} (sha256)`);
    }
  }
  if (mismatched.length > 0) {
    return jsonResponse(
      { error: `Cannot promote ${ctx.tag}: uploaded objects do not match the binding: ${mismatched.join(", ")}` },
      409,
    );
  }
  const invalidResp = await validateLatestManifest(ctx.bucket, ctx.tag, ctx.version, ctx.publicBase, new Set(expectedFiles));
  if (invalidResp) return invalidResp;

  const manifestUrl = `${ctx.publicBase}/${ctx.tag}/latest.json`;
  const cleanNotes = sanitizeNotes(payload.notes);
  const channelManifest = {
    version: ctx.version,
    tag: ctx.tag,
    url: manifestUrl,
    manifest_url: manifestUrl,
    prerelease: isPrerelease(ctx.version),
    notes: cleanNotes,
  };
  const forceChannels = payload.forceChannels === true;
  const updatedChannels = [];
  const skippedChannels = [];
  const plannedUpdates = [];

  for (const ch of channelsForVersion(ctx.version)) {
    const path = `channels/${ch}.json`;
    const previousObj = await ctx.bucket.get(path);
    const previous = previousObj ? new Uint8Array(await previousObj.arrayBuffer()) : null;
    let existing = null;
    if (previous) {
      try {
        existing = JSON.parse(new TextDecoder().decode(previous));
      } catch {}
    }
    if (!forceChannels && typeof existing?.version === "string" && compareSemVer(ctx.version, existing.version) < 0) {
      skippedChannels.push({ channel: ch, currentVersion: existing.version });
      continue;
    }
    plannedUpdates.push({ channel: ch, path, previous });
  }

  const attemptedUpdates = [];
  for (const planned of plannedUpdates) {
    attemptedUpdates.push(planned);
    try {
      await uploadJson(ctx.bucket, planned.path, channelManifest);
    } catch (e) {
      const rollbackErrors = [];
      const rolledBackChannels = [];
      for (const attempted of [...attemptedUpdates].reverse()) {
        try {
          if (attempted.previous === null) {
            await ctx.bucket.delete(attempted.path);
          } else {
            await ctx.bucket.put(attempted.path, attempted.previous, {
              httpMetadata: {
                contentType: "application/json; charset=utf-8",
                cacheControl: cacheControlForKey(attempted.path),
              },
            });
          }
          rolledBackChannels.push(attempted.channel);
        } catch (re) {
          rollbackErrors.push(`${attempted.path}: ${String(re?.message || re)}`);
        }
      }
      return jsonResponse({
        error: `Failed to update ${planned.path}: ${String(e?.message || e)}`,
        rollbackAttemptedChannels: attemptedUpdates.map((item) => item.channel),
        rolledBackChannels,
        ...(rollbackErrors.length > 0 ? { rollbackErrors } : {}),
      }, 500);
    }
    updatedChannels.push(planned.channel);
  }

  const indexResult = await rebuildReleaseIndex(ctx.bucket, ctx.publicBase, new Map([[ctx.tag, cleanNotes]]));
  return jsonResponse({
    ok: true,
    version: ctx.version,
    tag: ctx.tag,
    manifestUrl,
    updatedChannels,
    skippedChannels,
    releaseIndexUrl: `${ctx.publicBase}/${RELEASE_INDEX_PATH}`,
    releaseIndexCount: indexResult.count,
  });
}

async function handlePrune(ctx, payload) {
  const keep = typeof payload.keep === "number" ? payload.keep : Number.NaN;
  if (!Number.isInteger(keep) || keep < 1 || keep > MAX_PRUNE_KEEP) {
    return jsonResponse({ error: `keep must be an integer between 1 and ${MAX_PRUNE_KEEP}` }, 400);
  }
  const tags = await listAllReleaseTags(ctx.bucket);
  const protectedTags = new Set([ctx.tag]);
  const channelPointers = await Promise.all(
    ALL_CHANNELS.map((ch) => downloadJson(ctx.bucket, `channels/${ch}.json`)),
  );
  for (const manifest of channelPointers) {
    if (typeof manifest?.tag === "string" && isReleaseTag(manifest.tag)) {
      protectedTags.add(manifest.tag);
    }
  }
  const deleteTags = selectTagsToDelete(tags, keep, [...protectedTags]);
  const deletedTags = [];
  const failedTags = [];
  let deletedFiles = 0;

  for (const oldTag of deleteTags) {
    try {
      const listed = await listAllObjects(ctx.bucket, `${oldTag}/`);
      const keys = listed.map((obj) => obj.key);
      for (let i = 0; i < keys.length; i += DELETE_BATCH_SIZE) {
        const chunk = keys.slice(i, i + DELETE_BATCH_SIZE);
        await ctx.bucket.delete(chunk);
        deletedFiles += chunk.length;
      }
      deletedTags.push(oldTag);
    } catch (e) {
      failedTags.push({ tag: oldTag, error: String(e?.message || e) });
    }
  }

  const indexResult = await rebuildReleaseIndex(ctx.bucket, ctx.publicBase);
  return jsonResponse({
    ok: failedTags.length === 0,
    keptTags: tags.filter((t) => !deletedTags.includes(t)),
    protectedTags: [...protectedTags].filter(isReleaseTag),
    deletedTags,
    deletedFiles,
    failedTags,
    releaseIndexCount: indexResult.count,
  });
}

async function handlePublicRead(req, env, ctx) {
  const url = new URL(req.url);
  let key;
  try {
    key = decodeURIComponent(url.pathname.slice(1));
  } catch {
    return jsonResponse({ error: "Invalid path encoding" }, 400);
  }
  if (!key) {
    return jsonResponse({
      service: "kikulink-releases",
      channels: `${getPublicBase(env, req)}/channels/releases.json`,
    }, 200, CORS_HEADERS);
  }
  if (!isSafePublicKey(key)) return jsonResponse({ error: "Not found" }, 404, CORS_HEADERS);

  const head = await env.RELEASES_BUCKET.head(key);
  if (!head) return jsonResponse({ error: "not_found" }, 404, CORS_HEADERS);

  const headers = new Headers();
  head.writeHttpMetadata(headers);
  if (!headers.get("Content-Type")) headers.set("Content-Type", contentTypeForFile(key));
  headers.set("Cache-Control", cacheControlForKey(key));
  headers.set("ETag", head.httpEtag);
  headers.set("Accept-Ranges", "bytes");
  headers.set("X-Content-Type-Options", "nosniff");
  withCors(headers);

  const ifNoneMatch = req.headers.get("If-None-Match");
  if (ifNoneMatch && etagMatches(ifNoneMatch, head.httpEtag)) {
    return new Response(null, { status: 304, headers });
  }

  const rangeHeader = req.headers.get("Range");
  if (req.method === "HEAD") {
    headers.set("Content-Length", String(head.size));
    return new Response(null, { status: 200, headers });
  }

  if (rangeHeader) {
    const parsedRange = parseRangeHeader(rangeHeader, head.size);
    if (parsedRange?.invalid) {
      headers.set("Content-Range", `bytes */${head.size}`);
      return new Response(null, { status: 416, headers });
    }
    if (parsedRange) {
      const ranged = await env.RELEASES_BUCKET.get(key, {
        range: { offset: parsedRange.offset, length: parsedRange.length },
      });
      if (!ranged || !ranged.body) return jsonResponse({ error: "not_found" }, 404);
      headers.set("Content-Range", `bytes ${parsedRange.start}-${parsedRange.end}/${head.size}`);
      headers.set("Content-Length", String(parsedRange.length));
      return new Response(ranged.body, { status: 206, headers });
    }
  }

  const obj = await env.RELEASES_BUCKET.get(key);
  if (!obj || !obj.body) return jsonResponse({ error: "not_found" }, 404);
  headers.set("Content-Length", String(obj.size));
  return new Response(obj.body, { status: 200, headers });
}

export default {
  async fetch(req, env, ctx) {
    const url = new URL(req.url);
    if (url.pathname === "/infra/active.json") {
      if (req.method === "OPTIONS") {
        return new Response(null, {
          status: 204,
          headers: { ...CORS_HEADERS, "Access-Control-Allow-Methods": "GET, HEAD, OPTIONS", "Access-Control-Max-Age": "86400" },
        });
      }
      if (req.method === "GET" || req.method === "HEAD") {
        const resp = await handlePublicInfra(req, env);
        return req.method === "HEAD" ? new Response(null, { status: resp.status, headers: resp.headers }) : resp;
      }
      return jsonResponse({ error: "Method not allowed" }, 405, CORS_HEADERS);
    }
    if (url.pathname === "/admin/infra") {
      return handleAdminInfra(req, env);
    }
    if (url.pathname === "/admin/infra/probe") {
      return handleAdminInfraProbe(req, env);
    }
    if (url.pathname === "/publish-release/upload") {
      return handleUpload(req, env);
    }
    if (url.pathname === "/publish-release") {
      if (req.method !== "POST") return jsonResponse({ error: "Method not allowed" }, 405);
      const secret = env.KIKULINK_PUBLISH_TOKEN || "";
      const rawBytes = await readBodyLimited(req, MAX_BODY_BYTES);
      if (!rawBytes) return jsonResponse({ error: "Payload too large" }, 413);
      const rawBody = new TextDecoder().decode(rawBytes);
      const tsHeader = req.headers.get("x-publish-timestamp");
      const sigHeader = req.headers.get("x-publish-signature");
      const auth = await verifySignedRequest(secret, tsHeader, sigHeader, rawBody);
      if (!auth.ok) return jsonResponse({ error: auth.error }, auth.status);

      let parsed;
      try {
        parsed = JSON.parse(rawBody);
      } catch {
        return jsonResponse({ error: "Invalid JSON body" }, 400);
      }
      if (!isPlainObject(parsed)) return jsonResponse({ error: "Request body must be a JSON object" }, 400);
      const vt = validateVersionAndTag(parsed.version, parsed.tag);
      if (!vt.ok) return jsonResponse({ error: vt.error }, 400);

      const nonce = await claimNonce(env.RELEASES_BUCKET, tsHeader ?? "", sigHeader ?? "");
      if (nonce === "replay") return jsonResponse({ error: "Replay refused" }, 401);
      if (nonce === "unavailable") return jsonResponse({ error: "Replay protection unavailable" }, 503);
      ctx.waitUntil(cleanupNonces(env.RELEASES_BUCKET));

      const opCtx = {
        bucket: env.RELEASES_BUCKET,
        bucketName: env.KIKULINK_RELEASE_BUCKET || "kikulink-releases",
        publicBase: getPublicBase(env, req),
        secret,
        version: vt.value.version,
        tag: vt.value.tag,
      };
      switch (parsed.action) {
        case "sign":
          return handleSign(opCtx, parsed);
        case "promote":
          return handlePromote(opCtx, parsed);
        case "prune":
          return handlePrune(opCtx, parsed);
        default:
          return jsonResponse({ error: `Unknown action: ${String(parsed.action)}` }, 400);
      }
    }
    if (req.method === "OPTIONS") {
      return new Response(null, {
        status: 204,
        headers: {
          ...CORS_HEADERS,
          "Access-Control-Allow-Methods": "GET, HEAD, OPTIONS",
          "Access-Control-Allow-Headers": "Range, If-None-Match, Content-Type",
          "Access-Control-Max-Age": "86400",
        },
      });
    }
    if (req.method === "GET" || req.method === "HEAD") {
      return handlePublicRead(req, env, ctx);
    }
    return jsonResponse({ error: "Method not allowed" }, 405);
  },
};
