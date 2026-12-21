import { createClient } from "npm:@supabase/supabase-js";
import {
  DEFAULT_RATE_LIMIT,
  DEFAULT_RATE_WINDOW_SECONDS,
  MAX_BODY_BYTES,
  clientIpFromHeaders,
  compatDedupFingerprint,
  hmacSha256Hex,
  readBodyLimited,
  utcDayString,
  validateCompatReport,
} from "./logic.ts";

const CORS_HEADERS: Record<string, string> = {
  "Access-Control-Allow-Origin": "*",
  "Access-Control-Allow-Methods": "POST, OPTIONS",
  "Access-Control-Allow-Headers": "content-type",
};

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      ...CORS_HEADERS,
      "Content-Type": "application/json; charset=utf-8",
      "Cache-Control": "no-store",
    },
  });
}

function parsePositiveIntEnv(name: string, fallback: number): number {
  const raw = Deno.env.get(name);
  if (!raw) return fallback;
  const parsed = Number.parseInt(raw, 10);
  return Number.isSafeInteger(parsed) && parsed > 0 ? parsed : fallback;
}

Deno.serve(async (req: Request) => {
  if (req.method === "OPTIONS") {
    return new Response(null, { status: 204, headers: CORS_HEADERS });
  }
  if (req.method !== "POST") {
    return jsonResponse({ ok: false, error: "Method not allowed" }, 405);
  }

  const contentType = req.headers.get("content-type")?.toLowerCase() ?? "";
  if (!contentType.includes("application/json")) {
    return jsonResponse({ ok: false, error: "Content-Type must be application/json" }, 415);
  }

  const supabaseUrl = Deno.env.get("SUPABASE_URL")?.replace(/\/+$/, "");
  const serviceRoleKey = Deno.env.get("SUPABASE_SERVICE_ROLE_KEY");
  if (!supabaseUrl || !serviceRoleKey) {
    return jsonResponse({ ok: false, error: "Server misconfigured" }, 500);
  }

  const bodyRes = await readBodyLimited(req, MAX_BODY_BYTES);
  if (!bodyRes.ok) {
    const status = bodyRes.error === "Payload too large" ? 413 : 400;
    return jsonResponse({ ok: false, error: bodyRes.error }, status);
  }

  let parsed: unknown;
  try {
    parsed = JSON.parse(bodyRes.value);
  } catch {
    return jsonResponse({ ok: false, error: "Invalid JSON" }, 400);
  }

  const valid = validateCompatReport(parsed);
  if (!valid.ok) {
    return jsonResponse({ ok: false, error: valid.error }, 400);
  }

  // Derive keyed hashes without ever storing the raw client IP in Postgres.
  const hashSecret = Deno.env.get("KIKULINK_COMPAT_HASH_SECRET")?.trim() || serviceRoleKey;
  const day = utcDayString();
  const ip = clientIpFromHeaders(req.headers);
  const rateBucket = await hmacSha256Hex(hashSecret, `rate:${day}:${ip}`);
  const dedupHash = await hmacSha256Hex(
    hashSecret,
    `dedup:${day}:${ip}:${compatDedupFingerprint(valid.value)}`,
  );

  const rateLimit = parsePositiveIntEnv("KIKULINK_COMPAT_RATE_LIMIT", DEFAULT_RATE_LIMIT);
  const rateWindow = parsePositiveIntEnv("KIKULINK_COMPAT_RATE_WINDOW_SECONDS", DEFAULT_RATE_WINDOW_SECONDS);

  const supabase = createClient(supabaseUrl, serviceRoleKey, {
    auth: { persistSession: false, autoRefreshToken: false },
  });

  const { data, error } = await supabase.rpc("submit_compat_report", {
    p_rate_bucket: rateBucket,
    p_rate_limit: rateLimit,
    p_window_seconds: rateWindow,
    p_report: {
      ...valid.value,
      dedup_hash: dedupHash,
    },
  });

  if (error) {
    console.error("submit_compat_report rpc failed:", error.message);
    return jsonResponse({ ok: false, error: "Failed to record report" }, 500);
  }

  const status = (data as { status?: string } | null)?.status;
  if (status === "rate_limited") {
    return jsonResponse({ ok: false, error: "Rate limit exceeded" }, 429);
  }
  if (status === "duplicate") {
    return jsonResponse({ ok: true, status: "duplicate" }, 200);
  }
  return jsonResponse({ ok: true, status: "recorded" }, 201);
});
