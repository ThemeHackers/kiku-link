import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { execFileSync } from "node:child_process";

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
  if (key.endsWith("/latest.json")) return "public, max-age=300";
  return "public, max-age=31536000, immutable";
}

function sha256Hex(buffer) {
  return crypto.createHash("sha256").update(buffer).digest("hex");
}

function hmacSign(secret, ts, body) {
  return crypto.createHmac("sha256", secret).update(`${ts}.${body}`).digest("hex");
}

async function fetchOrThrow(url, init) {
  const res = await fetch(url, init);
  if (!res.ok) throw new Error(`${init?.method || "GET"} ${url} failed: HTTP ${res.status}`);
  return res;
}

async function collectInventory() {
  const items = [];
  const releasesRes = await fetchOrThrow(`${sourceBase}/channels/releases.json`);
  const releasesText = await releasesRes.text();
  const releasesJson = JSON.parse(releasesText);

  for (const ch of ["stable.json", "beta.json", "alpha.json", "releases.json"]) {
    const res = await fetchOrThrow(`${sourceBase}/channels/${ch}`);
    const raw = await res.text();
    items.push({
      key: `channels/${ch}`,
      kind: "json",
      body: Buffer.from(rewriteUrls(raw), "utf8"),
      sourceSha256: sha256Hex(Buffer.from(raw, "utf8")),
    });
  }

  for (const release of releasesJson.releases || []) {
    const tag = release.tag;
    const manifestRes = await fetchOrThrow(`${sourceBase}/${tag}/latest.json`);
    const manifestRaw = await manifestRes.text();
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
      sourceSha256: sha256Hex(Buffer.from(manifestRaw, "utf8")),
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

async function uploadWithWrangler(key, filePath, contentType, cacheControl) {
  if (!SAFE_KEY_RE.test(key) || key.includes("..")) {
    throw new Error(`Unsafe object key: ${key}`);
  }
  if (!SAFE_HEADER_RE.test(contentType) || !SAFE_HEADER_RE.test(cacheControl)) {
    throw new Error(`Unsafe header metadata for ${key}`);
  }
  if (filePath.includes('"')) {
    throw new Error(`Unsafe file path: ${filePath}`);
  }
  execFileSync(
    process.platform === "win32" ? "npx.cmd" : "npx",
    [
      "wrangler", "r2", "object", "put", quoteWinArg(`${bucket}/${key}`),
      "--file", quoteWinArg(filePath),
      "--content-type", quoteWinArg(contentType),
      "--cache-control", quoteWinArg(cacheControl),
      "--remote",
    ],
    { stdio: "inherit", shell: process.platform === "win32" },
  );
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
try {
  if (useWrangler) {
    for (const item of items) {
      const localPath = path.join(tempDir, item.key.replaceAll("/", "__"));
      if (item.kind === "json") {
        fs.writeFileSync(localPath, item.body);
      } else {
        const res = await fetchOrThrow(`${sourceBase}/${item.key}`);
        const buf = Buffer.from(await res.arrayBuffer());
        item.sha256 = sha256Hex(buf);
        fs.writeFileSync(localPath, buf);
      }
      await uploadWithWrangler(item.key, localPath, contentTypeFor(item.key), cacheControlFor(item.key));
      if (item.kind === "binary") {
        const vr = await fetchOrThrow(`${targetBase}/${item.key}`);
        const vbuf = Buffer.from(await vr.arrayBuffer());
        const actual = sha256Hex(vbuf);
        if (actual !== item.sha256) {
          throw new Error(`SHA-256 mismatch on ${item.key}: expected ${item.sha256}, got ${actual}`);
        }
        console.log(`VERIFIED ${item.key} (${vbuf.length}B, sha256=${actual})`);
      } else {
        console.log(`UPLOADED ${item.key} (${item.body.length}B)`);
      }
      fs.rmSync(localPath, { force: true });
    }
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
