import {
  channelsForVersion,
  claimNonce,
  compareSemVer,
  contentTypeForFile,
  hmacSha256,
  isAllowedReleaseFile,
  isAlpha,
  isPrerelease,
  isReleaseTag,
  manifestPlatformFile,
  parseExpectedBinding,
  parseSemVer,
  primaryChannelForVersion,
  readBodyLimited,
  releaseTagsFromListing,
  sanitizeNotes,
  selectTagsToDelete,
  signatureTrustedFields,
  sortReleaseIndexEntries,
  validateManifestPlatform,
  validateReleaseFileList,
  validateVersionAndTag,
  verifySignedRequest,
} from "./logic.ts";

function toHex(bytes: Uint8Array): string {
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(`Assertion failed: ${msg}`);
}

Deno.test("semver parsing and channel mapping", () => {
  assert(parseSemVer("3.0.6") !== null, "stable parses");
  assert(parseSemVer("3.0.6-beta.2") !== null, "beta parses");
  assert(parseSemVer("../etc") === null, "traversal rejected");
  assert(compareSemVer("3.0.6", "3.0.6-beta.9") > 0, "stable > beta");
  assert(compareSemVer("3.0.6-beta.10", "3.0.6-beta.2") > 0, "numeric beta order");
  assert(isAlpha("3.0.6-alpha.1"), "alpha detected");
  assert(isAlpha("3.0.6-beta.2.alpha.1"), "nested alpha detected");
  assert(!isAlpha("3.0.6-beta.2"), "beta is not alpha");
  assert(!isPrerelease("3.0.6"), "stable is not prerelease");
  assert(isPrerelease("3.0.6-beta.2"), "beta is prerelease");
  assert(JSON.stringify(channelsForVersion("3.0.6")) === JSON.stringify(["stable", "beta", "alpha"]), "stable channels");
  assert(JSON.stringify(channelsForVersion("3.0.6-beta.1")) === JSON.stringify(["beta", "alpha"]), "beta channels");
  assert(JSON.stringify(channelsForVersion("3.0.6-alpha.1")) === JSON.stringify(["alpha"]), "alpha channels");
});

Deno.test("version/tag and file list validation deduplicate and reject bad inputs", () => {
  const validVt = validateVersionAndTag("0.2.1-beta", "v0.2.1-beta");
  assert(validVt.ok && validVt.value.version === "0.2.1-beta" && validVt.value.tag === "v0.2.1-beta", "valid pair");
  assert(!validateVersionAndTag("0.2.1", "v0.2.0").ok, "mismatched tag rejected");
  assert(!validateVersionAndTag("../bad", "v../bad").ok, "invalid semver rejected");

  assert(isAllowedReleaseFile("3.0.6", "latest.json"), "latest.json allowed");
  assert(isAllowedReleaseFile("3.0.6", "KikuLink-3.0.6-win64-setup.exe"), "win64 setup allowed");
  assert(isAllowedReleaseFile("3.0.6", "KikuLink-3.0.6-arm64-setup.exe.sig"), "arm64 sig allowed");
  assert(isAllowedReleaseFile("3.0.6", "KikuLink-3.0.6-win64-portable.7z"), "portable 7z allowed");
  assert(isAllowedReleaseFile("3.0.6", "KikuLink-3.0.6-win64-portable.zip"), "portable zip allowed");
  assert(contentTypeForFile("KikuLink-3.0.6-win64-portable.7z") === "application/x-7z-compressed", "7z content type");
  assert(!isAllowedReleaseFile("3.0.6", "KikuLink-3.0.5-win64-setup.exe"), "mismatched version rejected");
  assert(!isAllowedReleaseFile("3.0.6", "../channels/stable.json"), "traversal rejected");
  assert(!isAllowedReleaseFile("3.0.6", "evil.exe"), "arbitrary exe rejected");

  const list = validateReleaseFileList(
    ["latest.json", "KikuLink-3.0.6-win64-setup.exe", "latest.json"],
    "3.0.6",
    "files",
  );
  assert(list.ok && list.value.length === 2, "duplicate file names collapsed");
  assert(!validateReleaseFileList([], "3.0.6", "files").ok, "empty file list rejected");
  assert(!validateReleaseFileList(["evil.exe"], "3.0.6", "expectedFiles").ok, "disallowed file rejected");
});

Deno.test("HMAC-SHA256 request verification enforces signature and replay window", async () => {
  const secret = "0123456789abcdef0123456789abcdef";
  const body = '{"action":"sign","version":"3.0.6","tag":"v3.0.6","files":["latest.json"]}';
  const now = 1_796_300_000;
  const sig = toHex(await hmacSha256(secret, `${now}.${body}`));

  const ok = await verifySignedRequest(secret, String(now), sig, body, now + 30);
  assert(ok.ok, "valid signature within 5 min succeeds");

  const tampered = await verifySignedRequest(secret, String(now), sig, `${body} `, now + 10);
  assert(!tampered.ok && tampered.status === 401, "tampered body rejected");

  const expired = await verifySignedRequest(secret, String(now - 301), sig, body, now);
  assert(!expired.ok && expired.status === 401, "expired timestamp rejected");

  const wrongKey = await verifySignedRequest("fedcba9876543210fedcba9876543210", String(now), sig, body, now);
  assert(!wrongKey.ok && wrongKey.status === 401, "wrong secret rejected");
});

Deno.test("notes sanitization normalizes newlines and truncates at 1000 chars", () => {
  assert(sanitizeNotes("  a\r\nb  ") === "a\nb", "CRLF normalized");
  assert(Array.from(sanitizeNotes("é".repeat(1200))).length === 1001, "truncated to 1000 + ellipsis");
});

Deno.test("release pruning keeps newest tags and channel-referenced releases", () => {
  const listing = ["channels", "latest.json", "v3.0.7", "v3.0.6", "v3.0.5", "v3.0.5-beta.1"];
  const ordered = releaseTagsFromListing(listing);
  assert(
    JSON.stringify(ordered) === JSON.stringify(["v3.0.7", "v3.0.6", "v3.0.5", "v3.0.5-beta.1"]),
    "newest first, non-release entries ignored",
  );
  assert(isReleaseTag("v3.0.7"), "stable release tag accepted");
  assert(isReleaseTag("v3.0.7-beta.2"), "beta release tag accepted");
  assert(!isReleaseTag("v3.0.7/../channels"), "path traversal rejected");
  assert(!isReleaseTag("channels"), "channel folder is not a release tag");

  const protectedOld = selectTagsToDelete(listing, 2, ["v3.0.5"]);
  assert(JSON.stringify(protectedOld) === JSON.stringify(["v3.0.5-beta.1"]), "protected old tag survives");

  const keepThree = selectTagsToDelete(listing, 3, []);
  assert(JSON.stringify(keepThree) === JSON.stringify(["v3.0.5-beta.1"]), "older beta is deleted");

  const withBetaHistory = [
    "v0.4.0",
    "v0.4.0-beta.3",
    "v0.4.0-beta.2",
    "v0.4.0-beta.1",
    "v0.3.0",
  ];
  assert(
    JSON.stringify(selectTagsToDelete(withBetaHistory, 5, ["v0.4.0"])) ===
      JSON.stringify(["v0.4.0-beta.3", "v0.4.0-beta.2", "v0.4.0-beta.1"]),
    "prereleases superseded by stable are deleted even within keep limit",
  );
  assert(
    JSON.stringify(
      selectTagsToDelete(["v0.4.1-beta.1", ...withBetaHistory], 5, ["v0.4.1-beta.1", "v0.4.0"]),
    ) === JSON.stringify(["v0.4.0-beta.3", "v0.4.0-beta.2", "v0.4.0-beta.1"]),
    "newer prerelease stays while older prereleases are removed",
  );
  assert(
    JSON.stringify(selectTagsToDelete(withBetaHistory, 5, ["v0.4.0", "v0.4.0-beta.3"])) ===
      JSON.stringify(["v0.4.0-beta.2", "v0.4.0-beta.1"]),
    "protected prerelease is preserved while unpinned prereleases are deleted",
  );
  assert(
    selectTagsToDelete(["v0.4.0-beta.3", "v0.4.0-beta.2", "v0.4.0-beta.1", "v0.3.0"], 5, ["v0.4.0-beta.3", "v0.3.0"]).length === 0,
    "prereleases newer than latest stable are kept within keep limit",
  );

  assert(selectTagsToDelete(["v3.0.7"], 3, []).length === 0, "nothing to delete");
});

Deno.test("release index entries infer primary channel and sort newest-first", () => {
  assert(primaryChannelForVersion("0.2.0") === "stable", "stable primary channel");
  assert(primaryChannelForVersion("0.2.1-beta") === "beta", "beta primary channel");
  assert(primaryChannelForVersion("0.2.1-alpha.1") === "alpha", "alpha primary channel");

  const sorted = sortReleaseIndexEntries([
    {
      version: "0.1.0",
      tag: "v0.1.0",
      channel: "stable",
      prerelease: false,
      manifest_url: "https://example.com/v0.1.0/latest.json",
      notes: "",
    },
    {
      version: "0.2.1-beta",
      tag: "v0.2.1-beta",
      channel: "beta",
      prerelease: true,
      manifest_url: "https://example.com/v0.2.1-beta/latest.json",
      notes: "",
    },
    {
      version: "0.2.0",
      tag: "v0.2.0",
      channel: "stable",
      prerelease: false,
      manifest_url: "https://example.com/v0.2.0/latest.json",
      notes: "",
    },
    {
      version: "0.2.0",
      tag: "v0.2.0",
      channel: "stable",
      prerelease: false,
      manifest_url: "https://example.com/v0.2.0/latest.json",
      notes: "dup",
    },
  ]);
  assert(
    JSON.stringify(sorted.map((r) => r.tag)) === JSON.stringify(["v0.2.1-beta", "v0.2.0", "v0.1.0"]),
    "deduplicated and sorted newest-first",
  );
});

Deno.test("promote binding must name exactly the expected files with sound hashes and sizes", () => {
  const files = ["latest.json", "KikuLink-3.0.6-win64-setup.exe"];
  const goodHash = "a".repeat(64);
  const ok = parseExpectedBinding(
    { "latest.json": goodHash.toUpperCase(), "KikuLink-3.0.6-win64-setup.exe": "b".repeat(64) },
    { "latest.json": 123, "KikuLink-3.0.6-win64-setup.exe": 456 },
    files,
  );
  assert(ok.ok && ok.value.hashes.get("latest.json") === goodHash, "valid binding, hash normalised");
  assert(ok.ok && ok.value.sizes.get("KikuLink-3.0.6-win64-setup.exe") === 456, "valid binding, size kept");
  assert(!parseExpectedBinding(undefined, {}, files).ok, "hashes required");
  assert(!parseExpectedBinding({ "latest.json": goodHash }, { "latest.json": 1 }, files).ok, "missing file rejected");
  assert(
    !parseExpectedBinding(
      { "latest.json": goodHash, "KikuLink-3.0.6-win64-setup.exe": goodHash, "evil.bin": goodHash },
      { "latest.json": 1, "KikuLink-3.0.6-win64-setup.exe": 2, "evil.bin": 3 },
      files,
    ).ok,
    "extra file rejected",
  );
  assert(
    !parseExpectedBinding(
      { "latest.json": "xyz", "KikuLink-3.0.6-win64-setup.exe": goodHash },
      { "latest.json": 1, "KikuLink-3.0.6-win64-setup.exe": 2 },
      files,
    ).ok,
    "non-hex hash rejected",
  );
  assert(
    !parseExpectedBinding(
      { "latest.json": goodHash, "KikuLink-3.0.6-win64-setup.exe": goodHash },
      { "latest.json": -1, "KikuLink-3.0.6-win64-setup.exe": 2 },
      files,
    ).ok,
    "negative size rejected",
  );
});

function b64(text: string): string {
  const bytes = new TextEncoder().encode(text);
  let bin = "";
  for (const b of bytes) bin += String.fromCharCode(b);
  return btoa(bin);
}

Deno.test("signature trusted comment fields parse only the Tauri layout", () => {
  const text =
    "untrusted comment: signature from tauri secret key\nQUJD\ntrusted comment: timestamp:1\tfile:setup.exe\tversion:3.0.6\nREVG";
  assert(
    JSON.stringify(signatureTrustedFields(b64(text))) === JSON.stringify({ file: "setup.exe", version: "3.0.6" }),
    "fields parsed",
  );
  assert(
    JSON.stringify(signatureTrustedFields(b64(text + "\n"))) === JSON.stringify({ file: "setup.exe", version: "3.0.6" }),
    "a trailing newline (as the signer writes) is accepted",
  );
  assert(signatureTrustedFields("not-base64") === null, "garbage rejected");
  assert(signatureTrustedFields(b64("untrusted comment: x\nQUJD")) === null, "short text rejected");
});

Deno.test("latest.json platform entries bind the installer, signature, sig file and portable archive", () => {
  const base = "https://example.supabase.co/storage/v1/object/public/kikulink-releases";
  const tag = "v3.0.6";
  const setup = "KikuLink-3.0.6-win64-setup.exe";
  const sig = `${setup}.sig`;
  const portable = "KikuLink-3.0.6-win64-portable.7z";
  const files = new Set(["latest.json", setup, sig, portable]);
  const signature = b64(
    [
      "untrusted comment: signature from tauri secret key",
      "QUJD",
      `trusted comment: timestamp:1796000000\tfile:${setup}\tversion:3.0.6`,
      "REVG",
    ].join("\n"),
  );
  const good = {
    url: `${base}/${tag}/${setup}`,
    signature,
    sha256: "a".repeat(64),
    size: 100,
    portable: { url: `${base}/${tag}/${portable}`, sha256: "b".repeat(64), size: 200 },
    sig: { url: `${base}/${tag}/${sig}`, size: 460 },
  };
  const check = (info: unknown, expected: Set<string> = files) =>
    validateManifestPlatform("windows-x86_64", info, "3.0.6", base, tag, expected);
  assert(check(good).ok, "valid platform entry");
  assert(!check({ ...good, signature: "not base64!" }).ok, "broken signature rejected");
  assert(
    !check({
      ...good,
      signature: b64(
        ["untrusted comment: x", "QUJD", "trusted comment: timestamp:1\tfile:other.exe\tversion:3.0.6", "REVG"].join("\n"),
      ),
    }).ok,
    "signature for another file rejected",
  );
  assert(
    !check({
      ...good,
      signature: b64(
        ["untrusted comment: x", "QUJD", `trusted comment: timestamp:1\tfile:${setup}\tversion:3.0.5`, "REVG"].join(
          "\n",
        ),
      ),
    }).ok,
    "signature for another version rejected",
  );
  const noSig: Record<string, unknown> = { ...good };
  delete noSig.sig;
  assert(!check(noSig).ok, "missing sig entry rejected");
  assert(!check({ ...good, sig: { url: `${base}/${tag}/${setup}`, size: 460 } }).ok, "sig pointing at setup rejected");
  assert(!check({ ...good, sig: { url: "https://example.invalid/setup.exe.sig", size: 460 } }).ok, "sig on another host rejected");
  assert(
    !check({ ...good, portable: { url: `${base}/${tag}/KikuLink-3.0.6-win64-symbols.7z`, size: 1 } }).ok,
    "portable pointing at symbols rejected",
  );
  assert(
    !check({ ...good, portable: { url: `${base}/${tag}/other.7z`, size: 1 } }).ok,
    "portable not among promoted files rejected",
  );
  assert(!check({ ...good, sig: { url: `${base}/${tag}/${sig}`, size: 0 } }).ok, "zero sig size rejected");
  assert(!check(good, new Set(["latest.json", setup])).ok, "missing promoted sig file rejected");

  const binding = {
    hashes: new Map([
      ["latest.json", "c".repeat(64)],
      [setup, "a".repeat(64)],
      [sig, "d".repeat(64)],
      [portable, "b".repeat(64)],
    ]),
    sizes: new Map([
      ["latest.json", 50],
      [setup, 100],
      [sig, 460],
      [portable, 200],
    ]),
  };
  assert(
    validateManifestPlatform("windows-x86_64", good, "3.0.6", base, tag, files, binding).ok,
    "manifest matching verified binding passes",
  );
  assert(
    !validateManifestPlatform(
      "windows-x86_64",
      { ...good, sha256: "f".repeat(64) },
      "3.0.6",
      base,
      tag,
      files,
      binding,
    ).ok,
    "manifest setup sha256 mismatch against binding rejected",
  );
  assert(
    !validateManifestPlatform(
      "windows-x86_64",
      { ...good, portable: { ...good.portable, size: 999 } },
      "3.0.6",
      base,
      tag,
      files,
      binding,
    ).ok,
    "manifest portable size mismatch against binding rejected",
  );
});

Deno.test("request body limit counts UTF-8 bytes, not characters", async () => {
  const request = (body: string) => new Request("https://example.test/", { method: "POST", body });
  assert((await readBodyLimited(request("ก".repeat(30)), 80)) === null, "multi-byte body over the byte limit rejected");
  const ok = await readBodyLimited(request("ก".repeat(30)), 90);
  assert(ok !== null && ok.byteLength === 90, "body at the byte limit accepted");
  assert((await readBodyLimited(request("abc"), 2)) === null, "short body over the limit rejected");
  const small = await readBodyLimited(request('{"a":1}'), 16);
  assert(small !== null && new TextDecoder().decode(small) === '{"a":1}', "small body read whole");
  const declared = new Request("https://example.test/", {
    method: "POST",
    body: "abc",
    headers: { "content-length": "3" },
  });
  assert((await readBodyLimited(declared, 2)) === null, "declared content-length over the limit rejected");
});

Deno.test("nonce claim fails closed when the store cannot be written", async () => {
  const seen: string[] = [];
  const store = (result: { error: { message: string } | null } | Error) => ({
    upload: (path: string) => {
      seen.push(path);
      return result instanceof Error ? Promise.reject(result) : Promise.resolve(result);
    },
  });
  assert((await claimNonce(store({ error: null }), "123", "ab")) === "ok", "first request accepted");
  assert(
    (await claimNonce(store({ error: { message: "The resource already exists" } }), "123", "ab")) === "replay",
    "stored nonce is a replay",
  );
  assert(
    (await claimNonce(store({ error: { message: "service unavailable" } }), "123", "ab")) === "unavailable",
    "store error refuses the request",
  );
  assert(
    (await claimNonce(store(new Error("network down")), "123", "ab")) === "unavailable",
    "thrown error refuses the request",
  );
  assert(seen[0].startsWith("nonces/") && seen[0].length === 71, "nonce path is the sha256 hex digest");
  assert(seen[0] === seen[1], "the same request maps to the same nonce");

  // Case, surrounding whitespace, and leading zeros in timestamp must canonicalize
  // to the exact same nonce path so replay protection cannot be bypassed.
  const variantSeen: string[] = [];
  const variantStore = {
    upload: (path: string) => {
      variantSeen.push(path);
      return Promise.resolve({ error: { message: "conflict", statusCode: "409" } });
    },
  };
  assert((await claimNonce(variantStore, " 00123 ", " AB ")) === "replay", "409 statusCode treated as replay");
  assert(variantSeen[0] === seen[0], "normalized timestamp/signature maps to the identical nonce path");
});

Deno.test("manifest platform urls must be one plain file under the tag prefix", () => {
  const base = "https://example.supabase.co/storage/v1/object/public/kikulink-releases";
  assert(
    manifestPlatformFile(`${base}/v3.0.6/KikuLink-3.0.6-win64-setup.exe`, base, "v3.0.6") ===
      "KikuLink-3.0.6-win64-setup.exe",
    "plain installer url",
  );
  assert(manifestPlatformFile(`${base}/v3.0.6/sub/setup.exe`, base, "v3.0.6") === null, "nested path rejected");
  assert(manifestPlatformFile(`${base}/v3.0.6/setup.exe?x=1`, base, "v3.0.6") === null, "query rejected");
  assert(manifestPlatformFile(`${base}/v3.0.6/%2e%2e/setup.exe`, base, "v3.0.6") === null, "encoded traversal rejected");
  assert(manifestPlatformFile(`https://example.invalid/v3.0.6/setup.exe`, base, "v3.0.6") === null, "other host rejected");
  assert(manifestPlatformFile(`${base}/v3.0.5/setup.exe`, base, "v3.0.6") === null, "other tag rejected");
});
