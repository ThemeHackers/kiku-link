import {
  ALL_CHANNELS,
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

function jsonResponse(body, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      "Content-Type": "application/json; charset=utf-8",
      "Cache-Control": "no-store",
    },
  });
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
  const contentLength = Number(req.headers.get("content-length") || NaN);
  const body = Number.isSafeInteger(contentLength) && contentLength >= 0
    ? req.body
    : await req.arrayBuffer();
  await env.RELEASES_BUCKET.put(key, body, {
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
    });
  }
  if (!isSafePublicKey(key)) return jsonResponse({ error: "Not found" }, 404);

  const head = await env.RELEASES_BUCKET.head(key);
  if (!head) return jsonResponse({ error: "not_found" }, 404);

  const headers = new Headers();
  head.writeHttpMetadata(headers);
  if (!headers.get("Content-Type")) headers.set("Content-Type", contentTypeForFile(key));
  headers.set("Cache-Control", cacheControlForKey(key));
  headers.set("ETag", head.httpEtag);
  headers.set("Accept-Ranges", "bytes");
  headers.set("X-Content-Type-Options", "nosniff");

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
    if (req.method === "GET" || req.method === "HEAD") {
      return handlePublicRead(req, env, ctx);
    }
    return jsonResponse({ error: "Method not allowed" }, 405);
  },
};
