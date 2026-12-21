import {
  clientIpFromHeaders,
  hmacSha256Hex,
  parseAllowedOrigins,
  readBodyLimited,
  resolveCorsOrigin,
  validateAuthRequest,
} from './logic.ts';

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(`Assertion failed: ${msg}`);
}

Deno.test('validates login, refresh, and logout payloads strictly', () => {
  const login = validateAuthRequest({ action: 'login', username: 'kiku_admin', password: 'secret-password-123' });
  assert(login.ok && login.value.action === 'login', 'valid login passes');
  assert(!validateAuthRequest({ action: 'login', username: 'a', password: 'x' }).ok, 'short username rejected');
  assert(!validateAuthRequest({ action: 'login', username: 'bad space', password: 'x' }).ok, 'bad username chars rejected');
  assert(!validateAuthRequest({ action: 'login', username: 'valid_user', password: '' }).ok, 'empty password rejected');

  assert(validateAuthRequest({ action: 'refresh', refresh_token: '1234567890' }).ok, 'valid refresh passes');
  assert(!validateAuthRequest({ action: 'refresh', refresh_token: 'short' }).ok, 'short refresh rejected');

  assert(validateAuthRequest({ action: 'logout' }).ok, 'logout passes');
  assert(!validateAuthRequest({ action: 'delete_all' }).ok, 'unknown action rejected');
});

Deno.test('CORS allowlist allows only explicit origins', () => {
  const allowed = parseAllowedOrigins('http://127.0.0.1:18473, https://evil.example?bad=1, http://insecure.example');
  assert(resolveCorsOrigin('https://dashsecurity.kpltgroup.com', allowed) === 'https://dashsecurity.kpltgroup.com', 'prod origin allowed');
  assert(resolveCorsOrigin('https://dashsecurity.netlify.app', allowed) === 'https://dashsecurity.netlify.app', 'netlify origin allowed');
  assert(resolveCorsOrigin('http://127.0.0.1:18473', allowed) === 'http://127.0.0.1:18473', 'extra localhost origin allowed');
  assert(resolveCorsOrigin('https://evil.example?bad=1', allowed) === null, 'origin with query rejected');
  assert(resolveCorsOrigin('http://insecure.example', allowed) === null, 'non-local http rejected');
  assert(resolveCorsOrigin('https://attacker.invalid', allowed) === null, 'attacker origin blocked');
});

Deno.test('readBodyLimited rejects oversized login bodies', async () => {
  const req = new Request('https://example.invalid', {
    method: 'POST',
    body: 'x'.repeat(200),
  });
  const res = await readBodyLimited(req, 64);
  assert(!res.ok && res.error === 'Payload too large', 'oversized body rejected');
});

Deno.test('clientIpFromHeaders and hmacSha256Hex are deterministic', async () => {
  const h = new Headers({ 'cf-connecting-ip': '203.0.113.9', 'x-forwarded-for': '198.51.100.1' });
  assert(clientIpFromHeaders(h) === '203.0.113.9', 'prefers cf-connecting-ip');
  const d1 = await hmacSha256Hex('secret', 'dashlogin:ip:user');
  const d2 = await hmacSha256Hex('secret', 'dashlogin:ip:user');
  assert(d1.length === 64 && d1 === d2, 'deterministic HMAC hex');
});
