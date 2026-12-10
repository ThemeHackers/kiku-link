import { createClient, type SupabaseClient } from "npm:@supabase/supabase-js";
import {
  ALL_CHANNELS,
  MANIFEST_PLATFORMS,
  MAX_PRUNE_KEEP,
  type ReleaseIndexEntry,
  cacheControlSecondsForFile,
  channelsForVersion,
  compareSemVer,
  contentTypeForFile,
  isPrerelease,
  isReleaseTag,
  manifestPlatformFile,
  parseExpectedBinding,
  parseSemVer,
  primaryChannelForVersion,
  releaseTagsFromListing,
  sanitizeNotes,
  selectTagsToDelete,
  sortReleaseIndexEntries,
  validateReleaseFileList,
  validateVersionAndTag,
  verifySignedRequest,
} from "./logic.ts";

const DEFAULT_BUCKET = "kikulink-releases";
const RELEASE_INDEX_PATH = "channels/releases.json";
const MAX_BODY_BYTES = 65_536;
/// Objects above this size are bound at promote by size only (the
/// in-app updater minisign-verifies the big installer itself); the
/// manifest and other small objects are hash-verified here
const HASH_VERIFY_MAX_BYTES = 2 * 1024 * 1024;
const CHANNEL_CACHE_SECONDS = "60";
const REMOVE_BATCH_SIZE = 100;

type StorageBucket = ReturnType<SupabaseClient["storage"]["from"]>;

interface EnvConfig {
  supabaseUrl: string;
  serviceRoleKey: string;
  publishToken: string;
  bucket: string;
  publicBase: string;
}

interface ActionContext {
  env: EnvConfig;
  storage: StorageBucket;
  version: string;
  tag: string;
}

interface LatestManifest {
  version?: unknown;
  pub_date?: unknown;
  notes?: unknown;
  platforms?: Record<string, { url?: unknown; signature?: unknown }>;
}

const textEncoder = new TextEncoder();

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      "Content-Type": "application/json; charset=utf-8",
      "Cache-Control": "no-store",
    },
  });
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function loadEnv(): EnvConfig | null {
  const supabaseUrl = Deno.env.get("SUPABASE_URL")?.replace(/\/+$/, "");
  const serviceRoleKey = Deno.env.get("SUPABASE_SERVICE_ROLE_KEY");
  if (!supabaseUrl || !serviceRoleKey) return null;

  const bucket = (Deno.env.get("KIKULINK_RELEASE_BUCKET") ?? DEFAULT_BUCKET).trim();
  const publicBase = (
    Deno.env.get("KIKULINK_UPDATE_BASE_URL") ??
    `${supabaseUrl}/storage/v1/object/public/${bucket}`
  ).replace(/\/+$/, "");

  return {
    supabaseUrl,
    serviceRoleKey,
    publishToken: Deno.env.get("KIKULINK_PUBLISH_TOKEN") ?? "",
    bucket,
    publicBase,
  };
}

async function downloadJson<T>(storage: StorageBucket, path: string): Promise<T | null> {
  const { data: blob } = await storage.download(path);
  if (!blob) return null;
  try {
    return JSON.parse(await blob.text()) as T;
  } catch {
    return null;
  }
}

async function uploadJson(
  storage: StorageBucket,
  path: string,
  value: unknown,
  cacheControl = CHANNEL_CACHE_SECONDS,
): Promise<string | null> {
  const body = `${JSON.stringify(value, null, 2)}\n`;
  const { error } = await storage.upload(path, textEncoder.encode(body), {
    contentType: "application/json",
    cacheControl,
    upsert: true,
  });
  return error ? error.message : null;
}

async function validateLatestManifest(
  storage: StorageBucket,
  tag: string,
  version: string,
  publicBase: string,
  expectedFiles: ReadonlySet<string>,
): Promise<Response | null> {
  const { data: blob, error: dlErr } = await storage.download(`${tag}/latest.json`);
  if (dlErr || !blob) {
    return jsonResponse({ error: `Failed to read ${tag}/latest.json: ${dlErr?.message ?? "unknown"}` }, 500);
  }

  let latestObj: LatestManifest;
  try {
    const parsed = JSON.parse(await blob.text());
    if (!isPlainObject(parsed)) {
      return jsonResponse({ error: `${tag}/latest.json must be a JSON object` }, 400);
    }
    latestObj = parsed as LatestManifest;
  } catch {
    return jsonResponse({ error: `${tag}/latest.json is not valid JSON` }, 400);
  }

  if (typeof latestObj.version !== "string" || compareSemVer(latestObj.version, version) !== 0) {
    return jsonResponse(
      { error: `${tag}/latest.json version (${String(latestObj.version)}) does not match ${version}` },
      400,
    );
  }

  const platforms = isPlainObject(latestObj.platforms) ? latestObj.platforms : null;
  const entries = platforms ? Object.entries(platforms) : [];
  if (entries.length === 0) {
    return jsonResponse({ error: `${tag}/latest.json has no platform entries` }, 400);
  }

  const expectedPrefix = `${publicBase}/${tag}/`;
  for (const [plat, info] of entries) {
    if (!(MANIFEST_PLATFORMS as readonly string[]).includes(plat)) {
      return jsonResponse({ error: `${tag}/latest.json platform ${plat} is not a known Windows platform` }, 400);
    }
    const file = typeof info?.url === "string" ? manifestPlatformFile(info.url, publicBase, tag) : null;
    if (!file) {
      return jsonResponse(
        { error: `${tag}/latest.json platform ${plat} url must be a single file under ${expectedPrefix}` },
        400,
      );
    }
    if (!expectedFiles.has(file)) {
      return jsonResponse(
        { error: `${tag}/latest.json platform ${plat} points at ${file}, which is not among the promoted files` },
        400,
      );
    }
    if (typeof info?.signature !== "string" || info.signature.trim().length === 0) {
      return jsonResponse({ error: `${tag}/latest.json platform ${plat} has no signature` }, 400);
    }
  }
  return null;
}

async function rebuildReleaseIndex(
  storage: StorageBucket,
  bucket: string,
  publicBase: string,
  notesOverride: ReadonlyMap<string, string> = new Map(),
): Promise<{ count: number; error?: string }> {

  const existingNotes = new Map<string, string>();
  const prevIndex = await downloadJson<{ releases?: unknown }>(storage, RELEASE_INDEX_PATH);
  if (Array.isArray(prevIndex?.releases)) {
    for (const item of prevIndex.releases) {
      if (isPlainObject(item) && typeof item.tag === "string" && typeof item.notes === "string" && item.notes.trim()) {
        existingNotes.set(item.tag, sanitizeNotes(item.notes));
      }
    }
  }

  const { data: rootEntries, error: rootErr } = await storage.list("", { limit: 1000 });
  if (rootErr) {
    return { count: 0, error: `Failed to list bucket ${bucket}: ${rootErr.message}` };
  }

  const tags = releaseTagsFromListing((rootEntries ?? []).map((entry) => entry.name)).slice(0, MAX_PRUNE_KEEP);
  const resolved = await Promise.all(
    tags.map(async (tag): Promise<ReleaseIndexEntry | null> => {
      const latestObj = await downloadJson<LatestManifest>(storage, `${tag}/latest.json`);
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

  const releases = sortReleaseIndexEntries(resolved.filter((item): item is ReleaseIndexEntry => item !== null));
  const upErr = await uploadJson(storage, RELEASE_INDEX_PATH, {
    generated_at: new Date().toISOString(),
    releases,
  });
  if (upErr) {
    return { count: releases.length, error: `Failed to update ${RELEASE_INDEX_PATH}: ${upErr}` };
  }
  return { count: releases.length };
}

async function handleSign(ctx: ActionContext, payload: Record<string, unknown>): Promise<Response> {
  const checked = validateReleaseFileList(payload.files, ctx.version, "files");
  if (!checked.ok) {
    return jsonResponse({ error: checked.error }, 400);
  }

  const uploads = [];
  for (const name of checked.value) {
    const objectPath = `${ctx.tag}/${name}`;
    const { data, error } = await ctx.storage.createSignedUploadUrl(objectPath, { upsert: true });
    if (error || !data?.signedUrl) {
      return jsonResponse(
        { error: `Failed to create signed upload URL for ${objectPath}: ${error?.message ?? "unknown"}` },
        500,
      );
    }
    const signedUrl = data.signedUrl.startsWith("http")
      ? data.signedUrl
      : new URL(data.signedUrl, `${ctx.env.supabaseUrl}/storage/v1/`).toString();
    uploads.push({
      name,
      path: objectPath,
      signedUrl,
      token: data.token,
      contentType: contentTypeForFile(name),
      cacheControl: `max-age=${cacheControlSecondsForFile(name)}`,
    });
  }

  return jsonResponse({ ok: true, bucket: ctx.env.bucket, version: ctx.version, tag: ctx.tag, uploads });
}

async function handlePromote(ctx: ActionContext, payload: Record<string, unknown>): Promise<Response> {
  const checked = validateReleaseFileList(payload.expectedFiles, ctx.version, "expectedFiles");
  if (!checked.ok) {
    return jsonResponse({ error: checked.error }, 400);
  }
  const expectedFiles = checked.value;


  // The manifest is part of what is promoted: always, never skipped
  if (!expectedFiles.includes("latest.json")) {
    return jsonResponse({ error: `Cannot promote ${ctx.tag}: expectedFiles must include latest.json` }, 400);
  }
  // What was uploaded is bound by hash and size, so a tampered or
  // stale object cannot be promoted under a good manifest (or the
  // reverse): promotion blesses exactly the bytes the publisher sent
  const binding = parseExpectedBinding(payload.expectedHashes, payload.expectedSizes, expectedFiles);
  if (!binding.ok) {
    return jsonResponse({ error: binding.error }, 400);
  }

  const { data: listed, error: listErr } = await ctx.storage.list(ctx.tag, { limit: 100 });
  if (listErr) {
    return jsonResponse({ error: `Failed to verify uploaded files: ${listErr.message}` }, 500);
  }
  const byName = new Map((listed ?? []).map((entry) => [entry.name, entry] as const));
  const missing = expectedFiles.filter((name) => !byName.has(name));
  if (missing.length > 0) {
    return jsonResponse(
      { error: `Cannot promote ${ctx.tag}: missing uploaded file(s): ${missing.join(", ")}` },
      409,
    );
  }

  const mismatched: string[] = [];
  for (const name of expectedFiles) {
    const listedSize = (byName.get(name)?.metadata as { size?: unknown } | undefined)?.size;
    if (typeof listedSize === "number" && listedSize !== binding.value.sizes.get(name)) {
      mismatched.push(`${name} (size)`);
    }
  }
  for (const name of expectedFiles) {
    const expectedSize = binding.value.sizes.get(name) ?? 0;
    if (expectedSize > HASH_VERIFY_MAX_BYTES) continue; // bound by size above
    const { data: blob, error: dlErr } = await ctx.storage.download(`${ctx.tag}/${name}`);
    if (dlErr || !blob) {
      return jsonResponse(
        { error: `Failed to read ${name} for hash verification: ${dlErr?.message ?? "unknown"}` },
        500,
      );
    }
    const bytes = await blob.arrayBuffer();
    if (bytes.byteLength !== expectedSize) {
      mismatched.push(`${name} (size)`);
      continue;
    }
    const digest = await crypto.subtle.digest("SHA-256", bytes);
    const hex = Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("");
    if (hex !== binding.value.hashes.get(name)) {
      mismatched.push(`${name} (sha256)`);
    }
  }
  if (mismatched.length > 0) {
    return jsonResponse(
      { error: `Cannot promote ${ctx.tag}: uploaded objects do not match the binding: ${mismatched.join(", ")}` },
      409,
    );
  }

  const invalidResp = await validateLatestManifest(
    ctx.storage,
    ctx.tag,
    ctx.version,
    ctx.env.publicBase,
    new Set(expectedFiles),
  );
  if (invalidResp) return invalidResp;


  const manifestUrl = `${ctx.env.publicBase}/${ctx.tag}/latest.json`;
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
  const updatedChannels: string[] = [];
  const skippedChannels: Array<{ channel: string; currentVersion: string }> = [];
  const plannedUpdates: Array<{ channel: string; path: string; previous: Uint8Array | null }> = [];

  for (const ch of channelsForVersion(ctx.version)) {
    const path = `channels/${ch}.json`;
    const { data: previousBlob, error: snapshotError } = await ctx.storage.download(path);
    if (snapshotError && snapshotError.statusCode !== "404") {
      return jsonResponse({ error: `Failed to snapshot ${path}: ${snapshotError.message}` }, 500);
    }

    const previous = previousBlob ? new Uint8Array(await previousBlob.arrayBuffer()) : null;
    let existing: { version?: unknown } | null = null;
    if (previous) {
      try {
        existing = JSON.parse(new TextDecoder().decode(previous)) as { version?: unknown };
      } catch {
      }
    }
    if (!forceChannels && typeof existing?.version === "string" && compareSemVer(ctx.version, existing.version) < 0) {
      skippedChannels.push({ channel: ch, currentVersion: existing.version });
      continue;
    }
    plannedUpdates.push({ channel: ch, path, previous });
  }

  const attemptedUpdates: typeof plannedUpdates = [];
  for (const planned of plannedUpdates) {
    attemptedUpdates.push(planned);
    const upErr = await uploadJson(ctx.storage, planned.path, channelManifest);
    if (upErr) {
      const rollbackErrors: string[] = [];
      const rolledBackChannels: string[] = [];
      for (const attempted of [...attemptedUpdates].reverse()) {
        const rollbackErr = attempted.previous === null
          ? (await ctx.storage.remove([attempted.path])).error?.message ?? null
          : (await ctx.storage.upload(attempted.path, attempted.previous, {
            contentType: "application/json",
            cacheControl: CHANNEL_CACHE_SECONDS,
            upsert: true,
          })).error?.message ?? null;
        if (rollbackErr) rollbackErrors.push(`${attempted.path}: ${rollbackErr}`);
        else rolledBackChannels.push(attempted.channel);
      }
      return jsonResponse({
        error: `Failed to update ${planned.path}: ${upErr}`,
        rollbackAttemptedChannels: attemptedUpdates.map((item) => item.channel),
        rolledBackChannels,
        ...(rollbackErrors.length > 0 ? { rollbackErrors } : {}),
      }, 500);
    }
    updatedChannels.push(planned.channel);
  }

  const indexResult = await rebuildReleaseIndex(
    ctx.storage,
    ctx.env.bucket,
    ctx.env.publicBase,
    new Map([[ctx.tag, cleanNotes]]),
  );

  return jsonResponse({
    ok: true,
    version: ctx.version,
    tag: ctx.tag,
    manifestUrl,
    updatedChannels,
    skippedChannels,
    releaseIndexUrl: `${ctx.env.publicBase}/${RELEASE_INDEX_PATH}`,
    releaseIndexCount: indexResult.count,
    ...(indexResult.error ? { releaseIndexError: indexResult.error } : {}),
  });
}

async function handlePrune(ctx: ActionContext, payload: Record<string, unknown>): Promise<Response> {
  const keep = typeof payload.keep === "number" ? payload.keep : Number.NaN;
  if (!Number.isInteger(keep) || keep < 1 || keep > MAX_PRUNE_KEEP) {
    return jsonResponse({ error: `keep must be an integer between 1 and ${MAX_PRUNE_KEEP}` }, 400);
  }

  const { data: rootEntries, error: rootErr } = await ctx.storage.list("", { limit: 1000 });
  if (rootErr) {
    return jsonResponse({ error: `Failed to list bucket ${ctx.env.bucket}: ${rootErr.message}` }, 500);
  }
  const tags = releaseTagsFromListing((rootEntries ?? []).map((entry) => entry.name));


  const protectedTags = new Set<string>([ctx.tag]);
  const channelPointers = await Promise.all(
    ALL_CHANNELS.map((ch) => downloadJson<{ tag?: unknown }>(ctx.storage, `channels/${ch}.json`)),
  );
  for (const manifest of channelPointers) {
    if (typeof manifest?.tag === "string" && isReleaseTag(manifest.tag)) {
      protectedTags.add(manifest.tag);
    }
  }

  const deleteTags = selectTagsToDelete(tags, keep, [...protectedTags]);
  const deletedTags: string[] = [];
  const failedTags: Array<{ tag: string; error: string }> = [];
  let deletedFiles = 0;

  for (const oldTag of deleteTags) {
    const { data: listed, error: listErr } = await ctx.storage.list(oldTag, { limit: 1000 });
    if (listErr) {
      failedTags.push({ tag: oldTag, error: listErr.message });
      continue;
    }
    const paths = (listed ?? []).map((entry) => `${oldTag}/${entry.name}`);
    let failed = false;
    for (let i = 0; i < paths.length; i += REMOVE_BATCH_SIZE) {
      const chunk = paths.slice(i, i + REMOVE_BATCH_SIZE);
      const { error: rmErr } = await ctx.storage.remove(chunk);
      if (rmErr) {
        failedTags.push({ tag: oldTag, error: rmErr.message });
        failed = true;
        break;
      }
      deletedFiles += chunk.length;
    }
    if (!failed) deletedTags.push(oldTag);
  }

  const indexResult = await rebuildReleaseIndex(ctx.storage, ctx.env.bucket, ctx.env.publicBase);

  return jsonResponse({
    ok: failedTags.length === 0,
    keptTags: tags.filter((candidate) => !deletedTags.includes(candidate)),
    protectedTags: [...protectedTags].filter(isReleaseTag),
    deletedTags,
    deletedFiles,
    failedTags,
    releaseIndexCount: indexResult.count,
    ...(indexResult.error ? { releaseIndexError: indexResult.error } : {}),
  });
}

/// One signed request, once: its (timestamp, signature) pair is
/// claimed as a create-only object under nonces/, so a captured
/// request replayed inside the clock-skew window is refused the
/// second time. An infra failure of the store fails open (the HMAC
/// and the short window still apply); an already-claimed nonce is a
/// replay however it is spelled by the storage layer
async function claimNonce(storage: StorageBucket, timestamp: string, signature: string): Promise<boolean> {
  const digest = await crypto.subtle.digest("SHA-256", textEncoder.encode(`${timestamp}.${signature}`));
  const hex = Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("");
  const { error } = await storage.upload(`nonces/${hex}`, new Uint8Array(0), {
    upsert: false,
    contentType: "application/octet-stream",
  });
  if (!error) return true;
  if (/exists/i.test(error.message)) return false;
  console.warn(`nonce store unavailable (${error.message}); continuing without replay protection`);
  return true;
}

/// Best-effort: drop nonce objects older than the replay window (plus
/// margin) so the prefix does not grow forever
async function cleanupNonces(storage: StorageBucket): Promise<void> {
  try {
    const { data } = await storage.list("nonces", { limit: 1000 });
    const cutoff = Date.now() - 10 * 60 * 1000;
    const stale = (data ?? [])
      .filter((entry) => entry.created_at && Date.parse(entry.created_at) < cutoff)
      .map((entry) => `nonces/${entry.name}`)
      .slice(0, 200);
    if (stale.length > 0) await storage.remove(stale);
  } catch {
    // best effort only
  }
}

Deno.serve(async (req: Request): Promise<Response> => {
  if (req.method !== "POST") {
    return jsonResponse({ error: "Method not allowed" }, 405);
  }

  const env = loadEnv();
  if (!env) {
    return jsonResponse({ error: "Supabase server environment is not configured" }, 500);
  }

  const rawBody = await req.text();
  if (rawBody.length > MAX_BODY_BYTES) {
    return jsonResponse({ error: "Payload too large" }, 413);
  }

  const tsHeader = req.headers.get("x-publish-timestamp");
  const sigHeader = req.headers.get("x-publish-signature");
  const auth = await verifySignedRequest(env.publishToken, tsHeader, sigHeader, rawBody);
  if (!auth.ok) {
    return jsonResponse({ error: auth.error }, auth.status);
  }

  let parsed: unknown;
  try {
    parsed = JSON.parse(rawBody);
  } catch {
    return jsonResponse({ error: "Invalid JSON body" }, 400);
  }
  if (!isPlainObject(parsed)) {
    return jsonResponse({ error: "Request body must be a JSON object" }, 400);
  }

  const vt = validateVersionAndTag(parsed.version, parsed.tag);
  if (!vt.ok) {
    return jsonResponse({ error: vt.error }, 400);
  }

  const supabase = createClient(env.supabaseUrl, env.serviceRoleKey, {
    auth: { persistSession: false, autoRefreshToken: false },
  });
  const ctx: ActionContext = {
    env,
    storage: supabase.storage.from(env.bucket),
    version: vt.value.version,
    tag: vt.value.tag,
  };

  if (!(await claimNonce(ctx.storage, tsHeader ?? "", sigHeader ?? ""))) {
    return jsonResponse({ error: "This signed request was already processed (replay refused)" }, 401);
  }
  await cleanupNonces(ctx.storage);

  switch (parsed.action) {
    case "sign":
      return await handleSign(ctx, parsed);
    case "promote":
      return await handlePromote(ctx, parsed);
    case "prune":
      return await handlePrune(ctx, parsed);
    default:
      return jsonResponse({ error: `Unknown action: ${String(parsed.action)}` }, 400);
  }
});
