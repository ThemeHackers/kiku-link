export const MAX_BODY_BYTES = 16_384;
export const MAX_OFFERED_CODECS = 24;
export const DEFAULT_RATE_LIMIT = 30;
export const DEFAULT_RATE_WINDOW_SECONDS = 3_600;

export const ALLOWED_ARCHES = ["x64", "arm64", "other"] as const;
export const ALLOWED_CHANNELS = ["stable", "beta", "alpha", "dev"] as const;
export const ALLOWED_INSTALL_MODES = ["installer", "portable", "service", "unknown"] as const;
export const ALLOWED_DRIVERS = ["winusb", "own_driver", "bluetooth", "other", "none", "unknown"] as const;
export const ALLOWED_FW_STATUSES = [
  "present",
  "from_driver",
  "missing",
  "invalid",
  "rom",
  "not_needed",
  "unknown",
] as const;
export const ALLOWED_LE_MODES = ["classic", "le", "both", "asha", "unknown"] as const;
export const ALLOWED_TRANSPORTS = ["a2dp", "le_audio", "asha", "unknown"] as const;
export const ALLOWED_OUTCOMES = ["connected", "fallback", "failed"] as const;
export const ALLOWED_CODEC_STOP_KINDS = [
  "unsupported",
  "settings_unsupported",
  "in_use",
  "refused",
] as const;

export const ALLOWED_CODECS = [
  "auto",
  "sbc",
  "sbcxq",
  "aac",
  "aptx",
  "aptxhd",
  "aptxll",
  "aptxad",
  "ldac",
  "lhdcv5",
  "opus",
  "opus05",
  "faststream",
  "ssc",
  "lc3",
  "lc3_ll",
  "lc3_game",
] as const;

const ALLOWED_KEYS = new Set([
  "app_version",
  "arch",
  "channel",
  "install_mode",
  "windows_build",
  "adapter_vid",
  "adapter_pid",
  "adapter_vendor",
  "adapter_chip",
  "adapter_bt_version",
  "adapter_le_audio",
  "adapter_driver",
  "adapter_fw_status",
  "device_oui",
  "device_model",
  "device_vendor",
  "le_mode",
  "transport",
  "multi_adapter",
  "offered_codecs",
  "requested_codec",
  "selected_codec",
  "fallback_occurred",
  "sample_rate_hz",
  "bit_depth",
  "bitrate_kbps",
  "abr",
  "low_latency",
  "outcome",
  "error_code",
  "codec_stop_kind",
]);

const SEMVER_RE = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/;
const HEX4_RE = /^[0-9A-Fa-f]{4}$/;
const OUI_RE = /^([0-9A-Fa-f]{2}):([0-9A-Fa-f]{2}):([0-9A-Fa-f]{2})$/;
const ERROR_CODE_RE = /^[a-z0-9._-]+$/;
const BT_VERSION_RE = /^[0-9]+(?:\.[0-9]+){0,2}$/;

// Patterns scrubbed or rejected to prevent accidental PII leakage
const FULL_MAC_RE = /(?:[0-9A-Fa-f]{2}[:-]){5}[0-9A-Fa-f]{2}/;
const WIN_USER_PATH_RE = /[A-Za-z]:\\+Users\\+[^\s\\]+/i;
const SID_RE = /S-1-5-\d+(?:-\d+)+/i;
const EMAIL_RE = /\b[^\s@]+@[^\s@]+\.[^\s@]+\b/;
const MASK_PLACEHOLDER_RE = /<(?:addr-\d+|adapter|device-\d+|path|sid|computer)>/i;

export interface ValidatedCompatReport {
  app_version: string;
  arch: (typeof ALLOWED_ARCHES)[number];
  channel: (typeof ALLOWED_CHANNELS)[number];
  install_mode: (typeof ALLOWED_INSTALL_MODES)[number];
  windows_build: number;
  adapter_vid: string;
  adapter_pid: string;
  adapter_vendor: string;
  adapter_chip: string | null;
  adapter_bt_version: string | null;
  adapter_le_audio: boolean | null;
  adapter_driver: (typeof ALLOWED_DRIVERS)[number];
  adapter_fw_status: (typeof ALLOWED_FW_STATUSES)[number];
  device_oui: string;
  device_model: string;
  device_vendor: string | null;
  le_mode: (typeof ALLOWED_LE_MODES)[number];
  transport: (typeof ALLOWED_TRANSPORTS)[number];
  multi_adapter: boolean;
  offered_codecs: string[];
  requested_codec: string | null;
  selected_codec: string | null;
  fallback_occurred: boolean;
  sample_rate_hz: number | null;
  bit_depth: number | null;
  bitrate_kbps: number | null;
  abr: boolean | null;
  low_latency: boolean | null;
  outcome: (typeof ALLOWED_OUTCOMES)[number];
  error_code: string | null;
  codec_stop_kind: (typeof ALLOWED_CODEC_STOP_KINDS)[number] | null;
}

export type ValidationResult<T> = { ok: true; value: T } | { ok: false; error: string };

const textEncoder = new TextEncoder();

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isOneOf<T extends readonly string[]>(value: unknown, allowed: T): value is T[number] {
  return typeof value === "string" && (allowed as readonly string[]).includes(value);
}

function sanitizeText(raw: string, maxLen: number): string {
  let cleaned = "";
  for (const ch of raw) {
    const code = ch.charCodeAt(0);
    if (code >= 0x20 && code !== 0x7f) {
      cleaned += ch;
    }
  }
  cleaned = cleaned.replace(/\s+/g, " ").trim();
  if (cleaned.length > maxLen) {
    cleaned = cleaned.slice(0, maxLen).trim();
  }
  return cleaned;
}

function containsSensitivePattern(text: string): boolean {
  return (
    FULL_MAC_RE.test(text) ||
    WIN_USER_PATH_RE.test(text) ||
    SID_RE.test(text) ||
    EMAIL_RE.test(text) ||
    MASK_PLACEHOLDER_RE.test(text)
  );
}

function optionalBool(obj: Record<string, unknown>, key: string): ValidationResult<boolean | null> {
  if (!(key in obj) || obj[key] === null || obj[key] === undefined) return { ok: true, value: null };
  if (typeof obj[key] !== "boolean") return { ok: false, error: `${key} must be a boolean` };
  return { ok: true, value: obj[key] as boolean };
}

function optionalInt(
  obj: Record<string, unknown>,
  key: string,
  min: number,
  max: number,
): ValidationResult<number | null> {
  if (!(key in obj) || obj[key] === null || obj[key] === undefined) return { ok: true, value: null };
  const val = obj[key];
  if (typeof val !== "number" || !Number.isSafeInteger(val) || val < min || val > max) {
    return { ok: false, error: `${key} must be an integer between ${min} and ${max}` };
  }
  return { ok: true, value: val };
}

function optionalCodec(obj: Record<string, unknown>, key: string): ValidationResult<string | null> {
  if (!(key in obj) || obj[key] === null || obj[key] === undefined || obj[key] === "") {
    return { ok: true, value: null };
  }
  if (typeof obj[key] !== "string") return { ok: false, error: `${key} must be a string` };
  const norm = (obj[key] as string).trim().toLowerCase();
  if (!(ALLOWED_CODECS as readonly string[]).includes(norm)) {
    return { ok: false, error: `${key} is not a recognized codec key` };
  }
  return { ok: true, value: norm };
}

export function validateCompatReport(input: unknown): ValidationResult<ValidatedCompatReport> {
  if (!isPlainRecord(input)) {
    return { ok: false, error: "Payload must be a JSON object" };
  }

  for (const key of Object.keys(input)) {
    if (!ALLOWED_KEYS.has(key)) {
      return { ok: false, error: `Unknown field: ${key}` };
    }
  }

  // App / OS
  const appVersion = typeof input.app_version === "string" ? input.app_version.trim() : "";
  if (!SEMVER_RE.test(appVersion)) {
    return { ok: false, error: "app_version must be a valid semantic version" };
  }
  if (!isOneOf(input.arch, ALLOWED_ARCHES)) {
    return { ok: false, error: "arch must be x64, arm64, or other" };
  }
  if (!isOneOf(input.channel, ALLOWED_CHANNELS)) {
    return { ok: false, error: "channel must be stable, beta, alpha, or dev" };
  }
  if (!isOneOf(input.install_mode, ALLOWED_INSTALL_MODES)) {
    return { ok: false, error: "install_mode must be installer, portable, service, or unknown" };
  }
  const winBuildRes = optionalInt(input, "windows_build", 0, 200_000);
  if (!winBuildRes.ok || winBuildRes.value === null) {
    return { ok: false, error: "windows_build must be an integer between 0 and 200000" };
  }

  // Adapter
  const vidRaw = typeof input.adapter_vid === "string" ? input.adapter_vid.trim() : "";
  const pidRaw = typeof input.adapter_pid === "string" ? input.adapter_pid.trim() : "";
  if (!HEX4_RE.test(vidRaw) || !HEX4_RE.test(pidRaw)) {
    return { ok: false, error: "adapter_vid and adapter_pid must be 4-digit hex strings" };
  }
  const adapterVendorRaw = typeof input.adapter_vendor === "string" ? input.adapter_vendor : "";
  const adapterVendor = sanitizeText(adapterVendorRaw, 40) || "Unknown";
  if (containsSensitivePattern(adapterVendor)) {
    return { ok: false, error: "adapter_vendor contains disallowed identifier text" };
  }

  let adapterChip: string | null = null;
  if (input.adapter_chip !== undefined && input.adapter_chip !== null && input.adapter_chip !== "") {
    if (typeof input.adapter_chip !== "string") return { ok: false, error: "adapter_chip must be a string" };
    const chip = sanitizeText(input.adapter_chip, 64);
    if (chip && containsSensitivePattern(chip)) {
      return { ok: false, error: "adapter_chip contains disallowed identifier text" };
    }
    adapterChip = chip || null;
  }

  let adapterBtVersion: string | null = null;
  if (
    input.adapter_bt_version !== undefined &&
    input.adapter_bt_version !== null &&
    input.adapter_bt_version !== ""
  ) {
    if (typeof input.adapter_bt_version !== "string") {
      return { ok: false, error: "adapter_bt_version must be a string" };
    }
    const ver = input.adapter_bt_version.trim();
    if (!BT_VERSION_RE.test(ver)) {
      return { ok: false, error: "adapter_bt_version must be a numeric version like 5.3" };
    }
    adapterBtVersion = ver;
  }

  const adapterLeAudio = optionalBool(input, "adapter_le_audio");
  if (!adapterLeAudio.ok) return adapterLeAudio;

  if (!isOneOf(input.adapter_driver, ALLOWED_DRIVERS)) {
    return { ok: false, error: "Invalid adapter_driver" };
  }
  if (!isOneOf(input.adapter_fw_status, ALLOWED_FW_STATUSES)) {
    return { ok: false, error: "Invalid adapter_fw_status" };
  }

  // Device (strictly OUI 3 bytes + scrubbed model, never full MAC)
  let deviceOui = "";
  if (input.device_oui !== undefined && input.device_oui !== null && input.device_oui !== "") {
    if (typeof input.device_oui !== "string") return { ok: false, error: "device_oui must be a string" };
    const trimmed = input.device_oui.trim().toUpperCase();
    const m = OUI_RE.exec(trimmed);
    if (!m) return { ok: false, error: "device_oui must be XX:XX:XX (first 3 bytes only)" };
    deviceOui = `${m[1]}:${m[2]}:${m[3]}`;
  }

  let deviceModel = "";
  if (input.device_model !== undefined && input.device_model !== null && input.device_model !== "") {
    if (typeof input.device_model !== "string") return { ok: false, error: "device_model must be a string" };
    const cleaned = sanitizeText(input.device_model, 80);
    if (cleaned && containsSensitivePattern(cleaned)) {
      deviceModel = "";
    } else {
      deviceModel = cleaned;
    }
  }

  let deviceVendor: string | null = null;
  if (input.device_vendor !== undefined && input.device_vendor !== null && input.device_vendor !== "") {
    if (typeof input.device_vendor !== "string") return { ok: false, error: "device_vendor must be a string" };
    const cleaned = sanitizeText(input.device_vendor, 40).toLowerCase();
    if (cleaned && !containsSensitivePattern(cleaned)) {
      deviceVendor = cleaned;
    }
  }

  // Codec & Mode
  if (!isOneOf(input.le_mode, ALLOWED_LE_MODES)) {
    return { ok: false, error: "Invalid le_mode" };
  }
  if (!isOneOf(input.transport, ALLOWED_TRANSPORTS)) {
    return { ok: false, error: "Invalid transport" };
  }
  const multiAdapter = input.multi_adapter === undefined ? false : input.multi_adapter;
  if (typeof multiAdapter !== "boolean") {
    return { ok: false, error: "multi_adapter must be a boolean" };
  }

  const offeredCodecs: string[] = [];
  if (input.offered_codecs !== undefined && input.offered_codecs !== null) {
    if (!Array.isArray(input.offered_codecs) || input.offered_codecs.length > MAX_OFFERED_CODECS) {
      return { ok: false, error: `offered_codecs must be an array of at most ${MAX_OFFERED_CODECS} items` };
    }
    const seen = new Set<string>();
    for (const item of input.offered_codecs) {
      if (typeof item !== "string") return { ok: false, error: "offered_codecs entries must be strings" };
      const key = item.trim().toLowerCase();
      if (!(ALLOWED_CODECS as readonly string[]).includes(key)) {
        return { ok: false, error: `Unrecognized offered codec: ${key}` };
      }
      if (!seen.has(key)) {
        seen.add(key);
        offeredCodecs.push(key);
      }
    }
    offeredCodecs.sort();
  }

  const requestedCodec = optionalCodec(input, "requested_codec");
  if (!requestedCodec.ok) return requestedCodec;
  const selectedCodec = optionalCodec(input, "selected_codec");
  if (!selectedCodec.ok) return selectedCodec;

  const fallbackOccurred = input.fallback_occurred === undefined ? false : input.fallback_occurred;
  if (typeof fallbackOccurred !== "boolean") {
    return { ok: false, error: "fallback_occurred must be a boolean" };
  }

  const sampleRate = optionalInt(input, "sample_rate_hz", 8_000, 384_000);
  if (!sampleRate.ok) return sampleRate;
  const bitDepth = optionalInt(input, "bit_depth", 8, 32);
  if (!bitDepth.ok) return bitDepth;
  const bitrateKbps = optionalInt(input, "bitrate_kbps", 0, 4_000);
  if (!bitrateKbps.ok) return bitrateKbps;
  const abr = optionalBool(input, "abr");
  if (!abr.ok) return abr;
  const lowLatency = optionalBool(input, "low_latency");
  if (!lowLatency.ok) return lowLatency;

  if (!isOneOf(input.outcome, ALLOWED_OUTCOMES)) {
    return { ok: false, error: "outcome must be connected, fallback, or failed" };
  }

  let errorCode: string | null = null;
  if (input.error_code !== undefined && input.error_code !== null && input.error_code !== "") {
    if (typeof input.error_code !== "string") return { ok: false, error: "error_code must be a string" };
    const code = input.error_code.trim().toLowerCase();
    if (code.length > 80 || !ERROR_CODE_RE.test(code)) {
      return { ok: false, error: "error_code must be a lowercase dot/underscore key up to 80 chars" };
    }
    errorCode = code;
  }

  let codecStopKind: (typeof ALLOWED_CODEC_STOP_KINDS)[number] | null = null;
  if (input.codec_stop_kind !== undefined && input.codec_stop_kind !== null && input.codec_stop_kind !== "") {
    if (!isOneOf(input.codec_stop_kind, ALLOWED_CODEC_STOP_KINDS)) {
      return { ok: false, error: "Invalid codec_stop_kind" };
    }
    codecStopKind = input.codec_stop_kind;
  }

  return {
    ok: true,
    value: {
      app_version: appVersion,
      arch: input.arch,
      channel: input.channel,
      install_mode: input.install_mode,
      windows_build: winBuildRes.value,
      adapter_vid: vidRaw.toUpperCase(),
      adapter_pid: pidRaw.toUpperCase(),
      adapter_vendor: adapterVendor,
      adapter_chip: adapterChip,
      adapter_bt_version: adapterBtVersion,
      adapter_le_audio: adapterLeAudio.value,
      adapter_driver: input.adapter_driver,
      adapter_fw_status: input.adapter_fw_status,
      device_oui: deviceOui,
      device_model: deviceModel,
      device_vendor: deviceVendor,
      le_mode: input.le_mode,
      transport: input.transport,
      multi_adapter: multiAdapter,
      offered_codecs: offeredCodecs,
      requested_codec: requestedCodec.value,
      selected_codec: selectedCodec.value,
      fallback_occurred: fallbackOccurred,
      sample_rate_hz: sampleRate.value,
      bit_depth: bitDepth.value,
      bitrate_kbps: bitrateKbps.value,
      abr: abr.value,
      low_latency: lowLatency.value,
      outcome: input.outcome,
      error_code: errorCode,
      codec_stop_kind: codecStopKind,
    },
  };
}

export async function readBodyLimited(req: Request, maxBytes = MAX_BODY_BYTES): Promise<ValidationResult<string>> {
  const contentLength = req.headers.get("content-length");
  if (contentLength) {
    const parsed = Number.parseInt(contentLength, 10);
    if (Number.isFinite(parsed) && parsed > maxBytes) {
      return { ok: false, error: "Payload too large" };
    }
  }
  const reader = req.body?.getReader();
  if (!reader) return { ok: false, error: "Empty request body" };

  const chunks: Uint8Array[] = [];
  let total = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      total += value.byteLength;
      if (total > maxBytes) {
        await reader.cancel();
        return { ok: false, error: "Payload too large" };
      }
      chunks.push(value);
    }
  } catch {
    return { ok: false, error: "Failed to read request body" };
  }

  const merged = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    merged.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return { ok: true, value: new TextDecoder().decode(merged) };
}

export async function hmacSha256Hex(secret: string, message: string): Promise<string> {
  const key = await crypto.subtle.importKey(
    "raw",
    textEncoder.encode(secret),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const sig = new Uint8Array(await crypto.subtle.sign("HMAC", key, textEncoder.encode(message)));
  return Array.from(sig, (b) => b.toString(16).padStart(2, "0")).join("");
}

export function clientIpFromHeaders(headers: Headers): string {
  const cfIp = headers.get("cf-connecting-ip")?.trim();
  if (cfIp) return cfIp;
  const forwarded = headers.get("x-forwarded-for")?.split(",")[0]?.trim();
  if (forwarded) return forwarded;
  const realIp = headers.get("x-real-ip")?.trim();
  if (realIp) return realIp;
  return "unknown";
}

export function utcDayString(now = new Date()): string {
  return now.toISOString().slice(0, 10);
}

export function compatDedupFingerprint(report: ValidatedCompatReport): string {
  return [
    report.app_version,
    report.adapter_vid,
    report.adapter_pid,
    report.device_oui,
    report.le_mode,
    report.transport,
    report.outcome,
    report.requested_codec ?? "",
    report.selected_codec ?? "",
    report.sample_rate_hz ?? "",
    report.bit_depth ?? "",
    report.bitrate_kbps ?? "",
    report.error_code ?? "",
  ].join("|");
}
