import {
  compatDedupFingerprint,
  hmacSha256Hex,
  readBodyLimited,
  validateCompatReport,
} from "./logic.ts";

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(`Assertion failed: ${msg}`);
}

function validPayload(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    app_version: "3.2.0-beta.1",
    arch: "x64",
    channel: "beta",
    install_mode: "installer",
    windows_build: 26200,
    adapter_vid: "2357",
    adapter_pid: "0604",
    adapter_vendor: "Realtek",
    adapter_chip: "RTL8761BU",
    adapter_bt_version: "5.3",
    adapter_le_audio: false,
    adapter_driver: "winusb",
    adapter_fw_status: "present",
    device_oui: "ac:8e:bd",
    device_model: "Sony WH-1000XM4",
    device_vendor: "sony",
    le_mode: "both",
    transport: "a2dp",
    multi_adapter: false,
    offered_codecs: ["ldac", "aac", "sbc", "ldac"],
    requested_codec: "ldac",
    selected_codec: "ldac",
    fallback_occurred: false,
    sample_rate_hz: 96000,
    bit_depth: 24,
    bitrate_kbps: 990,
    abr: false,
    low_latency: false,
    outcome: "connected",
    error_code: null,
    codec_stop_kind: null,
    ...overrides,
  };
}

Deno.test("accepts and normalizes a valid compatibility report", () => {
  const res = validateCompatReport(validPayload());
  assert(res.ok, `expected ok, got ${res.ok ? "" : res.error}`);
  assert(res.value.device_oui === "AC:8E:BD", "OUI should be uppercased");
  assert(res.value.adapter_vid === "2357" && res.value.adapter_pid === "0604", "VID/PID preserved");
  assert(
    JSON.stringify(res.value.offered_codecs) === JSON.stringify(["aac", "ldac", "sbc"]),
    "offered_codecs should be deduplicated and sorted",
  );
});

Deno.test("rejects full MAC address in device_oui and unknown keys", () => {
  const fullMac = validateCompatReport(validPayload({ device_oui: "AC:8E:BD:11:22:33" }));
  assert(!fullMac.ok, "full MAC in device_oui must be rejected");

  const extraKey = validateCompatReport(validPayload({ username: "alice" }));
  assert(!extraKey.ok, "unknown keys must be rejected");
});

Deno.test("scrubs accidental PII from device_model and rejects PII in adapter_vendor", () => {
  const withMacInModel = validateCompatReport(
    validPayload({ device_model: "Headset AC:8E:BD:11:22:33" }),
  );
  assert(withMacInModel.ok, "report still accepted with scrubbed model");
  assert(withMacInModel.value.device_model === "", "device_model with full MAC must be cleared");

  const withPathInModel = validateCompatReport(
    validPayload({ device_model: "C:\\Users\\Alice\\Desktop\\bt" }),
  );
  assert(withPathInModel.ok, "report still accepted with scrubbed path");
  assert(withPathInModel.value.device_model === "", "device_model with user path must be cleared");

  const withEmailInVendor = validateCompatReport(
    validPayload({ adapter_vendor: "bob@example.com" }),
  );
  assert(!withEmailInVendor.ok, "adapter_vendor containing email must be rejected");
});

Deno.test("rejects invalid codecs, outcomes, and error codes", () => {
  assert(!validateCompatReport(validPayload({ selected_codec: "mp3" })).ok, "unknown codec rejected");
  assert(!validateCompatReport(validPayload({ outcome: "maybe" })).ok, "unknown outcome rejected");
  assert(!validateCompatReport(validPayload({ error_code: "bad spaces here" })).ok, "bad error_code rejected");
  assert(
    validateCompatReport(validPayload({ outcome: "failed", selected_codec: null, error_code: "codec.unsupported" })).ok,
    "failed report with error_code accepted",
  );
});

Deno.test("readBodyLimited rejects oversized payloads", async () => {
  const req = new Request("https://example.invalid", {
    method: "POST",
    body: "x".repeat(200),
  });
  const res = await readBodyLimited(req, 64);
  assert(!res.ok && res.error === "Payload too large", "oversized payload must be rejected");
});

Deno.test("hmacSha256Hex and dedup fingerprint are deterministic", async () => {
  const a = validateCompatReport(validPayload());
  const b = validateCompatReport(validPayload({ offered_codecs: ["sbc", "aac", "ldac"] }));
  assert(a.ok && b.ok, "both valid");
  assert(
    compatDedupFingerprint(a.value) === compatDedupFingerprint(b.value),
    "same core facts produce same fingerprint",
  );
  const h1 = await hmacSha256Hex("secret", "msg");
  const h2 = await hmacSha256Hex("secret", "msg");
  assert(h1.length === 64 && h1 === h2, "HMAC-SHA256 hex deterministic");
});
