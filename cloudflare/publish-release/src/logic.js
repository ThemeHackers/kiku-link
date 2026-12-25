export const MAX_CLOCK_SKEW_SECONDS = 120;
export const MAX_FILES_PER_RELEASE = 12;
export const MAX_IN_APP_NOTES_CHARS = 1000;
export const MAX_PRUNE_KEEP = 20;
export const MAX_UPLOAD_TICKET_TTL_SECONDS = 900;
export const MAX_HASH_VERIFY_BYTES = 256 * 1024 * 1024;
export const CHANNEL_CACHE_SECONDS = 300;
export const CONTENT_CACHE_SECONDS = 60;
export const ICON_CACHE_SECONDS = 86400;
export const INFRA_PUBLIC_CACHE_SECONDS = 60;
export const MANIFEST_CACHE_SECONDS = 300;
export const MAX_INFRA_AUDIT_ENTRIES = 50;
export const INFRA_STATE_KEY = "config/infra-state.json";

export const INFRA_CANONICAL = {
  kikulinkReleases: {
    r2: "https://kikulink-releases.themehackers.workers.dev",
    supabase: "https://nkmtfozqyohlzzrqjzwt.supabase.co/storage/v1/object/public/kikulink-releases",
  },
  kikuMedia: {
    r2: "https://kiku-media.themehackers.workers.dev",
    supabase: "https://emkfjbhdfcnekkqadisc.storage.supabase.co/storage/v1/object/public/kiku-media",
  },
  kikulinkDb: {
    supabase: "https://nkmtfozqyohlzzrqjzwt.supabase.co",
  },
};

export function createDefaultInfraState() {
  return {
    schema: 1,
    revision: 0,
    updated_at: null,
    updated_by: "system",
    kikulinkReleases: {
      mode: "r2",
      primaryUrl: INFRA_CANONICAL.kikulinkReleases.r2,
      backupUrl: INFRA_CANONICAL.kikulinkReleases.supabase,
      activeBaseUrl: INFRA_CANONICAL.kikulinkReleases.r2,
    },
    kikuMedia: {
      mode: "r2",
      primaryUrl: INFRA_CANONICAL.kikuMedia.r2,
      backupUrl: INFRA_CANONICAL.kikuMedia.supabase,
      activeBaseUrl: INFRA_CANONICAL.kikuMedia.r2,
    },
    kikulinkDb: {
      mode: "supabase",
      primaryUrl: INFRA_CANONICAL.kikulinkDb.supabase,
      standbyUrl: "",
      activeEndpoint: INFRA_CANONICAL.kikulinkDb.supabase,
    },
    audit: [],
  };
}

export function validateHttpsOriginUrl(raw, { allowEmpty = false } = {}) {
  const trimmed = typeof raw === "string" ? raw.trim() : "";
  if (!trimmed) {
    return allowEmpty ? { ok: true, value: "" } : { ok: false, error: "URL is required" };
  }
  let parsed;
  try {
    parsed = new URL(trimmed);
  } catch {
    return { ok: false, error: "Invalid URL format" };
  }
  if (parsed.protocol !== "https:") {
    return { ok: false, error: "Only HTTPS URLs are allowed" };
  }
  if (parsed.username || parsed.password || parsed.search || parsed.hash) {
    return { ok: false, error: "URL must not include credentials, query params, or hash" };
  }
  const host = parsed.hostname.toLowerCase();
  if (
    !host
    || host === "localhost"
    || host.endsWith(".local")
    || host.endsWith(".internal")
    || host.endsWith(".localhost")
    || /^\d{1,3}(?:\.\d{1,3}){3}$/.test(host)
    || host.includes(":")
  ) {
    return { ok: false, error: "URL host must be a public domain name" };
  }
  const cleanPath = parsed.pathname.replace(/\/+$/, "");
  return { ok: true, value: `${parsed.origin}${cleanPath}` };
}

export function normalizeInfraState(raw) {
  const base = createDefaultInfraState();
  if (!isPlainRecord(raw)) return base;
  const relMode = raw.kikulinkReleases?.mode === "supabase" ? "supabase" : "r2";
  const mediaMode = raw.kikuMedia?.mode === "supabase" ? "supabase" : "r2";
  const standbyCheck = validateHttpsOriginUrl(raw.kikulinkDb?.standbyUrl || "", { allowEmpty: true });
  const standbyUrl = standbyCheck.ok ? standbyCheck.value : "";
  const dbMode = raw.kikulinkDb?.mode === "custom" && standbyUrl ? "custom" : "supabase";
  return {
    schema: 1,
    revision: Number.isSafeInteger(raw.revision) && raw.revision >= 0 ? raw.revision : 0,
    updated_at: typeof raw.updated_at === "string" ? raw.updated_at : null,
    updated_by: typeof raw.updated_by === "string" && raw.updated_by.trim() ? raw.updated_by.trim() : "system",
    kikulinkReleases: {
      mode: relMode,
      primaryUrl: INFRA_CANONICAL.kikulinkReleases.r2,
      backupUrl: INFRA_CANONICAL.kikulinkReleases.supabase,
      activeBaseUrl: INFRA_CANONICAL.kikulinkReleases[relMode],
    },
    kikuMedia: {
      mode: mediaMode,
      primaryUrl: INFRA_CANONICAL.kikuMedia.r2,
      backupUrl: INFRA_CANONICAL.kikuMedia.supabase,
      activeBaseUrl: INFRA_CANONICAL.kikuMedia[mediaMode],
    },
    kikulinkDb: {
      mode: dbMode,
      primaryUrl: INFRA_CANONICAL.kikulinkDb.supabase,
      standbyUrl,
      activeEndpoint: dbMode === "custom" ? standbyUrl : INFRA_CANONICAL.kikulinkDb.supabase,
    },
    audit: Array.isArray(raw.audit) ? raw.audit.slice(0, MAX_INFRA_AUDIT_ENTRIES) : [],
  };
}

export function validateInfraUpdatePayload(payload, currentRaw, actor = "admin", nowIso = new Date().toISOString()) {
  if (!isPlainRecord(payload)) return { ok: false, error: "Request body must be a JSON object" };
  const current = normalizeInfraState(currentRaw);

  const relMode = payload.kikulinkReleases?.mode ?? current.kikulinkReleases.mode;
  if (relMode !== "r2" && relMode !== "supabase") {
    return { ok: false, error: "kikulinkReleases.mode must be 'r2' or 'supabase'" };
  }

  const mediaMode = payload.kikuMedia?.mode ?? current.kikuMedia.mode;
  if (mediaMode !== "r2" && mediaMode !== "supabase") {
    return { ok: false, error: "kikuMedia.mode must be 'r2' or 'supabase'" };
  }

  const dbMode = payload.kikulinkDb?.mode ?? current.kikulinkDb.mode;
  if (dbMode !== "supabase" && dbMode !== "custom") {
    return { ok: false, error: "kikulinkDb.mode must be 'supabase' or 'custom'" };
  }

  const rawStandby = payload.kikulinkDb?.standbyUrl !== undefined
    ? payload.kikulinkDb.standbyUrl
    : current.kikulinkDb.standbyUrl;
  const standbyCheck = validateHttpsOriginUrl(rawStandby, { allowEmpty: dbMode !== "custom" });
  if (!standbyCheck.ok) {
    return { ok: false, error: `kikulinkDb.standbyUrl: ${standbyCheck.error}` };
  }

  const rawNote = typeof payload.note === "string" ? payload.note.trim().replace(/\s+/g, " ") : "";
  const note = rawNote.slice(0, 240);

  const changes = [];
  if (relMode !== current.kikulinkReleases.mode) {
    changes.push(`kikulinkReleases: ${current.kikulinkReleases.mode} -> ${relMode}`);
  }
  if (mediaMode !== current.kikuMedia.mode) {
    changes.push(`kikuMedia: ${current.kikuMedia.mode} -> ${mediaMode}`);
  }
  if (dbMode !== current.kikulinkDb.mode) {
    changes.push(`kikulinkDb: ${current.kikulinkDb.mode} -> ${dbMode}`);
  }
  if (standbyCheck.value !== current.kikulinkDb.standbyUrl) {
    changes.push("kikulinkDb.standbyUrl updated");
  }

  const nextRevision = current.revision + 1;
  const auditEntry = {
    revision: nextRevision,
    at: nowIso,
    by: String(actor || "admin").slice(0, 40),
    changes: changes.length > 0 ? changes : ["no-op config confirmation"],
    ...(note ? { note } : {}),
  };

  return {
    ok: true,
    value: {
      schema: 1,
      revision: nextRevision,
      updated_at: nowIso,
      updated_by: auditEntry.by,
      kikulinkReleases: {
        mode: relMode,
        primaryUrl: INFRA_CANONICAL.kikulinkReleases.r2,
        backupUrl: INFRA_CANONICAL.kikulinkReleases.supabase,
        activeBaseUrl: INFRA_CANONICAL.kikulinkReleases[relMode],
      },
      kikuMedia: {
        mode: mediaMode,
        primaryUrl: INFRA_CANONICAL.kikuMedia.r2,
        backupUrl: INFRA_CANONICAL.kikuMedia.supabase,
        activeBaseUrl: INFRA_CANONICAL.kikuMedia[mediaMode],
      },
      kikulinkDb: {
        mode: dbMode,
        primaryUrl: INFRA_CANONICAL.kikulinkDb.supabase,
        standbyUrl: standbyCheck.value,
        activeEndpoint: dbMode === "custom" ? standbyCheck.value : INFRA_CANONICAL.kikulinkDb.supabase,
      },
      audit: [auditEntry, ...current.audit].slice(0, MAX_INFRA_AUDIT_ENTRIES),
    },
  };
}

export function toPublicInfraSnapshot(raw) {
  const s = normalizeInfraState(raw);
  return {
    schema: s.schema,
    revision: s.revision,
    updated_at: s.updated_at,
    kikulinkReleases: s.kikulinkReleases,
    kikuMedia: s.kikuMedia,
    kikulinkDb: s.kikulinkDb,
  };
}
export const ARTIFACT_CACHE_SECONDS = 31536000;
export const MANIFEST_PLATFORMS = ["windows-x86_64", "windows-aarch64"];
export const ALL_CHANNELS = ["stable", "beta", "alpha"];

const SEMVER_RE = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/;
const RELEASE_TAG_RE = /^v\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;
const ARCH_RE = "(?:win64|arm64)";
const ASSET_SUFFIX_RE = "(?:setup\\.exe|setup\\.exe\\.sig|portable\\.(?:7z|zip)|symbols\\.(?:7z|zip))";

function isPlainRecord(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function escapeRegExp(s) {
  return s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

export function isSafePublicKey(key) {
  if (!key || typeof key !== "string") return false;
  if (key.startsWith("/") || key.includes("\\") || key.includes("..") || key.includes("\0")) return false;
  if (key.startsWith("nonces/") || key === "nonces") return false;
  if (key.startsWith("config/") || key === "config") return false;
  if (/[\x00-\x1f\x7f]/.test(key)) return false;
  return true;
}

export function parseSemVer(input) {
  const clean = String(input || "").trim().replace(/^[vV]/, "").split("+", 1)[0];
  if (!SEMVER_RE.test(clean)) return null;
  const dashIdx = clean.indexOf("-");
  const core = dashIdx >= 0 ? clean.slice(0, dashIdx) : clean;
  const preStr = dashIdx >= 0 ? clean.slice(dashIdx + 1) : "";
  const nums = core.split(".").map((n) => Number.parseInt(n, 10));
  if (nums.length !== 3 || nums.some((n) => !Number.isSafeInteger(n) || n < 0)) return null;
  const pre = preStr ? preStr.split(".") : [];
  if (pre.some((id) => id.length === 0)) return null;
  return { major: nums[0], minor: nums[1], patch: nums[2], pre };
}

export function compareSemVer(a, b) {
  const va = parseSemVer(a);
  const vb = parseSemVer(b);
  if (!va && !vb) return 0;
  if (!va) return -1;
  if (!vb) return 1;
  if (va.major !== vb.major) return va.major < vb.major ? -1 : 1;
  if (va.minor !== vb.minor) return va.minor < vb.minor ? -1 : 1;
  if (va.patch !== vb.patch) return va.patch < vb.patch ? -1 : 1;
  if (va.pre.length === 0 && vb.pre.length === 0) return 0;
  if (va.pre.length === 0) return 1;
  if (vb.pre.length === 0) return -1;
  const len = Math.min(va.pre.length, vb.pre.length);
  for (let i = 0; i < len; i++) {
    const pa = va.pre[i];
    const pb = vb.pre[i];
    if (pa === pb) continue;
    const ia = /^\d+$/.test(pa);
    const ib = /^\d+$/.test(pb);
    if (ia && ib) return Number.parseInt(pa, 10) < Number.parseInt(pb, 10) ? -1 : 1;
    if (ia) return -1;
    if (ib) return 1;
    return pa < pb ? -1 : 1;
  }
  return va.pre.length === vb.pre.length ? 0 : va.pre.length < vb.pre.length ? -1 : 1;
}

function hasAlphaId(parsed) {
  return parsed.pre.some((id) => id.toLowerCase() === "alpha");
}

export function isPrerelease(version) {
  const parsed = parseSemVer(version);
  return parsed !== null && parsed.pre.length > 0;
}

export function primaryChannelForVersion(version) {
  const parsed = parseSemVer(version);
  if (!parsed || parsed.pre.length === 0) return "stable";
  return hasAlphaId(parsed) ? "alpha" : "beta";
}

export function channelsForVersion(version) {
  const parsed = parseSemVer(version);
  if (!parsed) return [];
  if (hasAlphaId(parsed)) return ["alpha"];
  if (parsed.pre.length > 0) return ["beta", "alpha"];
  return [...ALL_CHANNELS];
}

export function validateVersionAndTag(version, tag) {
  if (typeof version !== "string" || !parseSemVer(version)) {
    return { ok: false, error: "Invalid SemVer `version`" };
  }
  const cleanVer = version.trim().replace(/^[vV]/, "");
  const expectedTag = `v${cleanVer}`;
  if (typeof tag !== "string" || tag.trim() !== expectedTag) {
    return { ok: false, error: `Tag must match ${expectedTag}` };
  }
  return { ok: true, value: { version: cleanVer, tag: expectedTag } };
}

export function isReleaseTag(name) {
  return RELEASE_TAG_RE.test(name) && parseSemVer(name) !== null;
}

export function releaseTagsFromListing(names) {
  const tags = new Set();
  for (const name of names) {
    if (isReleaseTag(name)) tags.add(name);
  }
  return [...tags].sort((a, b) => compareSemVer(b.slice(1), a.slice(1)));
}

export function sortReleaseIndexEntries(entries) {
  const byTag = new Map();
  for (const entry of entries) {
    if (!isReleaseTag(entry.tag) || !parseSemVer(entry.version)) continue;
    if (!byTag.has(entry.tag)) byTag.set(entry.tag, entry);
  }
  return [...byTag.values()].sort((a, b) => compareSemVer(b.version, a.version));
}

export function selectTagsToDelete(tags, keep, protectedTags = []) {
  const ordered = releaseTagsFromListing(tags);
  const keepCount = Number.isFinite(keep) ? Math.max(0, Math.floor(keep)) : 0;
  const protect = new Set(protectedTags.filter(isReleaseTag));
  const latestStableTag = ordered.find((tag) => !isPrerelease(tag.slice(1)));
  const latestStableVer = latestStableTag ? latestStableTag.slice(1) : null;
  const isSupersededPrerelease = (tag) => {
    if (!latestStableVer) return false;
    const ver = tag.slice(1);
    return isPrerelease(ver) && compareSemVer(ver, latestStableVer) < 0;
  };
  let activeKept = 0;
  const toDelete = [];
  for (const tag of ordered) {
    if (protect.has(tag)) {
      if (!isSupersededPrerelease(tag)) activeKept++;
      continue;
    }
    if (isSupersededPrerelease(tag) || activeKept >= keepCount) {
      toDelete.push(tag);
      continue;
    }
    activeKept++;
  }
  return toDelete;
}

export function isAllowedReleaseFile(version, fileName) {
  if (!fileName || fileName.includes("/") || fileName.includes("\\") || fileName.includes("..")) return false;
  if (fileName === "latest.json") return true;
  const re = new RegExp(`^KikuLink-${escapeRegExp(version)}-${ARCH_RE}-${ASSET_SUFFIX_RE}$`);
  return re.test(fileName);
}

export function isAllowedObjectPath(objectPath) {
  if (!isSafePublicKey(objectPath)) return false;
  const slash = objectPath.indexOf("/");
  if (slash <= 0 || objectPath.indexOf("/", slash + 1) !== -1) return false;
  const tag = objectPath.slice(0, slash);
  const file = objectPath.slice(slash + 1);
  if (!isReleaseTag(tag)) return false;
  return isAllowedReleaseFile(tag.slice(1), file);
}

export function validateReleaseFileList(raw, version, fieldName) {
  if (!Array.isArray(raw) || raw.length === 0 || raw.length > MAX_FILES_PER_RELEASE) {
    return { ok: false, error: `${fieldName} must contain 1..${MAX_FILES_PER_RELEASE} entries` };
  }
  const files = [];
  const seen = new Set();
  for (const item of raw) {
    if (typeof item !== "string" || !isAllowedReleaseFile(version, item)) {
      return { ok: false, error: `Disallowed file name in ${fieldName}: ${String(item)}` };
    }
    if (!seen.has(item)) {
      seen.add(item);
      files.push(item);
    }
  }
  return { ok: true, value: files };
}

export function parseExpectedBinding(hashes, sizes, expectedFiles) {
  if (!isPlainRecord(hashes)) return { ok: false, error: "promote requires expectedHashes (sha256 per file)" };
  if (!isPlainRecord(sizes)) return { ok: false, error: "promote requires expectedSizes (bytes per file)" };
  const expected = new Set(expectedFiles);
  for (const [map, label] of [[hashes, "expectedHashes"], [sizes, "expectedSizes"]]) {
    for (const key of Object.keys(map)) {
      if (!expected.has(key)) return { ok: false, error: `${label} names ${key}, which is not an expected file` };
    }
    for (const file of expected) {
      if (!(file in map)) return { ok: false, error: `${label} is missing ${file}` };
    }
  }
  const hashMap = new Map();
  for (const file of expected) {
    const h = hashes[file];
    if (typeof h !== "string" || !/^[0-9a-fA-F]{64}$/.test(h)) {
      return { ok: false, error: `expectedHashes[${file}] must be a sha256 hex digest` };
    }
    hashMap.set(file, h.toLowerCase());
  }
  const sizeMap = new Map();
  for (const file of expected) {
    const s = sizes[file];
    if (typeof s !== "number" || !Number.isSafeInteger(s) || s < 0) {
      return { ok: false, error: `expectedSizes[${file}] must be a non-negative integer byte count` };
    }
    sizeMap.set(file, s);
  }
  return { ok: true, value: { hashes: hashMap, sizes: sizeMap } };
}

export function contentTypeForFile(fileName) {
  if (fileName.endsWith(".json")) return "application/json; charset=utf-8";
  if (fileName.endsWith(".sig")) return "text/plain; charset=utf-8";
  if (fileName.endsWith(".7z")) return "application/x-7z-compressed";
  if (fileName.endsWith(".zip")) return "application/zip";
  return "application/octet-stream";
}

export function cacheControlForKey(key) {
  if (key.startsWith("channels/")) return `public, max-age=${CHANNEL_CACHE_SECONDS}`;
  if (key.startsWith("content/")) return `public, max-age=${CONTENT_CACHE_SECONDS}`;
  if (key.startsWith("kikulink-icon/")) return `public, max-age=${ICON_CACHE_SECONDS}`;
  if (key.endsWith("/latest.json")) return `public, max-age=${MANIFEST_CACHE_SECONDS}`;
  return `public, max-age=${ARTIFACT_CACHE_SECONDS}, immutable`;
}

export function sanitizeNotes(raw) {
  if (typeof raw !== "string") return "";
  const normalized = raw.replace(/\r\n/g, "\n").trim();
  const chars = Array.from(normalized);
  if (chars.length <= MAX_IN_APP_NOTES_CHARS) return normalized;
  return `${chars.slice(0, MAX_IN_APP_NOTES_CHARS).join("").trimEnd()}…`;
}

export function hexToBytes(hex) {
  const clean = String(hex || "").trim().toLowerCase();
  if (clean.length === 0 || clean.length % 2 !== 0 || !/^[0-9a-f]+$/.test(clean)) return null;
  const out = new Uint8Array(clean.length / 2);
  for (let i = 0; i < out.length; i++) {
    out[i] = Number.parseInt(clean.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

export function bytesToHex(bytes) {
  return Array.from(new Uint8Array(bytes), (b) => b.toString(16).padStart(2, "0")).join("");
}

export async function importHmacKey(secret) {
  return crypto.subtle.importKey(
    "raw",
    new TextEncoder().encode(secret),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign", "verify"],
  );
}

export async function signHmacHex(secret, message) {
  const key = await importHmacKey(secret);
  const sig = await crypto.subtle.sign("HMAC", key, new TextEncoder().encode(message));
  return bytesToHex(sig);
}

export async function verifyHmacHex(secret, message, providedHex) {
  const provided = hexToBytes(providedHex);
  if (!provided || provided.length !== 32) return false;
  const key = await importHmacKey(secret);
  return crypto.subtle.verify("HMAC", key, provided, new TextEncoder().encode(message));
}

export async function verifySignedRequest(
  secret,
  timestampHeader,
  signatureHeader,
  rawBody,
  nowUnixSec = Math.floor(Date.now() / 1000),
) {
  if (!secret || secret.length < 16) {
    return { ok: false, status: 500, error: "Server KIKULINK_PUBLISH_TOKEN is not configured" };
  }
  if (!timestampHeader || !signatureHeader) {
    return { ok: false, status: 401, error: "Missing x-publish-timestamp or x-publish-signature" };
  }
  const tsTrimmed = timestampHeader.trim();
  if (!/^\d{9,12}$/.test(tsTrimmed)) {
    return { ok: false, status: 401, error: "Invalid timestamp format" };
  }
  const ts = Number.parseInt(tsTrimmed, 10);
  if (Math.abs(nowUnixSec - ts) > MAX_CLOCK_SKEW_SECONDS) {
    return { ok: false, status: 401, error: "Request timestamp expired or clock skew too large" };
  }
  const valid = await verifyHmacHex(secret, `${ts}.${rawBody}`, signatureHeader);
  if (!valid) {
    return { ok: false, status: 401, error: "Invalid signature" };
  }
  return { ok: true };
}

export async function signUploadTicket(secret, { key, exp, contentType, cacheControl }) {
  const message = `upload\n${key}\n${exp}\n${contentType}\n${cacheControl}`;
  return signHmacHex(secret, message);
}

export async function verifyUploadTicket(
  secret,
  { key, exp, contentType, cacheControl, sig },
  nowUnixSec = Math.floor(Date.now() / 1000),
) {
  if (!secret || secret.length < 16) {
    return { ok: false, status: 500, error: "Server KIKULINK_PUBLISH_TOKEN is not configured" };
  }
  if (!isAllowedObjectPath(key)) {
    return { ok: false, status: 400, error: "Disallowed upload object path" };
  }
  if (!/^\d{9,12}$/.test(String(exp || ""))) {
    return { ok: false, status: 401, error: "Invalid upload ticket expiry" };
  }
  const expNum = Number.parseInt(String(exp), 10);
  if (expNum < nowUnixSec || expNum > nowUnixSec + MAX_UPLOAD_TICKET_TTL_SECONDS) {
    return { ok: false, status: 401, error: "Upload ticket expired" };
  }
  const message = `upload\n${key}\n${expNum}\n${contentType}\n${cacheControl}`;
  const valid = await verifyHmacHex(secret, message, sig);
  if (!valid) {
    return { ok: false, status: 401, error: "Invalid upload ticket signature" };
  }
  return { ok: true };
}

export function signatureTrustedFields(signatureB64) {
  let text;
  try {
    const raw = atob(signatureB64.trim());
    const bytes = Uint8Array.from(raw, (c) => c.charCodeAt(0));
    text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    return null;
  }
  const lines = text.trimEnd().split(/\r?\n/);
  if (lines.length !== 4) return null;
  if (!lines[0].startsWith("untrusted comment: ") || !lines[2].startsWith("trusted comment: ")) return null;
  let file = null;
  let version = null;
  for (const field of lines[2].slice("trusted comment: ".length).split("\t")) {
    if (field.startsWith("file:")) file = field.slice("file:".length);
    else if (field.startsWith("version:")) version = field.slice("version:".length);
  }
  return { file, version };
}

export function manifestPlatformFile(url, publicBase, tag) {
  const prefix = `${publicBase}/${tag}/`;
  if (!url.startsWith(prefix)) return null;
  if (url.includes("?") || url.includes("#") || url.includes("\\") || url.includes("%")) return null;
  const file = url.slice(prefix.length);
  if (file.length === 0 || file.includes("/")) return null;
  return file;
}

function isSha256Hex(value) {
  return typeof value === "string" && /^[0-9a-fA-F]{64}$/.test(value);
}

function isPositiveSafeInt(value) {
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0;
}

function optionalHashAndSizeError(entry, label) {
  if (entry.sha256 !== undefined && !isSha256Hex(entry.sha256)) {
    return `${label} sha256 must be a sha256 hex digest`;
  }
  if (entry.size !== undefined && !isPositiveSafeInt(entry.size)) {
    return `${label} size must be a positive integer`;
  }
  return null;
}

export function validateManifestPlatform(platform, info, version, publicBase, tag, expectedFiles) {
  if (!isPlainRecord(info)) return { ok: false, error: `platform ${platform} entry must be a JSON object` };
  const setupFile = typeof info.url === "string" ? manifestPlatformFile(info.url, publicBase, tag) : null;
  if (!setupFile) return { ok: false, error: `platform ${platform} url must be a single file under ${publicBase}/${tag}/` };
  if (!expectedFiles.has(setupFile)) return { ok: false, error: `platform ${platform} points at ${setupFile}, which is not among the promoted files` };
  if (!/-(?:win64|arm64)-setup\.exe$/.test(setupFile)) return { ok: false, error: `platform ${platform} url must name a setup.exe file` };
  if (typeof info.signature !== "string" || info.signature.trim().length === 0) return { ok: false, error: `platform ${platform} has no signature` };
  const fields = signatureTrustedFields(info.signature);
  if (!fields) return { ok: false, error: `platform ${platform} signature is not a Tauri minisign signature` };
  if (fields.file !== setupFile) return { ok: false, error: `platform ${platform} signature names ${fields.file ?? "no file"}, not ${setupFile}` };
  if (!fields.version || !parseSemVer(fields.version) || compareSemVer(fields.version, version) !== 0) {
    return { ok: false, error: `platform ${platform} signature names version ${fields.version ?? "none"}, not ${version}` };
  }
  const sigRaw = info.sig;
  if (!isPlainRecord(sigRaw)) return { ok: false, error: `platform ${platform} has no sig entry for ${setupFile}.sig` };
  const sigFile = typeof sigRaw.url === "string" ? manifestPlatformFile(sigRaw.url, publicBase, tag) : null;
  if (sigFile !== `${setupFile}.sig`) return { ok: false, error: `platform ${platform} sig url must be the single file ${setupFile}.sig under ${publicBase}/${tag}/` };
  if (!expectedFiles.has(sigFile)) return { ok: false, error: `platform ${platform} sig file ${sigFile} is not among the promoted files` };
  if (sigRaw.size !== undefined && !isPositiveSafeInt(sigRaw.size)) return { ok: false, error: `platform ${platform} sig size must be a positive integer` };
  const infoErr = optionalHashAndSizeError(info, `platform ${platform}`);
  if (infoErr) return { ok: false, error: infoErr };
  const portableRaw = info.portable;
  if (portableRaw !== undefined) {
    if (!isPlainRecord(portableRaw)) return { ok: false, error: `platform ${platform} portable entry must be a JSON object` };
    const portableFile = typeof portableRaw.url === "string" ? manifestPlatformFile(portableRaw.url, publicBase, tag) : null;
    if (!portableFile) return { ok: false, error: `platform ${platform} portable url must be a single file under ${publicBase}/${tag}/` };
    if (!expectedFiles.has(portableFile)) return { ok: false, error: `platform ${platform} portable points at ${portableFile}, which is not among the promoted files` };
    if (!/-(?:win64|arm64)-portable\.(?:7z|zip)$/.test(portableFile)) return { ok: false, error: `platform ${platform} portable url must name a portable archive` };
    const portableErr = optionalHashAndSizeError(portableRaw, `platform ${platform} portable`);
    if (portableErr) return { ok: false, error: portableErr };
  }
  return { ok: true, value: { setupFile } };
}

export function parseRangeHeader(header, totalSize) {
  if (!header || !Number.isSafeInteger(totalSize) || totalSize <= 0) return null;
  const m = /^bytes=(\d*)-(\d*)$/i.exec(header.trim());
  if (!m) return null;
  const [, startStr, endStr] = m;
  if (startStr === "" && endStr === "") return null;
  let start;
  let end;
  if (startStr === "") {
    const suffix = Number.parseInt(endStr, 10);
    if (!Number.isSafeInteger(suffix) || suffix <= 0) return { invalid: true };
    start = Math.max(0, totalSize - suffix);
    end = totalSize - 1;
  } else {
    start = Number.parseInt(startStr, 10);
    end = endStr === "" ? totalSize - 1 : Number.parseInt(endStr, 10);
    if (!Number.isSafeInteger(start) || !Number.isSafeInteger(end) || start < 0 || start >= totalSize || end < start) {
      return { invalid: true };
    }
    end = Math.min(end, totalSize - 1);
  }
  return { offset: start, length: end - start + 1, start, end };
}

export async function readBodyLimited(req, maxBytes) {
  const declared = req.headers.get("content-length");
  if (declared !== null) {
    const n = Number(declared);
    if (Number.isFinite(n) && n > maxBytes) return null;
  }
  if (!req.body) return new Uint8Array(0);
  const reader = req.body.getReader();
  const chunks = [];
  let total = 0;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      total += value.byteLength;
      if (total > maxBytes) {
        await reader.cancel();
        return null;
      }
      chunks.push(value);
    }
  } finally {
    reader.releaseLock();
  }
  const out = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    out.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return out;
}
