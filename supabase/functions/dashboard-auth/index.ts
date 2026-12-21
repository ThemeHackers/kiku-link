import { createClient } from 'npm:@supabase/supabase-js';
import {
  IP_FAIL_LIMIT,
  MAX_BODY_BYTES,
  RATE_WINDOW_SECONDS,
  USER_FAIL_LIMIT,
  clientIpFromHeaders,
  hmacSha256Hex,
  parseAllowedOrigins,
  readBodyLimited,
  resolveCorsOrigin,
  validateAuthRequest,
} from './logic.ts';

function corsHeaders(allowOrigin: string | null): Record<string, string> {
  const headers: Record<string, string> = {
    'Access-Control-Allow-Methods': 'POST, OPTIONS',
    'Access-Control-Allow-Headers': 'content-type, authorization, apikey',
    'Access-Control-Max-Age': '600',
    Vary: 'Origin',
    'Cache-Control': 'no-store, no-cache, must-revalidate, max-age=0',
    Pragma: 'no-cache',
    'X-Content-Type-Options': 'nosniff',
  };
  if (allowOrigin) {
    headers['Access-Control-Allow-Origin'] = allowOrigin;
  }
  return headers;
}

function jsonResponse(body: unknown, status: number, allowOrigin: string | null, extra?: Record<string, string>): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      ...corsHeaders(allowOrigin),
      'Content-Type': 'application/json; charset=utf-8',
      ...extra,
    },
  });
}

function delayJitter(): Promise<void> {
  const ms = 450 + Math.floor(Math.random() * 200);
  return new Promise((resolve) => setTimeout(resolve, ms));
}

Deno.serve(async (req: Request) => {
  const allowedOrigins = parseAllowedOrigins(Deno.env.get('KIKULINK_DASH_ALLOWED_ORIGINS'));
  const originHeader = req.headers.get('origin');
  const allowOrigin = resolveCorsOrigin(originHeader, allowedOrigins);

  if (req.method === 'OPTIONS') {
    if (originHeader && !allowOrigin) {
      return new Response(null, { status: 403, headers: corsHeaders(null) });
    }
    return new Response(null, { status: 204, headers: corsHeaders(allowOrigin) });
  }

  if (originHeader && !allowOrigin) {
    return jsonResponse({ ok: false, error: 'Origin not allowed' }, 403, null);
  }

  if (req.method !== 'POST') {
    return jsonResponse({ ok: false, error: 'Method not allowed' }, 405, allowOrigin);
  }

  const contentType = req.headers.get('content-type')?.toLowerCase() ?? '';
  if (!contentType.includes('application/json')) {
    return jsonResponse({ ok: false, error: 'Content-Type must be application/json' }, 415, allowOrigin);
  }

  const supabaseUrl = Deno.env.get('SUPABASE_URL')?.replace(/\/+$/, '');
  const serviceRoleKey = Deno.env.get('SUPABASE_SERVICE_ROLE_KEY');
  const anonKey = Deno.env.get('SUPABASE_ANON_KEY');
  if (!supabaseUrl || !serviceRoleKey || !anonKey) {
    return jsonResponse({ ok: false, error: 'Server misconfigured' }, 500, allowOrigin);
  }

  const bodyRes = await readBodyLimited(req, MAX_BODY_BYTES);
  if (!bodyRes.ok) {
    const status = bodyRes.error === 'Payload too large' ? 413 : 400;
    return jsonResponse({ ok: false, error: bodyRes.error }, status, allowOrigin);
  }

  let parsed: unknown;
  try {
    parsed = JSON.parse(bodyRes.value);
  } catch {
    return jsonResponse({ ok: false, error: 'Invalid JSON' }, 400, allowOrigin);
  }

  const valid = validateAuthRequest(parsed);
  if (!valid.ok) {
    return jsonResponse({ ok: false, error: valid.error }, 400, allowOrigin);
  }

  const admin = createClient(supabaseUrl, serviceRoleKey, {
    auth: { persistSession: false, autoRefreshToken: false },
  });

  // ---- Logout (revoke token server-side) -------------------------------- //
  if (valid.value.action === 'logout') {
    const authHeader = req.headers.get('authorization');
    if (authHeader?.toLowerCase().startsWith('bearer ')) {
      await fetch(`${supabaseUrl}/auth/v1/logout`, {
        method: 'POST',
        headers: {
          apikey: anonKey,
          Authorization: authHeader,
        },
      }).catch(() => {});
    }
    return jsonResponse({ ok: true }, 200, allowOrigin);
  }

  // ---- Refresh session (re-verify admin active flag) -------------------- //
  if (valid.value.action === 'refresh') {
    const resp = await fetch(`${supabaseUrl}/auth/v1/token?grant_type=refresh_token`, {
      method: 'POST',
      headers: {
        apikey: anonKey,
        'Content-Type': 'application/json',
      },
      body: JSON.stringify({ refresh_token: valid.value.refresh_token }),
    });
    if (!resp.ok) {
      return jsonResponse({ ok: false, error: 'Session expired' }, 401, allowOrigin);
    }
    const tokenData = await resp.json() as {
      access_token?: string;
      refresh_token?: string;
      expires_in?: number;
      token_type?: string;
      user?: { id?: string };
    };
    const userId = tokenData.user?.id;
    if (!userId || !tokenData.access_token) {
      return jsonResponse({ ok: false, error: 'Session expired' }, 401, allowOrigin);
    }
    const { data: row } = await admin
      .from('dashboard_admins')
      .select('username, active')
      .eq('user_id', userId)
      .maybeSingle();
    if (!row || !row.active) {
      return jsonResponse({ ok: false, error: 'Unauthorized' }, 403, allowOrigin);
    }
    return jsonResponse(
      {
        ok: true,
        access_token: tokenData.access_token,
        refresh_token: tokenData.refresh_token,
        expires_in: tokenData.expires_in ?? 3600,
        token_type: tokenData.token_type ?? 'bearer',
        user: { username: row.username },
      },
      200,
      allowOrigin,
    );
  }

  // ---- Login (username + password via Supabase Auth) -------------------- //
  const { username, password } = valid.value;
  const userLower = username.toLowerCase();
  const hashSecret = Deno.env.get('KIKULINK_COMPAT_HASH_SECRET')?.trim() || serviceRoleKey;
  const ip = clientIpFromHeaders(req.headers);
  const ipBucket = await hmacSha256Hex(hashSecret, `dashlogin_ip:${ip}`);
  const userBucket = await hmacSha256Hex(hashSecret, `dashlogin_user:${ip}:${userLower}`);

  const [ipCheck, userCheck] = await Promise.all([
    admin.rpc('check_dashboard_login_rate', {
      p_bucket: ipBucket,
      p_limit: IP_FAIL_LIMIT,
      p_window_seconds: RATE_WINDOW_SECONDS,
      p_mode: 'check',
    }),
    admin.rpc('check_dashboard_login_rate', {
      p_bucket: userBucket,
      p_limit: USER_FAIL_LIMIT,
      p_window_seconds: RATE_WINDOW_SECONDS,
      p_mode: 'check',
    }),
  ]);

  if (ipCheck.error || userCheck.error) {
    console.error('rate check rpc error:', ipCheck.error?.message || userCheck.error?.message);
    return jsonResponse({ ok: false, error: 'Authentication service unavailable' }, 500, allowOrigin);
  }

  const ipStatus = ipCheck.data as { blocked?: boolean; retry_after?: number } | null;
  const userStatus = userCheck.data as { blocked?: boolean; retry_after?: number } | null;
  if (ipStatus?.blocked || userStatus?.blocked) {
    const retryAfter = Math.max(ipStatus?.retry_after ?? 0, userStatus?.retry_after ?? 0, 60);
    return jsonResponse(
      { ok: false, error: 'Too many failed attempts. Please try again later.' },
      429,
      allowOrigin,
      { 'Retry-After': String(retryAfter) },
    );
  }

  const recordFailure = async () => {
    await Promise.all([
      admin.rpc('check_dashboard_login_rate', {
        p_bucket: ipBucket,
        p_limit: IP_FAIL_LIMIT,
        p_window_seconds: RATE_WINDOW_SECONDS,
        p_mode: 'fail',
      }),
      admin.rpc('check_dashboard_login_rate', {
        p_bucket: userBucket,
        p_limit: USER_FAIL_LIMIT,
        p_window_seconds: RATE_WINDOW_SECONDS,
        p_mode: 'fail',
      }),
    ]);
    await delayJitter();
  };

  // Resolve username -> internal Supabase Auth email server-side.
  const { data: adminRow, error: lookupErr } = await admin
    .from('dashboard_admins')
    .select('user_id, username, active')
    .eq('username_lower', userLower)
    .maybeSingle();

  if (lookupErr) {
    console.error('dashboard_admins lookup failed:', lookupErr.message);
    return jsonResponse({ ok: false, error: 'Authentication service unavailable' }, 500, allowOrigin);
  }

  if (!adminRow || !adminRow.active) {
    await recordFailure();
    return jsonResponse({ ok: false, error: 'Invalid username or password' }, 401, allowOrigin);
  }

  const { data: authUserData, error: userErr } = await admin.auth.admin.getUserById(adminRow.user_id);
  const email = authUserData?.user?.email;
  if (userErr || !email) {
    await recordFailure();
    return jsonResponse({ ok: false, error: 'Invalid username or password' }, 401, allowOrigin);
  }

  const tokenResp = await fetch(`${supabaseUrl}/auth/v1/token?grant_type=password`, {
    method: 'POST',
    headers: {
      apikey: anonKey,
      'Content-Type': 'application/json',
    },
    body: JSON.stringify({ email, password }),
  });

  if (!tokenResp.ok) {
    await recordFailure();
    return jsonResponse({ ok: false, error: 'Invalid username or password' }, 401, allowOrigin);
  }

  const tokenData = await tokenResp.json() as {
    access_token?: string;
    refresh_token?: string;
    expires_in?: number;
    token_type?: string;
  };
  if (!tokenData.access_token) {
    await recordFailure();
    return jsonResponse({ ok: false, error: 'Invalid username or password' }, 401, allowOrigin);
  }

  // Clear per-username failure counter on successful login (leave IP bucket intact).
  await admin.rpc('check_dashboard_login_rate', {
    p_bucket: userBucket,
    p_limit: USER_FAIL_LIMIT,
    p_window_seconds: RATE_WINDOW_SECONDS,
    p_mode: 'reset',
  });

  return jsonResponse(
    {
      ok: true,
      access_token: tokenData.access_token,
      refresh_token: tokenData.refresh_token,
      expires_in: tokenData.expires_in ?? 3600,
      token_type: tokenData.token_type ?? 'bearer',
      user: { username: adminRow.username },
    },
    200,
    allowOrigin,
  );
});
