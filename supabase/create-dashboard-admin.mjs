#!/usr/bin/env node
// Interactive helper to create or update a KikuLink Dashboard admin user in
// Supabase project nkmtfozqyohlzzrqjzwt (`auth.users` + `public.dashboard_admins`).
//
// Usage:
//   $env:SUPABASE_SERVICE_ROLE_KEY = "<service_role key>"
//   node supabase/create-dashboard-admin.mjs
//
// Passwords are read with echo masked and are never written to disk or argv.

import readline from 'node:readline';

const SUPABASE_URL = (process.env.SUPABASE_URL || 'https://nkmtfozqyohlzzrqjzwt.supabase.co').replace(/\/+$/, '');
const SERVICE_ROLE_KEY = (process.env.SUPABASE_SERVICE_ROLE_KEY || '').trim();
const USERNAME_RE = /^[a-zA-Z0-9._-]{3,40}$/;

function ask(prompt, hidden = false) {
  return new Promise((resolve, reject) => {
    if (!process.stdin.isTTY) {
      reject(new Error('Run this script in an interactive terminal (TTY).'));
      return;
    }
    const rl = readline.createInterface({ input: process.stdin, output: process.stdout, terminal: true });
    process.stdout.write(prompt);
    const onData = (chunk) => {
      if (!hidden) return;
      const s = chunk.toString('utf8');
      if (s === '\n' || s === '\r' || s === '\u0004') {
        process.stdin.removeListener('data', onData);
      } else if (s === '\u0003') {
        process.stdout.write('\n');
        process.exit(130);
      } else {
        readline.clearLine(process.stdout, 0);
        readline.cursorTo(process.stdout, 0);
        process.stdout.write(prompt + '*'.repeat(rl.line.length));
      }
    };
    if (hidden) process.stdin.on('data', onData);
    rl.question('', (answer) => {
      if (hidden) process.stdin.removeListener('data', onData);
      rl.close();
      if (hidden) process.stdout.write('\n');
      resolve(answer);
    });
  });
}

async function sbFetch(path, options = {}) {
  const res = await fetch(`${SUPABASE_URL}${path}`, {
    ...options,
    headers: {
      apikey: SERVICE_ROLE_KEY,
      Authorization: `Bearer ${SERVICE_ROLE_KEY}`,
      'Content-Type': 'application/json',
      ...(options.headers || {}),
    },
  });
  const text = await res.text();
  let json = null;
  try { json = text ? JSON.parse(text) : null; } catch {}
  if (!res.ok) {
    throw new Error(`HTTP ${res.status}: ${(json && (json.msg || json.message || json.error_description || json.error)) || text}`);
  }
  return json;
}

async function main() {
  if (!SERVICE_ROLE_KEY) {
    console.error('Error: set SUPABASE_SERVICE_ROLE_KEY in your shell environment first.');
    process.exit(1);
  }

  const username = (await ask('Dashboard username (3-40 chars, a-z 0-9 . _ -): ')).trim();
  if (!USERNAME_RE.test(username)) {
    console.error('Error: invalid username format.');
    process.exit(1);
  }
  const password = await ask('Dashboard password (min 12 chars): ', true);
  if (password.length < 12) {
    console.error('Error: password must be at least 12 characters long.');
    process.exit(1);
  }
  const confirm = await ask('Confirm password: ', true);
  if (password !== confirm) {
    console.error('Error: passwords do not match.');
    process.exit(1);
  }

  const internalEmail = `${username.toLowerCase()}@dashboard.kikulink.invalid`;

  // Check if mapping already exists so re-running updates the password cleanly.
  const existing = await sbFetch(
    `/rest/v1/dashboard_admins?select=user_id,username&username_lower=eq.${encodeURIComponent(username.toLowerCase())}`,
  );

  let userId;
  if (Array.isArray(existing) && existing.length > 0) {
    userId = existing[0].user_id;
    await sbFetch(`/auth/v1/admin/users/${userId}`, {
      method: 'PUT',
      body: JSON.stringify({ password, email_confirm: true }),
    });
    await sbFetch(`/rest/v1/dashboard_admins?user_id=eq.${userId}`, {
      method: 'PATCH',
      body: JSON.stringify({ active: true, username }),
    });
    console.log(`Updated password and reactivated admin '${username}' (${userId}).`);
  } else {
    const created = await sbFetch('/auth/v1/admin/users', {
      method: 'POST',
      body: JSON.stringify({
        email: internalEmail,
        password,
        email_confirm: true,
        user_metadata: { dashboard_username: username },
      }),
    });
    userId = created.id;
    await sbFetch('/rest/v1/dashboard_admins', {
      method: 'POST',
      headers: { Prefer: 'resolution=merge-duplicates' },
      body: JSON.stringify({ user_id: userId, username, active: true }),
    });
    console.log(`Created dashboard admin '${username}' (${userId}).`);
  }
}

main().catch((err) => {
  console.error('Failed:', err.message || err);
  process.exit(1);
});
