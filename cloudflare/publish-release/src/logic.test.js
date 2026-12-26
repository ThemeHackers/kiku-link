import test from "node:test";
import assert from "node:assert/strict";
import {
  cacheControlForKey,
  channelsForVersion,
  compareSemVer,
  isAllowedObjectPath,
  isSafePublicKey,
  parseRangeHeader,
  signHmacHex,
  signUploadTicket,
  toPublicInfraSnapshot,
  validateHttpsOriginUrl,
  validateInfraUpdatePayload,
  verifySignedRequest,
  verifyUploadTicket,
} from "./logic.js";

test("isSafePublicKey rejects traversal, control chars, and nonces", () => {
  assert.equal(isSafePublicKey("channels/stable.json"), true);
  assert.equal(isSafePublicKey("v0.4.0/KikuLink-0.4.0-win64-setup.exe"), true);
  assert.equal(isSafePublicKey(""), false);
  assert.equal(isSafePublicKey("/channels/stable.json"), false);
  assert.equal(isSafePublicKey("v0.4.0/../channels/stable.json"), false);
  assert.equal(isSafePublicKey("v0.4.0\\setup.exe"), false);
  assert.equal(isSafePublicKey("nonces/abc"), false);
  assert.equal(isSafePublicKey("nonces"), false);
  assert.equal(isSafePublicKey("config/infra-state.json"), false);
  assert.equal(isSafePublicKey("config"), false);
  assert.equal(isSafePublicKey("channels/stable.json\n"), false);
});

test("isAllowedObjectPath only permits valid release artifacts", () => {
  assert.equal(isAllowedObjectPath("v0.4.0/latest.json"), true);
  assert.equal(isAllowedObjectPath("v0.4.0/KikuLink-0.4.0-win64-setup.exe"), true);
  assert.equal(isAllowedObjectPath("v0.5.0-beta.3/KikuLink-0.5.0-beta.3-arm64-portable.7z"), true);
  assert.equal(isAllowedObjectPath("channels/stable.json"), false);
  assert.equal(isAllowedObjectPath("v0.4.0/KikuLink-0.5.0-win64-setup.exe"), false);
  assert.equal(isAllowedObjectPath("v0.4.0/sub/latest.json"), false);
});

test("cacheControlForKey matches channel, content, icon, manifest, and immutable artifact TTLs", () => {
  assert.equal(cacheControlForKey("channels/stable.json"), "public, max-age=300");
  assert.equal(cacheControlForKey("content/news.json"), "public, max-age=60");
  assert.equal(cacheControlForKey("kikulink-icon/kikulink-icon.png"), "public, max-age=86400");
  assert.equal(cacheControlForKey("kikulink-icon/apple-touch-icon.png"), "public, max-age=86400");
  assert.equal(cacheControlForKey("v0.4.0/latest.json"), "public, max-age=300");
  assert.equal(cacheControlForKey("v0.4.0/KikuLink-0.4.0-win64-setup.exe"), "public, max-age=31536000, immutable");
});

test("parseRangeHeader handles closed, open-ended, suffix, and invalid ranges", () => {
  assert.deepEqual(parseRangeHeader("bytes=0-1", 100), { offset: 0, length: 2, start: 0, end: 1 });
  assert.deepEqual(parseRangeHeader("bytes=90-", 100), { offset: 90, length: 10, start: 90, end: 99 });
  assert.deepEqual(parseRangeHeader("bytes=-10", 100), { offset: 90, length: 10, start: 90, end: 99 });
  assert.deepEqual(parseRangeHeader("bytes=100-120", 100), { invalid: true });
  assert.deepEqual(parseRangeHeader("bytes=10-5", 100), { invalid: true });
  assert.equal(parseRangeHeader("bytes=0-10", 0), null);
});

test("verifySignedRequest validates HMAC signature and clock skew", async () => {
  const secret = "0123456789abcdef0123456789abcdef";
  const now = 1798180000;
  const body = JSON.stringify({ action: "sign", version: "0.4.0", tag: "v0.4.0" });
  const sig = await signHmacHex(secret, `${now}.${body}`);
  assert.deepEqual(await verifySignedRequest(secret, String(now), sig, body, now), { ok: true });
  assert.equal((await verifySignedRequest(secret, String(now - 300), sig, body, now)).ok, false);
  assert.equal((await verifySignedRequest(secret, String(now), sig, `${body} `, now)).ok, false);
  assert.equal((await verifySignedRequest("", String(now), sig, body, now)).status, 500);
});

test("verifyUploadTicket validates scope, expiry, and signature", async () => {
  const secret = "0123456789abcdef0123456789abcdef";
  const now = 1798180000;
  const ticket = {
    key: "v0.4.0/KikuLink-0.4.0-win64-setup.exe",
    exp: now + 300,
    contentType: "application/octet-stream",
    cacheControl: "public, max-age=31536000, immutable",
  };
  const sig = await signUploadTicket(secret, ticket);
  assert.deepEqual(await verifyUploadTicket(secret, { ...ticket, sig }, now), { ok: true });
  assert.equal((await verifyUploadTicket(secret, { ...ticket, sig }, now + 400)).ok, false);
  assert.equal((await verifyUploadTicket(secret, { ...ticket, key: "channels/stable.json", sig }, now)).ok, false);
  assert.equal((await verifyUploadTicket(secret, { ...ticket, cacheControl: "no-store", sig }, now)).ok, false);
});

test("semver comparison and channel selection match Edge Function", () => {
  assert.equal(compareSemVer("0.5.0-beta.3", "0.4.0"), 1);
  assert.deepEqual(channelsForVersion("0.4.0"), ["stable", "beta", "alpha"]);
  assert.deepEqual(channelsForVersion("0.5.0-beta.3"), ["beta", "alpha"]);
  assert.deepEqual(channelsForVersion("0.5.0-alpha.1"), ["alpha"]);
});

test("validateHttpsOriginUrl enforces public HTTPS endpoints", () => {
  assert.deepEqual(validateHttpsOriginUrl("https://db.example.com/api/"), { ok: true, value: "https://db.example.com/api" });
  assert.equal(validateHttpsOriginUrl("http://db.example.com").ok, false);
  assert.equal(validateHttpsOriginUrl("https://localhost:8080").ok, false);
  assert.equal(validateHttpsOriginUrl("https://127.0.0.1/").ok, false);
  assert.equal(validateHttpsOriginUrl("https://user:pass@db.example.com").ok, false);
  assert.equal(validateHttpsOriginUrl("https://db.example.com?token=1").ok, false);
  assert.deepEqual(validateHttpsOriginUrl("", { allowEmpty: true }), { ok: true, value: "" });
});

test("validateInfraUpdatePayload switches targets and strips private fields in public snapshot", () => {
  const res = validateInfraUpdatePayload(
    {
      kikulinkReleases: { mode: "supabase" },
      kikulinkDb: { mode: "custom", standbyUrl: "https://standby-db.example.com/" },
      note: "Failover drill",
    },
    null,
    "admin",
    "2026-12-25T08:00:00Z",
  );
  assert.equal(res.ok, true);
  assert.equal(res.value.revision, 1);
  assert.equal(res.value.kikulinkReleases.activeBaseUrl, res.value.kikulinkReleases.backupUrl);
  assert.equal(res.value.kikulinkDb.activeEndpoint, "https://standby-db.example.com");
  assert.equal(res.value.audit.length, 1);
  const pub = toPublicInfraSnapshot(res.value);
  assert.equal("audit" in pub, false);
  assert.equal("updated_by" in pub, false);
  assert.equal("kikuMedia" in pub, false);
  assert.equal(validateInfraUpdatePayload({ kikulinkReleases: { mode: "evil" } }, res.value).ok, false);
});
