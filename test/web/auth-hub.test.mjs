// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import test from 'node:test';
import { dispatchAuthHub } from '../../worker/auth-hub.js';
import { dispatchGoogleVault } from '../../worker/google-vault.js';
import { sealSession as sealGitHubSession } from '../../worker/github-vault.js';
import { createAuthHubClient } from '../../www/sorane-auth-hub.js';
import { base64UrlEncode } from '../../www/spot/cose-envelope.js';

function extractCookies(headers) {
  const cookies = [];
  for (const [k, v] of headers.entries()) {
    if (k.toLowerCase() === 'set-cookie') {
      const pair = v.split(';')[0];
      if (!pair.endsWith('=')) cookies.push(pair);
    }
  }
  return cookies.join('; ');
}

function getSetCookies(headers) {
  const out = [];
  for (const [k, v] of headers.entries()) {
    if (k.toLowerCase() === 'set-cookie') out.push(v);
  }
  return out;
}

async function createMockOidcSigner(clientId) {
  const rsaPair = await crypto.subtle.generateKey(
    {
      name: 'RSASSA-PKCS1-v1_5',
      modulusLength: 2048,
      publicExponent: new Uint8Array([1, 0, 1]),
      hash: 'SHA-256',
    },
    true,
    ['sign', 'verify'],
  );
  const pubJwk = await crypto.subtle.exportKey('jwk', rsaPair.publicKey);
  pubJwk.kid = 'hub-kid-1';
  pubJwk.alg = 'RS256';

  return {
    jwks: { keys: [pubJwk] },
    async sign(claims) {
      const headerPart = base64UrlEncode(
        new TextEncoder().encode(JSON.stringify({ alg: 'RS256', typ: 'JWT', kid: 'hub-kid-1' })),
      );
      const payloadPart = base64UrlEncode(
        new TextEncoder().encode(JSON.stringify({ iss: 'https://accounts.google.com', aud: clientId, ...claims })),
      );
      const input = new TextEncoder().encode(`${headerPart}.${payloadPart}`);
      const sig = new Uint8Array(await crypto.subtle.sign({ name: 'RSASSA-PKCS1-v1_5' }, rsaPair.privateKey, input));
      return `${headerPart}.${payloadPart}.${base64UrlEncode(sig)}`;
    },
  };
}

test('Google Web login requests prompt=consent when missing refresh_token, keeps cookie slim, and handles rotation + invalid_grant', async () => {
  const env = {
    GOOGLE_OAUTH_CLIENT_ID: 'client-123.apps.googleusercontent.com',
    GOOGLE_OAUTH_CLIENT_SECRET: 'google-secret',
    GOOGLE_SESSION_SECRET: 'session-secret-0123456789abcdef',
  };
  const signer = await createMockOidcSigner(env.GOOGLE_OAUTH_CLIENT_ID);
  let nowSec = 1_750_000_000;

  // 1. Fresh Web login without existing cookie MUST request prompt=consent so Google issues refresh_token
  const loginRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/auth/login?include_gemini=1'),
    env,
    { nowSec: () => nowSec },
  );
  assert.equal(loginRes.status, 302);
  const loc = new URL(loginRes.headers.get('location'));
  assert.equal(loc.searchParams.get('access_type'), 'offline');
  assert.equal(loc.searchParams.get('prompt'), 'consent');
  const stateCookie = extractCookies(loginRes.headers);
  const state = loc.searchParams.get('state');
  const nonce = loc.searchParams.get('nonce');

  // 2. Callback stores slim cookie (without raw ~1.5KB id_token) + refresh_token
  let refreshMode = 'rotate';
  const mockFetch = async (url, init) => {
    if (url === 'https://oauth2.googleapis.com/token') {
      const params = new URLSearchParams(String(init?.body ?? ''));
      if (params.get('grant_type') === 'authorization_code') {
        const idToken = await signer.sign({
          sub: 'u-1',
          email: 'user@example.com',
          email_verified: true,
          name: 'Test User',
          nonce,
          iat: nowSec,
          exp: nowSec + 3600,
        });
        return new Response(
          JSON.stringify({
            access_token: 'g-access-1',
            refresh_token: 'g-refresh-1',
            expires_in: 3600,
            id_token: idToken,
          }),
          { status: 200 },
        );
      }
      if (params.get('grant_type') === 'refresh_token') {
        if (refreshMode === 'rotate') {
          assert.equal(params.get('refresh_token'), 'g-refresh-1');
          return new Response(
            JSON.stringify({
              access_token: 'g-access-2',
              refresh_token: 'g-refresh-2',
              expires_in: 3600,
            }),
            { status: 200 },
          );
        }
        return new Response(JSON.stringify({ error: 'invalid_grant' }), { status: 400 });
      }
    }
    return new Response('not found', { status: 404 });
  };

  const cbRes = await dispatchGoogleVault(
    new Request(`https://docs.sorane.dev/api/google/auth/callback?code=c1&state=${encodeURIComponent(state)}`, {
      headers: { cookie: stateCookie },
    }),
    env,
    { fetchImpl: mockFetch, oidcJwks: signer.jwks, nowSec: () => nowSec },
  );
  assert.equal(cbRes.status, 302);
  let sessionCookie = extractCookies(cbRes.headers);
  assert.ok(sessionCookie.startsWith('sorane_google_session='));
  assert.ok(
    sessionCookie.length < 2048,
    `Expected compact Google session cookie under 2KB, got ${sessionCookie.length} bytes`,
  );

  // 3. Re-login when session already has refresh_token does not force prompt=consent
  const reLoginRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/auth/login?include_gemini=1', {
      headers: { cookie: sessionCookie },
    }),
    env,
    { nowSec: () => nowSec },
  );
  const reLoc = new URL(reLoginRes.headers.get('location'));
  assert.equal(reLoc.searchParams.get('prompt'), null);

  // 4. After 59+ minutes, session auto-refreshes and rotates refresh_token via Set-Cookie
  nowSec += 3550;
  const refreshedRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/auth/session', {
      headers: { cookie: sessionCookie },
    }),
    env,
    { fetchImpl: mockFetch, nowSec: () => nowSec },
  );
  assert.equal(refreshedRes.status, 200);
  const refreshedJson = await refreshedRes.json();
  assert.equal(refreshedJson.authenticated, true);
  assert.equal(refreshedJson.has_id_token, true);
  assert.equal(refreshedJson.has_refresh_token, true);
  const rotatedCookie = extractCookies(refreshedRes.headers);
  assert.ok(rotatedCookie.startsWith('sorane_google_session='));
  sessionCookie = rotatedCookie;

  // 5. On invalid_grant, session becomes unauthenticated and clears stale cookie
  refreshMode = 'invalid_grant';
  nowSec += 3600;
  const expiredRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/auth/session', {
      headers: { cookie: sessionCookie },
    }),
    env,
    { fetchImpl: mockFetch, nowSec: () => nowSec },
  );
  assert.equal(expiredRes.status, 200);
  const expiredJson = await expiredRes.json();
  assert.equal(expiredJson.authenticated, false);
  const clearedHeaders = getSetCookies(expiredRes.headers);
  assert.ok(clearedHeaders.some((h) => h.startsWith('sorane_google_session=;') && h.includes('Max-Age=0')));
});

test('Unified /api/auth/session aggregates Google + GitHub state and /api/auth/logout clears both cookies', async () => {
  const env = {
    GOOGLE_OAUTH_CLIENT_ID: 'client-123.apps.googleusercontent.com',
    GOOGLE_OAUTH_CLIENT_SECRET: 'google-secret',
    GOOGLE_SESSION_SECRET: 'shared-secret-0123456789abcdef',
    GITHUB_APP_CLIENT_ID: 'gh-client-id',
    GITHUB_APP_CLIENT_SECRET: 'gh-client-secret',
    GITHUB_APP_SLUG: 'sorane-docs',
    GITHUB_SESSION_SECRET: 'shared-secret-0123456789abcdef',
  };

  const ghCookieVal = await sealGitHubSession(
    {
      accessToken: 'ghu_test_token',
      login: 'masanork',
      vault: { owner: 'masanork', repo: 'notes', branch: 'main', rootPath: '' },
      iat: Date.now(),
    },
    env.GITHUB_SESSION_SECRET,
  );

  const hubRes = await dispatchAuthHub(
    new Request('https://docs.sorane.dev/api/auth/session', {
      headers: { cookie: `sorane_gh_session=${ghCookieVal}` },
    }),
    env,
  );
  assert.equal(hubRes.status, 200);
  const hubJson = await hubRes.json();
  assert.equal(hubJson.google.configured, true);
  assert.equal(hubJson.google.authenticated, false);
  assert.equal(hubJson.github.configured, true);
  assert.equal(hubJson.github.authenticated, true);
  assert.equal(hubJson.github.login, 'masanork');
  assert.equal(hubJson.github.vault.repo, 'notes');

  const logoutRes = await dispatchAuthHub(
    new Request('https://docs.sorane.dev/api/auth/logout', { method: 'POST' }),
    env,
  );
  assert.equal(logoutRes.status, 200);
  const setCookies = getSetCookies(logoutRes.headers);
  assert.ok(setCookies.some((c) => c.startsWith('sorane_google_session=;') && c.includes('Max-Age=0')));
  assert.ok(setCookies.some((c) => c.startsWith('sorane_gh_session=;') && c.includes('Max-Age=0')));

  // Browser client wrapper round-trip
  const client = createAuthHubClient(async (url, init) => {
    const req = new Request(`https://docs.sorane.dev${url}`, {
      ...init,
      headers: { cookie: `sorane_gh_session=${ghCookieVal}` },
    });
    return dispatchAuthHub(req, env);
  });
  const state = await client.getSession();
  assert.equal(state.github.authenticated, true);
  assert.equal(state.github.login, 'masanork');
});
