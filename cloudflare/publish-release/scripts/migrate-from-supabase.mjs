import crypto from "node:crypto";
import fs from "node:fs";
import https from "node:https";
import os from "node:os";
import path from "node:path";
import { execFile } from "node:child_process";

const sourceBase = (
  process.env.KIKULINK_SOURCE_BASE_URL
  || "https://nkmtfozqyohlzzrqjzwt.supabase.co/storage/v1/object/public/kikulink-releases"
).replace(/\/+$/, "");
const targetBase = (
  process.env.KIKULINK_UPDATE_BASE_URL
  || "https://kikulink-releases.themehackers.workers.dev"
).replace(/\/+$/, "");
const bucket = process.env.KIKULINK_RELEASE_BUCKET || "kikulink-releases";
const dryRun = process.argv.includes("--dry-run");
const useWrangler = process.argv.includes("--wrangler");
const publishUrl = (process.env.KIKULINK_PUBLISH_URL || `${targetBase}/publish-release`).replace(/\/+$/, "");
const publishToken = process.env.KIKULINK_PUBLISH_TOKEN || "";

function rewriteUrls(text) {
  return text.replaceAll(sourceBase, targetBase);
}

function contentTypeFor(key) {
  if (key.endsWith(".json")) return "application/json; charset=utf-8";
  if (key.endsWith(".sig")) return "text/plain; charset=utf-8";
  if (key.endsWith(".7z")) return "application/x-7z-compressed";
  if (key.endsWith(".zip")) return "application/zip";
  return "application/octet-stream";
}

function cacheControlFor(key) {
  if (key.startsWith("channels/")) return "public, max-age=300";
  if (key.startsWith("content/")) return "public, max-age=60";
  if (key.endsWith("/latest.json")) return "public, max-age=300";
  return "public, max-age=31536000, immutable";
}

function sha256Hex(buffer) {
  return crypto.createHash("sha256").update(buffer).digest("hex");
}

function hmacSign(secret, ts, body) {
  return crypto.createHmac("sha256", secret).update(`${ts}.${body}`).digest("hex");
}

function httpGetBufferOnce(url, headers = {}) {
  return new Promise((resolve, reject) => {
    const req = https.get(url, { headers }, (res) => {
      const chunks = [];
      res.on("data", (chunk) => chunks.push(chunk));
      res.on("error", reject);
      res.on("end", () => {
        resolve({
          status: res.statusCode || 0,
          headers: res.headers,
          body: Buffer.concat(chunks),
        });
      });
    });
    req.setTimeout(120_000, () => {
      req.destroy(new Error(`GET timeout for ${url}`));
    });
    req.on("error", reject);
  });
}

async function httpGetBuffer(url, headers = {}, { allowNotFound = false, retries = 3 } = {}) {
  let lastErr;
  for (let attempt = 1; attempt <= retries; attempt += 1) {
    try {
      const res = await httpGetBufferOnce(url, headers);
      if (allowNotFound && res.status === 404) return null;
      if ((res.status >= 200 && res.status < 300) || res.status === 206) {
        return res;
      }
      if (res.status >= 500 || res.status === 429) {
        lastErr = new Error(`GET ${url} failed: HTTP ${res.status}`);
      } else {
        throw new Error(`GET ${url} failed: HTTP ${res.status}`);
      }
    } catch (err) {
      lastErr = err;
    }
    if (attempt < retries) {
      await new Promise((r) => setTimeout(r, 750 * attempt));
    }
  }
  throw lastErr;
}

function httpSha256Once(url) {
  return new Promise((resolve, reject) => {
    const req = https.get(url, (res) => {
      if (res.statusCode === 404) {
        res.resume();
        resolve(null);
        return;
      }
      if (!res.statusCode || res.statusCode < 200 || res.statusCode >= 300) {
        res.resume();
        const err = new Error(`GET ${url} failed: HTTP ${res.statusCode || 0}`);
        err.status = res.statusCode || 0;
        reject(err);
        return;
      }
      const hash = crypto.createHash("sha256");
      let size = 0;
      res.on("data", (chunk) => {
        hash.update(chunk);
        size += chunk.length;
      });
      res.on("error", reject);
      res.on("end", () => {
        resolve({ sha256: hash.digest("hex"), size });
      });
    });
    req.setTimeout(180_000, () => {
      req.destroy(new Error(`GET timeout for ${url}`));
    });
    req.on("error", reject);
  });
}

async function httpSha256(url, { retries = 3 } = {}) {
  let lastErr;
  for (let attempt = 1; attempt <= retries; attempt += 1) {
    try {
      return await httpSha256Once(url);
    } catch (err) {
      if (err?.status && err.status < 500 && err.status !== 429) throw err;
      lastErr = err;
    }
    if (attempt < retries) {
      await new Promise((r) => setTimeout(r, 750 * attempt));
    }
  }
  throw lastErr;
}

async function fetchOrThrow(url, init) {
  const res = await fetch(url, init);
  if (!res.ok) throw new Error(`${init?.method || "GET"} ${url} failed: HTTP ${res.status}`);
  return res;
}

async function collectInventory() {
  const items = [];
  const releasesRes = await httpGetBuffer(`${sourceBase}/channels/releases.json`);
  const releasesJson = JSON.parse(releasesRes.body.toString("utf8"));

  for (const ch of ["stable.json", "beta.json", "alpha.json", "releases.json"]) {
    const res = await httpGetBuffer(`${sourceBase}/channels/${ch}`);
    const raw = res.body.toString("utf8");
    items.push({
      key: `channels/${ch}`,
      kind: "json",
      body: Buffer.from(rewriteUrls(raw), "utf8"),
      sourceSha256: sha256Hex(res.body),
    });
  }

  for (const release of releasesJson.releases || []) {
    const tag = release.tag;
    const manifestRes = await httpGetBuffer(`${sourceBase}/${tag}/latest.json`);
    const manifestRaw = manifestRes.body.toString("utf8");
    const manifestObj = JSON.parse(manifestRaw);
    const files = new Set();
    for (const info of Object.values(manifestObj.platforms || {})) {
      if (info?.url) files.add(info.url.split("/").pop());
      if (info?.sig?.url) files.add(info.sig.url.split("/").pop());
      if (info?.portable?.url) files.add(info.portable.url.split("/").pop());
    }
    items.push({
      key: `${tag}/latest.json`,
      kind: "json",
      tag,
      name: "latest.json",
      body: Buffer.from(rewriteUrls(manifestRaw), "utf8"),
      sourceSha256: sha256Hex(manifestRes.body),
    });
    for (const name of files) {
      const hr = await fetchOrThrow(`${sourceBase}/${tag}/${name}`, { method: "HEAD" });
      const rawLen = hr.headers.get("content-length");
      const size = rawLen !== null && Number.isFinite(Number(rawLen)) && Number(rawLen) > 0 ? Number(rawLen) : null;
      items.push({
        key: `${tag}/${name}`,
        kind: "binary",
        tag,
        name,
        expectedSize: size,
      });
    }
  }
  return items;
}

const SAFE_KEY_RE = /^[A-Za-z0-9._\-\/+]+$/;
const SAFE_HEADER_RE = /^[A-Za-z0-9._\-\/,;=+ ]+$/;

function quoteWinArg(value) {
  return process.platform === "win32" ? `"${value}"` : value;
}

function uploadWithWrangler(key, filePath, contentType, cacheControl) {
  if (!SAFE_KEY_RE.test(key) || key.includes("..")) {
    throw new Error(`Unsafe object key: ${key}`);
  }
  if (!SAFE_HEADER_RE.test(contentType) || !SAFE_HEADER_RE.test(cacheControl)) {
    throw new Error(`Unsafe header metadata for ${key}`);
  }
  if (filePath.includes('"')) {
    throw new Error(`Unsafe file path: ${filePath}`);
  }
  const args = [
    "-y", "wrangler", "r2", "object", "put", quoteWinArg(`${bucket}/${key}`),
    "--file", quoteWinArg(filePath),
    "--content-type", quoteWinArg(contentType),
    "--cache-control", quoteWinArg(cacheControl),
    "--remote",
  ];
  return new Promise((resolve, reject) => {
    execFile(
      process.platform === "win32" ? "npx.cmd" : "npx",
      args,
      {
        shell: process.platform === "win32",
        env: { ...process.env, WRANGLER_HIDE_BANNER: "true" },
        maxBuffer: 1024 * 1024,
      },
      (err, _stdout, stderr) => {
        if (err) {
          reject(new Error(`wrangler upload failed for ${key}: ${stderr || err.message}`));
          return;
        }
        resolve();
      },
    );
  });
}

async function callPublish(payload) {
  const json = JSON.stringify(payload);
  const ts = String(Math.floor(Date.now() / 1000));
  const sig = hmacSign(publishToken, ts, json);
  const res = await fetchOrThrow(publishUrl, {
    method: "POST",
    headers: {
      "Content-Type": "application/json; charset=utf-8",
      "x-publish-timestamp": ts,
      "x-publish-signature": sig,
    },
    body: json,
  });
  return res.json();
}

const items = await collectInventory();
const totalBinaryBytes = items.reduce((sum, item) => sum + (item.expectedSize || 0), 0);
console.log(`Discovered ${items.length} objects (${(totalBinaryBytes / (1024 * 1024)).toFixed(2)} MiB binaries)`);
for (const item of items) {
  const sizeLabel = item.expectedSize != null
    ? `${item.expectedSize}B`
    : item.body
      ? `${item.body.length}B`
      : "size-from-GET";
  console.log(`  ${item.key} (${item.kind} ${sizeLabel})`);
}

if (dryRun) {
  console.log("Dry run complete; nothing uploaded.");
  process.exit(0);
}

if (!useWrangler && publishToken.length < 16) {
  console.error("Set --wrangler (recommended for initial full copy incl. channels/*) or KIKULINK_PUBLISH_TOKEN.");
  process.exit(1);
}

const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "kikulink-r2-migrate-"));
let verified = 0;
let skipped = 0;
try {
  if (useWrangler) {
    for (const item of items) {
      const localPath = path.join(tempDir, item.key.replaceAll("/", "__"));
      if (item.kind === "json") {
        const expectedHash = sha256Hex(item.body);
        const existing = await httpSha256(`${targetBase}/${item.key}`);
        if (existing && existing.sha256 === expectedHash) {
          verified += 1;
          skipped += 1;
          console.log(`SKIPPED [${verified}/${items.length}] ${item.key} (${existing.size}B already verified)`);
          continue;
        }
        fs.writeFileSync(localPath, item.body);
        try {
          await uploadWithWrangler(item.key, localPath, contentTypeFor(item.key), cacheControlFor(item.key));
        } finally {
          fs.rmSync(localPath, { force: true });
        }
        const check = await httpSha256(`${targetBase}/${item.key}`);
        if (!check || check.sha256 !== expectedHash) {
          throw new Error(`SHA-256 mismatch on ${item.key}: expected ${expectedHash}, got ${check?.sha256}`);
        }
        verified += 1;
        console.log(`VERIFIED [${verified}/${items.length}] ${item.key} (${check.size}B)`);
      } else {
        const srcRes = await httpGetBuffer(`${sourceBase}/${item.key}`);
        const expectedHash = sha256Hex(srcRes.body);
        const existing = await httpSha256(`${targetBase}/${item.key}`);
        if (existing && existing.sha256 === expectedHash) {
          verified += 1;
          skipped += 1;
          console.log(`SKIPPED [${verified}/${items.length}] ${item.key} (${existing.size}B, sha256=${existing.sha256} already verified)`);
          continue;
        }
        fs.writeFileSync(localPath, srcRes.body);
        try {
          await uploadWithWrangler(item.key, localPath, contentTypeFor(item.key), cacheControlFor(item.key));
        } finally {
          fs.rmSync(localPath, { force: true });
        }
        const check = await httpSha256(`${targetBase}/${item.key}`);
        if (!check || check.sha256 !== expectedHash) {
          throw new Error(`SHA-256 mismatch on ${item.key}: expected ${expectedHash}, got ${check?.sha256}`);
        }
        verified += 1;
        console.log(`VERIFIED [${verified}/${items.length}] ${item.key} (${check.size}B, sha256=${check.sha256})`);
      }
    }
    console.log(`Migration complete: ${verified}/${items.length} objects verified on ${targetBase} (${skipped} skipped already-verified)`);
  } else {
    const byTag = new Map();
    for (const item of items) {
      if (!item.tag) continue;
      if (!byTag.has(item.tag)) byTag.set(item.tag, []);
      byTag.get(item.tag).push(item);
    }
    for (const [tag, files] of byTag.entries()) {
      const version = tag.slice(1);
      const sign = await callPublish({
        action: "sign",
        version,
        tag,
        files: files.map((f) => f.name),
      });
      for (const u of sign.uploads || []) {
        const item = files.find((f) => f.name === u.name);
        let buf;
        if (item.kind === "json") {
          buf = item.body;
        } else {
          const res = await fetchOrThrow(`${sourceBase}/${item.key}`);
          buf = Buffer.from(await res.arrayBuffer());
        }
        await fetchOrThrow(u.signedUrl, {
          method: "PUT",
          headers: { "Content-Type": u.contentType, "Cache-Control": u.cacheControl },
          body: buf,
        });
        console.log(`UPLOADED ${item.key} (${buf.length}B)`);
      }
    }
    console.log("Release tags uploaded. Run promote/verify for each tag after setting channels/* via --wrangler.");
  }
} finally {
  fs.rmSync(tempDir, { recursive: true, force: true });
}
