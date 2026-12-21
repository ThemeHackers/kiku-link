export const MAX_CLOCK_SKEW_SECONDS = 120;
export const MAX_FILES_PER_RELEASE = 12;
export const MAX_IN_APP_NOTES_CHARS = 1000;
export const MAX_PRUNE_KEEP = 20;

export const ALL_CHANNELS = ["stable", "beta", "alpha"] as const;
export type ReleaseChannel = (typeof ALL_CHANNELS)[number];

const SEMVER_RE = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/;
const RELEASE_TAG_RE = /^v\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;
const ARCH_RE = "(?:win64|arm64)";
const ASSET_SUFFIX_RE = "(?:setup\\.exe|setup\\.exe\\.sig|portable\\.(?:7z|zip)|symbols\\.(?:7z|zip))";

export interface ParsedSemVer {
  major: number;
  minor: number;
  patch: number;
  pre: string[];
}

export interface ReleaseIndexEntry {
  version: string;
  tag: string;
  channel: ReleaseChannel;
  prerelease: boolean;
  pub_date?: string;
  manifest_url: string;
  notes: string;
}

export type ValidationResult<T> = { ok: true; value: T } | { ok: false; error: string };

export const MANIFEST_PLATFORMS = ["windows-x86_64", "windows-aarch64"] as const;

export interface ExpectedBinding {
  hashes: Map<string, string>;
  sizes: Map<string, number>;
}

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function parseExpectedBinding(
  hashes: unknown,
  sizes: unknown,
  expectedFiles: readonly string[],
): ValidationResult<ExpectedBinding> {
  if (!isPlainRecord(hashes)) return { ok: false, error: "promote requires expectedHashes (sha256 per file)" };
  if (!isPlainRecord(sizes)) return { ok: false, error: "promote requires expectedSizes (bytes per file)" };
  const expected = new Set(expectedFiles);
  for (const [map, label] of [[hashes, "expectedHashes"], [sizes, "expectedSizes"]] as const) {
    for (const key of Object.keys(map)) {
      if (!expected.has(key)) return { ok: false, error: `${label} names ${key}, which is not an expected file` };
    }
    for (const file of expected) {
      if (!(file in map)) return { ok: false, error: `${label} is missing ${file}` };
    }
  }
  const hashMap = new Map<string, string>();
  for (const file of expected) {
    const h = hashes[file];
    if (typeof h !== "string" || !/^[0-9a-fA-F]{64}$/.test(h)) {
      return { ok: false, error: `expectedHashes[${file}] must be a sha256 hex digest` };
    }
    hashMap.set(file, h.toLowerCase());
  }
  const sizeMap = new Map<string, number>();
  for (const file of expected) {
    const s = sizes[file];
    if (typeof s !== "number" || !Number.isSafeInteger(s) || s < 0) {
      return { ok: false, error: `expectedSizes[${file}] must be a non-negative integer byte count` };
    }
    sizeMap.set(file, s);
  }
  return { ok: true, value: { hashes: hashMap, sizes: sizeMap } };
}

export function manifestPlatformFile(url: string, publicBase: string, tag: string): string | null {
  const prefix = `${publicBase}/${tag}/`;
  if (!url.startsWith(prefix)) return null;
  if (url.includes("?") || url.includes("#") || url.includes("\\") || url.includes("%")) return null;
  const file = url.slice(prefix.length);
  if (file.length === 0 || file.includes("/")) return null;
  return file;
}

export function parseSemVer(input: string): ParsedSemVer | null {
  const clean = input.trim().replace(/^[vV]/, "").split("+", 1)[0];
  if (!SEMVER_RE.test(clean)) return null;
  const dashIdx = clean.indexOf("-");
  const core = dashIdx >= 0 ? clean.slice(0, dashIdx) : clean;
  const preStr = dashIdx >= 0 ? clean.slice(dashIdx + 1) : "";
  const nums = core.split(".").map((n) => Number.parseInt(n, 10));
  if (nums.length !== 3 || nums.some((n) => !Number.isSafeInteger(n) || n < 0)) {
    return null;
  }
  const pre = preStr ? preStr.split(".") : [];
  if (pre.some((id) => id.length === 0)) return null;
  return { major: nums[0], minor: nums[1], patch: nums[2], pre };
}

export function compareSemVer(a: string, b: string): number {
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
    if (ia && ib) {
      return Number.parseInt(pa, 10) < Number.parseInt(pb, 10) ? -1 : 1;
    }
    if (ia) return -1;
    if (ib) return 1;
    return pa < pb ? -1 : 1;
  }
  return va.pre.length === vb.pre.length ? 0 : va.pre.length < vb.pre.length ? -1 : 1;
}

function hasAlphaId(parsed: ParsedSemVer): boolean {
  return parsed.pre.some((id) => id.toLowerCase() === "alpha");
}

export function isAlpha(version: string): boolean {
  const parsed = parseSemVer(version);
  return parsed !== null && hasAlphaId(parsed);
}

export function isPrerelease(version: string): boolean {
  const parsed = parseSemVer(version);
  return parsed !== null && parsed.pre.length > 0;
}

export function primaryChannelForVersion(version: string): ReleaseChannel {
  const parsed = parseSemVer(version);
  if (!parsed || parsed.pre.length === 0) return "stable";
  return hasAlphaId(parsed) ? "alpha" : "beta";
}

export function channelsForVersion(version: string): ReleaseChannel[] {
  const parsed = parseSemVer(version);
  if (!parsed) return [];
  if (hasAlphaId(parsed)) return ["alpha"];
  if (parsed.pre.length > 0) return ["beta", "alpha"];
  return [...ALL_CHANNELS];
}

export function validateVersionAndTag(
  version: unknown,
  tag: unknown,
): ValidationResult<{ version: string; tag: string }> {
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


export function isReleaseTag(name: string): boolean {
  return RELEASE_TAG_RE.test(name) && parseSemVer(name) !== null;
}


export function releaseTagsFromListing(names: readonly string[]): string[] {
  const tags = new Set<string>();
  for (const name of names) {
    if (isReleaseTag(name)) tags.add(name);
  }
  return [...tags].sort((a, b) => compareSemVer(b.slice(1), a.slice(1)));
}


export function sortReleaseIndexEntries(entries: readonly ReleaseIndexEntry[]): ReleaseIndexEntry[] {
  const byTag = new Map<string, ReleaseIndexEntry>();
  for (const entry of entries) {
    if (!isReleaseTag(entry.tag) || !parseSemVer(entry.version)) continue;
    if (!byTag.has(entry.tag)) {
      byTag.set(entry.tag, entry);
    }
  }
  return [...byTag.values()].sort((a, b) => compareSemVer(b.version, a.version));
}


export function selectTagsToDelete(
  tags: readonly string[],
  keep: number,
  protectedTags: readonly string[] = [],
): string[] {
  const ordered = releaseTagsFromListing(tags);
  const keepCount = Number.isFinite(keep) ? Math.max(0, Math.floor(keep)) : 0;
  const protect = new Set(protectedTags.filter(isReleaseTag));
  const latestStableTag = ordered.find((tag) => !isPrerelease(tag.slice(1)));
  const latestStableVer = latestStableTag ? latestStableTag.slice(1) : null;

  const isSupersededPrerelease = (tag: string): boolean => {
    if (!latestStableVer) return false;
    const ver = tag.slice(1);
    return isPrerelease(ver) && compareSemVer(ver, latestStableVer) < 0;
  };

  let activeKept = 0;
  const toDelete: string[] = [];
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

function escapeRegExp(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}


export function isAllowedReleaseFile(version: string, fileName: string): boolean {
  if (!fileName || fileName.includes("/") || fileName.includes("\\") || fileName.includes("..")) {
    return false;
  }
  if (fileName === "latest.json") return true;
  const re = new RegExp(`^KikuLink-${escapeRegExp(version)}-${ARCH_RE}-${ASSET_SUFFIX_RE}$`);
  return re.test(fileName);
}


export function validateReleaseFileList(
  raw: unknown,
  version: string,
  fieldName: string,
): ValidationResult<string[]> {
  if (!Array.isArray(raw) || raw.length === 0 || raw.length > MAX_FILES_PER_RELEASE) {
    return {
      ok: false,
      error: `${fieldName} must contain 1..${MAX_FILES_PER_RELEASE} entries`,
    };
  }
  const files: string[] = [];
  const seen = new Set<string>();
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

export function contentTypeForFile(fileName: string): string {
  if (fileName.endsWith(".json")) return "application/json";
  if (fileName.endsWith(".sig")) return "text/plain; charset=utf-8";
  if (fileName.endsWith(".7z")) return "application/x-7z-compressed";
  if (fileName.endsWith(".zip")) return "application/zip";
  return "application/octet-stream";
}

export function cacheControlSecondsForFile(fileName: string): string {

  return fileName === "latest.json" ? "300" : "31536000";
}

export function sanitizeNotes(raw: unknown): string {
  if (typeof raw !== "string") return "";
  const normalized = raw.replace(/\r\n/g, "\n").trim();
  const chars = Array.from(normalized);
  if (chars.length <= MAX_IN_APP_NOTES_CHARS) return normalized;
  return `${chars.slice(0, MAX_IN_APP_NOTES_CHARS).join("").trimEnd()}…`;
}

export function hexToBytes(hex: string): Uint8Array | null {
  const clean = hex.trim().toLowerCase();
  if (clean.length === 0 || clean.length % 2 !== 0 || !/^[0-9a-f]+$/.test(clean)) {
    return null;
  }
  const out = new Uint8Array(clean.length / 2);
  for (let i = 0; i < out.length; i++) {
    out[i] = Number.parseInt(clean.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

export function timingSafeEqual(a: Uint8Array, b: Uint8Array): boolean {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++) {
    diff |= a[i] ^ b[i];
  }
  return diff === 0;
}

export async function hmacSha256(secret: string, message: string): Promise<Uint8Array> {
  const enc = new TextEncoder();
  const key = await crypto.subtle.importKey(
    "raw",
    enc.encode(secret),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const sig = await crypto.subtle.sign("HMAC", key, enc.encode(message));
  return new Uint8Array(sig);
}


export const MAX_HASH_VERIFY_BYTES = 64 * 1024 * 1024;

export interface MinisignTrustedFields {
  file: string | null;
  version: string | null;
}

export function signatureTrustedFields(signatureB64: string): MinisignTrustedFields | null {
  let text: string;
  try {
    const raw = atob(signatureB64.trim());
    const bytes = Uint8Array.from(raw, (c) => c.charCodeAt(0));
    text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    return null;
  }
  // The signer's signature box ends with a newline; without trimming it the
  // split leaves a fifth empty line and every real signature is rejected
  const lines = text.trimEnd().split(/\r?\n/);
  if (lines.length !== 4) return null;
  if (!lines[0].startsWith("untrusted comment: ") || !lines[2].startsWith("trusted comment: ")) return null;
  let file: string | null = null;
  let version: string | null = null;
  for (const field of lines[2].slice("trusted comment: ".length).split("\t")) {
    if (field.startsWith("file:")) file = field.slice("file:".length);
    else if (field.startsWith("version:")) version = field.slice("version:".length);
  }
  return { file, version };
}

function isSha256Hex(value: unknown): value is string {
  return typeof value === "string" && /^[0-9a-fA-F]{64}$/.test(value);
}

function isPositiveSafeInt(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0;
}

function optionalHashAndSizeError(entry: Record<string, unknown>, label: string): string | null {
  if (entry.sha256 !== undefined && !isSha256Hex(entry.sha256)) {
    return `${label} sha256 must be a sha256 hex digest`;
  }
  if (entry.size !== undefined && !isPositiveSafeInt(entry.size)) {
    return `${label} size must be a positive integer`;
  }
  return null;
}

export function validateManifestPlatform(
  platform: string,
  info: unknown,
  version: string,
  publicBase: string,
  tag: string,
  expectedFiles: ReadonlySet<string>,
  binding?: ExpectedBinding,
): ValidationResult<{ setupFile: string }> {
  if (!isPlainRecord(info)) {
    return { ok: false, error: `platform ${platform} entry must be a JSON object` };
  }
  const setupFile = typeof info.url === "string" ? manifestPlatformFile(info.url, publicBase, tag) : null;
  if (!setupFile) {
    return { ok: false, error: `platform ${platform} url must be a single file under ${publicBase}/${tag}/` };
  }
  if (!expectedFiles.has(setupFile)) {
    return { ok: false, error: `platform ${platform} points at ${setupFile}, which is not among the promoted files` };
  }
  if (!/-(?:win64|arm64)-setup\.exe$/.test(setupFile)) {
    return { ok: false, error: `platform ${platform} url must name a setup.exe file` };
  }
  if (typeof info.signature !== "string" || info.signature.trim().length === 0) {
    return { ok: false, error: `platform ${platform} has no signature` };
  }
  const fields = signatureTrustedFields(info.signature);
  if (!fields) {
    return { ok: false, error: `platform ${platform} signature is not a Tauri minisign signature` };
  }
  if (fields.file !== setupFile) {
    return { ok: false, error: `platform ${platform} signature names ${fields.file ?? "no file"}, not ${setupFile}` };
  }
  if (!fields.version || !parseSemVer(fields.version) || compareSemVer(fields.version, version) !== 0) {
    return { ok: false, error: `platform ${platform} signature names version ${fields.version ?? "none"}, not ${version}` };
  }
  const sigRaw = info.sig;
  if (!isPlainRecord(sigRaw)) {
    return { ok: false, error: `platform ${platform} has no sig entry for ${setupFile}.sig` };
  }
  const sigFile = typeof sigRaw.url === "string" ? manifestPlatformFile(sigRaw.url, publicBase, tag) : null;
  if (sigFile !== `${setupFile}.sig`) {
    return {
      ok: false,
      error: `platform ${platform} sig url must be the single file ${setupFile}.sig under ${publicBase}/${tag}/`,
    };
  }
  if (!expectedFiles.has(sigFile)) {
    return { ok: false, error: `platform ${platform} sig file ${sigFile} is not among the promoted files` };
  }
  if (sigRaw.size !== undefined && !isPositiveSafeInt(sigRaw.size)) {
    return { ok: false, error: `platform ${platform} sig size must be a positive integer` };
  }
  if (binding && typeof sigRaw.size === "number" && sigRaw.size !== binding.sizes.get(sigFile)) {
    return { ok: false, error: `platform ${platform} sig size does not match verified ${sigFile}` };
  }
  const infoErr = optionalHashAndSizeError(info, `platform ${platform}`);
  if (infoErr) return { ok: false, error: infoErr };
  if (binding) {
    if (typeof info.sha256 === "string" && info.sha256.toLowerCase() !== binding.hashes.get(setupFile)) {
      return { ok: false, error: `platform ${platform} sha256 does not match verified ${setupFile}` };
    }
    if (typeof info.size === "number" && info.size !== binding.sizes.get(setupFile)) {
      return { ok: false, error: `platform ${platform} size does not match verified ${setupFile}` };
    }
  }
  const portableRaw = info.portable;
  if (portableRaw !== undefined) {
    if (!isPlainRecord(portableRaw)) {
      return { ok: false, error: `platform ${platform} portable entry must be a JSON object` };
    }
    const portableFile = typeof portableRaw.url === "string"
      ? manifestPlatformFile(portableRaw.url, publicBase, tag)
      : null;
    if (!portableFile) {
      return { ok: false, error: `platform ${platform} portable url must be a single file under ${publicBase}/${tag}/` };
    }
    if (!expectedFiles.has(portableFile)) {
      return {
        ok: false,
        error: `platform ${platform} portable points at ${portableFile}, which is not among the promoted files`,
      };
    }
    if (!/-(?:win64|arm64)-portable\.(?:7z|zip)$/.test(portableFile)) {
      return { ok: false, error: `platform ${platform} portable url must name a portable archive` };
    }
    const portableErr = optionalHashAndSizeError(portableRaw, `platform ${platform} portable`);
    if (portableErr) return { ok: false, error: portableErr };
    if (binding) {
      if (typeof portableRaw.sha256 === "string" && portableRaw.sha256.toLowerCase() !== binding.hashes.get(portableFile)) {
        return { ok: false, error: `platform ${platform} portable sha256 does not match verified ${portableFile}` };
      }
      if (typeof portableRaw.size === "number" && portableRaw.size !== binding.sizes.get(portableFile)) {
        return { ok: false, error: `platform ${platform} portable size does not match verified ${portableFile}` };
      }
    }
  }
  return { ok: true, value: { setupFile } };
}

export async function readBodyLimited(req: Request, maxBytes: number): Promise<Uint8Array | null> {
  const declared = req.headers.get("content-length");
  if (declared !== null) {
    const n = Number(declared);
    if (Number.isFinite(n) && n > maxBytes) return null;
  }
  if (!req.body) return new Uint8Array(0);
  const reader = req.body.getReader();
  const chunks: Uint8Array[] = [];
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

export interface NonceStorage {
  upload(
    path: string,
    body: Uint8Array,
    options: { upsert: boolean; contentType: string },
  ): Promise<{ error: { message: string; statusCode?: string | number } | null }>;
}

export async function claimNonce(
  storage: NonceStorage,
  timestamp: string,
  signature: string,
): Promise<"ok" | "replay" | "unavailable"> {
  // Canonicalize identically to verifySignedRequest so casing, surrounding
  // whitespace, or leading zeros in the timestamp cannot mint a second nonce.
  const tsTrimmed = timestamp.trim();
  const normTs = /^\d+$/.test(tsTrimmed) ? String(Number.parseInt(tsTrimmed, 10)) : tsTrimmed;
  const normSig = signature.trim().toLowerCase();
  const digest = await crypto.subtle.digest(
    "SHA-256",
    new TextEncoder().encode(`${normTs}.${normSig}`),
  );
  const hex = Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("");
  try {
    const { error } = await storage.upload(`nonces/${hex}`, new Uint8Array(0), {
      upsert: false,
      contentType: "application/octet-stream",
    });
    if (!error) return "ok";
    if (
      error.statusCode === "409" ||
      error.statusCode === 409 ||
      /exists|duplicate|already/i.test(error.message)
    ) {
      return "replay";
    }
    console.error(`nonce store unavailable (${error.message}); refusing the request`);
  } catch (e) {
    console.error(`nonce store unavailable (${String(e)}); refusing the request`);
  }
  return "unavailable";
}

export async function verifySignedRequest(
  secret: string,
  timestampHeader: string | null,
  signatureHeader: string | null,
  rawBody: string,
  nowUnixSec: number = Math.floor(Date.now() / 1000),
): Promise<{ ok: true } | { ok: false; status: number; error: string }> {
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
  const provided = hexToBytes(signatureHeader);
  if (!provided || provided.length !== 32) {
    return { ok: false, status: 401, error: "Invalid signature encoding" };
  }
  const expected = await hmacSha256(secret, `${ts}.${rawBody}`);
  if (!timingSafeEqual(expected, provided)) {
    return { ok: false, status: 401, error: "Invalid signature" };
  }
  return { ok: true };
}
