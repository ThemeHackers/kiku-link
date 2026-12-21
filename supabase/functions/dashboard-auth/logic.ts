export const MAX_BODY_BYTES = 4_096;
export const RATE_WINDOW_SECONDS = 15 * 60; // 15 minutes
export const USER_FAIL_LIMIT = 5;
export const IP_FAIL_LIMIT = 20;

export const DEFAULT_ALLOWED_ORIGINS = [
  'https://dashsecurity.kpltgroup.com',
  'https://dashsecurity.netlify.app',
] as const;

const USERNAME_RE = /^[a-zA-Z0-9._-]{3,40}$/;
const textEncoder = new TextEncoder();

export type ValidationResult<T> = { ok: true; value: T } | { ok: false; error: string };

export type AuthAction =
  | { action: 'login'; username: string; password: string }
  | { action: 'refresh'; refresh_token: string }
  | { action: 'logout' };

export function parseAllowedOrigins(extraEnv: string | undefined): string[] {
  const out = new Set<string>(DEFAULT_ALLOWED_ORIGINS);
  if (extraEnv) {
    for (const part of extraEnv.split(',')) {
      const trimmed = part.trim().replace(/\/+$/, '');
      if (!trimmed) continue;
      try {
        const u = new URL(trimmed);
        const isLocal = u.protocol === 'http:' && (u.hostname === '127.0.0.1' || u.hostname === 'localhost');
        if ((u.protocol === 'https:' || isLocal) && u.origin === trimmed) {
          out.add(u.origin);
        }
      } catch {
        // Ignore malformed entries
      }
    }
  }
  return Array.from(out);
}

export function resolveCorsOrigin(originHeader: string | null, allowed: readonly string[]): string | null {
  if (!originHeader) return null;
  const norm = originHeader.trim().replace(/\/+$/, '');
  return allowed.includes(norm) ? norm : null;
}

export function validateAuthRequest(input: unknown): ValidationResult<AuthAction> {
  if (!input || typeof input !== 'object' || Array.isArray(input)) {
    return { ok: false, error: 'Payload must be a JSON object' };
  }
  const obj = input as Record<string, unknown>;
  const action = obj.action;

  if (action === 'login') {
    const username = typeof obj.username === 'string' ? obj.username.trim() : '';
    const password = typeof obj.password === 'string' ? obj.password : '';
    if (!USERNAME_RE.test(username)) {
      return { ok: false, error: 'Invalid username format' };
    }
    if (password.length < 1 || password.length > 256) {
      return { ok: false, error: 'Invalid password length' };
    }
    return { ok: true, value: { action: 'login', username, password } };
  }

  if (action === 'refresh') {
    const token = typeof obj.refresh_token === 'string' ? obj.refresh_token.trim() : '';
    if (token.length < 8 || token.length > 2_048) {
      return { ok: false, error: 'Invalid refresh token' };
    }
    return { ok: true, value: { action: 'refresh', refresh_token: token } };
  }

  if (action === 'logout') {
    return { ok: true, value: { action: 'logout' } };
  }

  return { ok: false, error: 'Unknown action' };
}

export async function readBodyLimited(req: Request, maxBytes = MAX_BODY_BYTES): Promise<ValidationResult<string>> {
  const lenHeader = req.headers.get('content-length');
  if (lenHeader) {
    const parsed = Number.parseInt(lenHeader, 10);
    if (Number.isFinite(parsed) && parsed > maxBytes) {
      return { ok: false, error: 'Payload too large' };
    }
  }
  const reader = req.body?.getReader();
  if (!reader) return { ok: false, error: 'Empty request body' };

  const chunks: Uint8Array[] = [];
  let total = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      total += value.byteLength;
      if (total > maxBytes) {
        await reader.cancel();
        return { ok: false, error: 'Payload too large' };
      }
      chunks.push(value);
    }
  } catch {
    return { ok: false, error: 'Failed to read request body' };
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
    'raw',
    textEncoder.encode(secret),
    { name: 'HMAC', hash: 'SHA-256' },
    false,
    ['sign'],
  );
  const sig = new Uint8Array(await crypto.subtle.sign('HMAC', key, textEncoder.encode(message)));
  return Array.from(sig, (b) => b.toString(16).padStart(2, '0')).join('');
}

export function clientIpFromHeaders(headers: Headers): string {
  const cfIp = headers.get('cf-connecting-ip')?.trim();
  if (cfIp) return cfIp;
  const forwarded = headers.get('x-forwarded-for')?.split(',')[0]?.trim();
  if (forwarded) return forwarded;
  const realIp = headers.get('x-real-ip')?.trim();
  if (realIp) return realIp;
  return 'unknown';
}
