// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import test from 'node:test';
import { dispatchGoogleVault } from '../../worker/google-vault.js';
import { createGoogleVaultClient } from '../../www/sorane-google-vault.js';
import {
  buildLiveSetupMessage,
  createLiveDocumentController,
  downsampleFloat32ToPcm16Base64,
  pcm16Base64ToFloat32,
  selectPreferredLiveModel,
} from '../../www/sorane-gemini-live.js';
import { base64UrlEncode } from '../../www/sorane-cose-utils.js';

function extractCookiesFromSetCookie(headers) {
  const cookies = [];
  for (const [k, v] of headers.entries()) {
    if (k.toLowerCase() === 'set-cookie') {
      const pair = v.split(';')[0];
      if (!pair.endsWith('=')) cookies.push(pair);
    }
  }
  return cookies.join('; ');
}

test('Google Vault OAuth + PKCE + OIDC + Drive soraneDocs Vault + Gemini proxy flow', async () => {
  const env = {
    GOOGLE_OAUTH_CLIENT_ID: 'chromebook-client.apps.googleusercontent.com',
    GOOGLE_OAUTH_CLIENT_SECRET: 'google-secret-xyz',
    GOOGLE_SESSION_SECRET: 'session-secret-0123456789abcdef',
  };

  // Generate RS256 JWKS for mock Google OIDC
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
  const rsaPubJwk = await crypto.subtle.exportKey('jwk', rsaPair.publicKey);
  rsaPubJwk.kid = 'g-kid-1';
  rsaPubJwk.alg = 'RS256';
  const jwks = { keys: [rsaPubJwk] };

  const signJwt = async (claims) => {
    const headerPart = base64UrlEncode(
      new TextEncoder().encode(JSON.stringify({ alg: 'RS256', typ: 'JWT', kid: 'g-kid-1' })),
    );
    const payloadPart = base64UrlEncode(new TextEncoder().encode(JSON.stringify(claims)));
    const input = new TextEncoder().encode(`${headerPart}.${payloadPart}`);
    const sig = new Uint8Array(await crypto.subtle.sign({ name: 'RSASSA-PKCS1-v1_5' }, rsaPair.privateKey, input));
    return `${headerPart}.${payloadPart}.${base64UrlEncode(sig)}`;
  };

  // 1. Login redirects to accounts.google.com with PKCE + drive.file + gemini + hd
  const loginRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/auth/login?include_gemini=1&hd=city.example.lg.jp'),
    env,
  );
  assert.equal(loginRes.status, 302);
  const loc = new URL(loginRes.headers.get('location'));
  assert.equal(loc.hostname, 'accounts.google.com');
  assert.equal(loc.searchParams.get('code_challenge_method'), 'S256');
  assert.equal(loc.searchParams.get('hd'), 'city.example.lg.jp');
  assert.ok(loc.searchParams.get('scope').includes('drive.file'));
  assert.ok(loc.searchParams.get('scope').includes('generative-language.retriever'));
  const stateCookie = extractCookiesFromSetCookie(loginRes.headers);
  assert.ok(stateCookie.includes('sorane_google_state='));

  const stateParam = loc.searchParams.get('state');
  const nonceParam = loc.searchParams.get('nonce');

  // Mock Google Token, Drive, and Gemini APIs
  const driveFiles = new Map();
  let folderCreated = false;

  const mockFetch = async (url, init) => {
    const u = new URL(url);
    if (url === 'https://oauth2.googleapis.com/token') {
      const nowSec = Math.floor(Date.now() / 1000);
      const idToken = await signJwt({
        iss: 'https://accounts.google.com',
        aud: env.GOOGLE_OAUTH_CLIENT_ID,
        sub: '11223344',
        email: 'tanaka@city.example.lg.jp',
        email_verified: true,
        hd: 'city.example.lg.jp',
        name: '田中 職員',
        nonce: nonceParam,
        iat: nowSec,
        exp: nowSec + 3600,
      });
      return new Response(JSON.stringify({ access_token: 'g-access-tok', id_token: idToken }), { status: 200 });
    }
    if (u.hostname === 'www.googleapis.com' && u.pathname === '/drive/v3/files' && (!init?.method || init.method === 'GET')) {
      assert.equal(init?.headers?.authorization, 'Bearer g-access-tok');
      const q = u.searchParams.get('q') ?? '';
      if (q.includes('application/vnd.google-apps.folder')) {
        return new Response(JSON.stringify({ files: folderCreated ? [{ id: 'folder-1', name: 'soraneDocs' }] : [] }), { status: 200 });
      }
      return new Response(JSON.stringify({ files: Array.from(driveFiles.values()) }), { status: 200 });
    }
    if (u.hostname === 'www.googleapis.com' && u.pathname === '/drive/v3/files' && init?.method === 'POST') {
      folderCreated = true;
      return new Response(JSON.stringify({ id: 'folder-1', name: 'soraneDocs' }), { status: 200 });
    }
    if (u.hostname === 'www.googleapis.com' && u.pathname === '/upload/drive/v3/files' && init?.method === 'POST') {
      driveFiles.set('file-1', { id: 'file-1', name: 'roster.md', mimeType: 'text/markdown', size: '18' });
      return new Response(JSON.stringify({ id: 'file-1', name: 'roster.md' }), { status: 200 });
    }
    if (u.hostname === 'www.googleapis.com' && u.pathname === '/drive/v3/files/file-1') {
      return new Response('# 避難者名簿', { status: 200, headers: { 'content-type': 'text/markdown' } });
    }
    if (u.hostname === 'generativelanguage.googleapis.com' && u.pathname === '/v1beta/models/gemini-2.5-flash:generateContent') {
      assert.equal(init?.headers?.authorization, 'Bearer g-access-tok');
      return new Response(JSON.stringify({ candidates: [{ content: { parts: [{ text: '要約完了' }] } }] }), { status: 200 });
    }
    return new Response('not found', { status: 404 });
  };

  // 2. Callback verifies state + ID Token and sets encrypted HttpOnly session cookie
  const cbRes = await dispatchGoogleVault(
    new Request(`https://docs.sorane.dev/api/google/auth/callback?code=auth-code-1&state=${encodeURIComponent(stateParam)}`, {
      headers: { cookie: stateCookie },
    }),
    env,
    { fetchImpl: mockFetch, oidcJwks: jwks },
  );
  assert.equal(cbRes.status, 302);
  let sessionCookie = extractCookiesFromSetCookie(cbRes.headers);
  assert.ok(sessionCookie.includes('sorane_google_session='));

  // 3. Session info never exposes accessToken or idToken
  const sessRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/auth/session', {
      headers: { cookie: sessionCookie },
    }),
    env,
  );
  assert.equal(sessRes.status, 200);
  const sessText = await sessRes.text();
  assert.ok(!sessText.includes('g-access-tok'));
  const sessJson = JSON.parse(sessText);
  assert.equal(sessJson.authenticated, true);
  assert.equal(sessJson.email, 'tanaka@city.example.lg.jp');
  assert.equal(sessJson.org_domain, 'city.example.lg.jp');
  assert.ok(typeof sessJson.csrf === 'string' && sessJson.csrf.length >= 16);
  const csrf = sessJson.csrf;

  // Rejects missing CSRF or cross-origin mutations on cookie-authenticated endpoints
  const noCsrfRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/drive/vault/init', {
      method: 'POST',
      headers: { cookie: sessionCookie, 'content-type': 'application/json' },
      body: JSON.stringify({ folder_name: 'soraneDocs' }),
    }),
    env,
    { fetchImpl: mockFetch },
  );
  assert.equal(noCsrfRes.status, 403);
  assert.equal((await noCsrfRes.json()).error, 'invalid_csrf');

  const crossOriginRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/drive/vault/init', {
      method: 'POST',
      headers: {
        cookie: sessionCookie,
        'content-type': 'application/json',
        origin: 'https://evil.example',
        'x-sorane-csrf': csrf,
      },
      body: JSON.stringify({ folder_name: 'soraneDocs' }),
    }),
    env,
    { fetchImpl: mockFetch },
  );
  assert.equal(crossOriginRes.status, 403);
  assert.equal((await crossOriginRes.json()).error, 'invalid_origin');

  const crossSiteRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/drive/vault/init', {
      method: 'POST',
      headers: {
        cookie: sessionCookie,
        'content-type': 'application/json',
        'sec-fetch-site': 'cross-site',
        'x-sorane-csrf': csrf,
      },
      body: JSON.stringify({ folder_name: 'soraneDocs' }),
    }),
    env,
    { fetchImpl: mockFetch },
  );
  assert.equal(crossSiteRes.status, 403);
  assert.equal((await crossSiteRes.json()).error, 'cross_site_request_blocked');

  // 4. Initialize soraneDocs folder on Google Drive (and confirm 24h session TTL)
  const initRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/drive/vault/init', {
      method: 'POST',
      headers: { cookie: sessionCookie, 'content-type': 'application/json', 'x-sorane-csrf': csrf },
      body: JSON.stringify({ folder_name: 'soraneDocs' }),
    }),
    env,
    { fetchImpl: mockFetch },
  );
  assert.equal(initRes.status, 200);
  assert.match(initRes.headers.get('set-cookie') ?? '', /Max-Age=86400\b/);
  const initJson = await initRes.json();
  assert.equal(initJson.folder_id, 'folder-1');
  sessionCookie = extractCookiesFromSetCookie(initRes.headers);

  // 5. Upload, list, and read file in Google Drive soraneDocs vault
  const putRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/drive/file?name=roster.md&mime_type=text%2Fmarkdown', {
      method: 'PUT',
      headers: { cookie: sessionCookie, 'x-sorane-csrf': csrf },
      body: '# 避難者名簿',
    }),
    env,
    { fetchImpl: mockFetch },
  );
  assert.equal(putRes.status, 201);

  const listRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/drive/files', {
      headers: { cookie: sessionCookie },
    }),
    env,
    { fetchImpl: mockFetch },
  );
  assert.equal(listRes.status, 200);
  const listJson = await listRes.json();
  assert.equal(listJson.files.length, 1);
  assert.equal(listJson.files[0].name, 'roster.md');

  const getRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/drive/file?id=file-1', {
      headers: { cookie: sessionCookie },
    }),
    env,
    { fetchImpl: mockFetch },
  );
  assert.equal(getRes.status, 200);
  assert.equal(getRes.headers.get('x-content-type-options'), 'nosniff');
  assert.equal(getRes.headers.get('content-disposition'), 'attachment');
  assert.equal(getRes.headers.get('content-security-policy'), "sandbox; default-src 'none'");
  assert.equal(await getRes.text(), '# 避難者名簿');

  // 6. Gemini API proxy uses session Bearer token and rejects invalid model path
  const geminiRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/gemini/generate', {
      method: 'POST',
      headers: { cookie: sessionCookie, 'content-type': 'application/json', 'x-sorane-csrf': csrf },
      body: JSON.stringify({
        model: 'gemini-2.5-flash',
        request: { contents: [{ parts: [{ text: '要約して' }] }] },
      }),
    }),
    env,
    { fetchImpl: mockFetch },
  );
  assert.equal(geminiRes.status, 200);
  const geminiJson = await geminiRes.json();
  assert.equal(geminiJson.candidates[0].content.parts[0].text, '要約完了');

  const badModelRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/gemini/generate', {
      method: 'POST',
      headers: { cookie: sessionCookie, 'content-type': 'application/json', 'x-sorane-csrf': csrf },
      body: JSON.stringify({ model: '../evil', request: {} }),
    }),
    env,
    { fetchImpl: mockFetch },
  );
  assert.equal(badModelRes.status, 400);

  // Upstream Gemini errors are redacted (no raw upstream body leak)
  const upstreamErrRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/gemini/generate', {
      method: 'POST',
      headers: { cookie: sessionCookie, 'content-type': 'application/json', 'x-sorane-csrf': csrf },
      body: JSON.stringify({
        model: 'gemini-2.5-flash',
        request: { contents: [{ parts: [{ text: 'x' }] }] },
      }),
    }),
    env,
    {
      fetchImpl: async () => new Response('sensitive upstream secret=ya29.leak', { status: 500 }),
    },
  );
  assert.equal(upstreamErrRes.status, 502);
  const errBody = await upstreamErrRes.text();
  assert.ok(!errBody.includes('ya29.leak'));
  assert.ok(!errBody.includes('sensitive upstream'));
});

test('createGoogleVaultClient integrates with /api/google/* endpoints cleanly', async () => {
  const client = createGoogleVaultClient(async (path, init) => {
    if (path === '/api/google/auth/session') {
      return new Response(JSON.stringify({ authenticated: true, email: 'u@example.lg.jp', vault_folder_id: 'f1' }), { status: 200 });
    }
    if (path === '/api/google/drive/files?folder_id=f1') {
      return new Response(JSON.stringify({ files: [{ id: 'd1', name: 'note.md' }] }), { status: 200 });
    }
    if (path === '/api/google/drive/file?id=d1') {
      return new Response('# Hello Drive Vault', { status: 200 });
    }
    if (path === '/api/google/gemini/generate') {
      const body = JSON.parse(String(init?.body ?? '{}'));
      assert.equal(body.model, 'gemini-2.5-flash');
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    }
    return new Response('not found', { status: 404 });
  });

  assert.equal(
    client.buildLoginUrl({ includeGemini: true, hostedDomain: 'example.lg.jp' }),
    '/api/google/auth/login?include_gemini=1&hd=example.lg.jp',
  );
  const sess = await client.getSession();
  assert.equal(sess.email, 'u@example.lg.jp');
  const list = await client.listFiles('f1');
  assert.equal(list.files[0].name, 'note.md');
  assert.equal(await client.readFileText('d1'), '# Hello Drive Vault');
  const gem = await client.generateWithGemini('テスト');
  assert.equal(gem.ok, true);
});

test('Google Vault requests access_type=offline and auto-refreshes expired access_token via refresh_token', async () => {
  const env = {
    GOOGLE_OAUTH_CLIENT_ID: 'cb-client.apps.googleusercontent.com',
    GOOGLE_OAUTH_CLIENT_SECRET: 'cb-secret',
    GOOGLE_SESSION_SECRET: 'session-secret-0123456789abcdef',
  };
  const rsaPair = await crypto.subtle.generateKey(
    { name: 'RSASSA-PKCS1-v1_5', modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]), hash: 'SHA-256' },
    true,
    ['sign', 'verify'],
  );
  const rsaPubJwk = await crypto.subtle.exportKey('jwk', rsaPair.publicKey);
  rsaPubJwk.kid = 'g-ref-1';
  rsaPubJwk.alg = 'RS256';
  const jwks = { keys: [rsaPubJwk] };
  const signJwt = async (claims) => {
    const h = base64UrlEncode(new TextEncoder().encode(JSON.stringify({ alg: 'RS256', typ: 'JWT', kid: 'g-ref-1' })));
    const p = base64UrlEncode(new TextEncoder().encode(JSON.stringify(claims)));
    const sig = new Uint8Array(await crypto.subtle.sign({ name: 'RSASSA-PKCS1-v1_5' }, rsaPair.privateKey, new TextEncoder().encode(`${h}.${p}`)));
    return `${h}.${p}.${base64UrlEncode(sig)}`;
  };

  let clockSec = Math.floor(Date.now() / 1000);
  const loginRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/auth/login'),
    env,
    { nowSec: () => clockSec },
  );
  const loc = new URL(loginRes.headers.get('location'));
  assert.equal(loc.searchParams.get('access_type'), 'offline');
  const stateCookie = extractCookiesFromSetCookie(loginRes.headers);
  const stateParam = loc.searchParams.get('state');
  const nonceParam = loc.searchParams.get('nonce');

  let refreshCount = 0;
  let seenAuthHeader = '';
  const mockFetch = async (url, init) => {
    if (url === 'https://oauth2.googleapis.com/token') {
      const form = new URLSearchParams(String(init?.body ?? ''));
      if (form.get('grant_type') === 'refresh_token') {
        assert.equal(form.get('refresh_token'), 'g-refresh-tok-1');
        refreshCount++;
        return new Response(JSON.stringify({ access_token: 'g-access-refreshed', expires_in: 3600 }), { status: 200 });
      }
      const idToken = await signJwt({
        iss: 'https://accounts.google.com',
        aud: env.GOOGLE_OAUTH_CLIENT_ID,
        sub: '999',
        email: 'user@example.lg.jp',
        email_verified: true,
        nonce: nonceParam,
        iat: clockSec,
        exp: clockSec + 3600,
      });
      return new Response(
        JSON.stringify({ access_token: 'g-access-initial', refresh_token: 'g-refresh-tok-1', expires_in: 3600, id_token: idToken }),
        { status: 200 },
      );
    }
    if (String(url).startsWith('https://www.googleapis.com/drive/v3/files')) {
      seenAuthHeader = init?.headers?.authorization ?? '';
      return new Response(JSON.stringify({ files: [] }), { status: 200 });
    }
    return new Response('not found', { status: 404 });
  };

  const cbRes = await dispatchGoogleVault(
    new Request(`https://docs.sorane.dev/api/google/auth/callback?code=c1&state=${encodeURIComponent(stateParam)}`, {
      headers: { cookie: stateCookie },
    }),
    env,
    { fetchImpl: mockFetch, oidcJwks: jwks, nowSec: () => clockSec },
  );
  const sessionCookie = extractCookiesFromSetCookie(cbRes.headers);

  // Advance clock by 2 hours -> access_token expired, should auto-refresh using refresh_token
  clockSec += 7200;
  const filesRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/drive/files?folder_id=folder_1', {
      headers: { cookie: sessionCookie },
    }),
    env,
    { fetchImpl: mockFetch, nowSec: () => clockSec },
  );
  assert.equal(filesRes.status, 200);
  assert.equal(refreshCount, 1);
  assert.equal(seenAuthHeader, 'Bearer g-access-refreshed');
  assert.ok(extractCookiesFromSetCookie(filesRes.headers).includes('sorane_google_session='));
});

test('Google Vault Gemini models & SSE stream proxy translate OpenAI messages and enforce scope', async (t) => {
  const env = {
    GOOGLE_OAUTH_CLIENT_ID: 'assist-client.apps.googleusercontent.com',
    GOOGLE_OAUTH_CLIENT_SECRET: 'assist-secret',
    GOOGLE_SESSION_SECRET: 'session-secret-0123456789abcdef',
  };

  // Unauthenticated request returns google_login_required
  const unauthModels = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/gemini/models'),
    env,
  );
  assert.equal(unauthModels.status, 401);
  assert.equal((await unauthModels.json()).error, 'google_login_required');

  const rsaPair = await crypto.subtle.generateKey(
    { name: 'RSASSA-PKCS1-v1_5', modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]), hash: 'SHA-256' },
    true,
    ['sign', 'verify'],
  );
  const rsaPubJwk = await crypto.subtle.exportKey('jwk', rsaPair.publicKey);
  rsaPubJwk.kid = 'g-kid-3';
  rsaPubJwk.alg = 'RS256';
  const jwks = { keys: [rsaPubJwk] };
  const signJwt = async (claims) => {
    const h = base64UrlEncode(new TextEncoder().encode(JSON.stringify({ alg: 'RS256', typ: 'JWT', kid: 'g-kid-3' })));
    const p = base64UrlEncode(new TextEncoder().encode(JSON.stringify(claims)));
    const sig = new Uint8Array(await crypto.subtle.sign({ name: 'RSASSA-PKCS1-v1_5' }, rsaPair.privateKey, new TextEncoder().encode(`${h}.${p}`)));
    return `${h}.${p}.${base64UrlEncode(sig)}`;
  };

  const loginAndGetCookie = async (includeGemini) => {
    const loginRes = await dispatchGoogleVault(
      new Request(`https://docs.sorane.dev/api/google/auth/login${includeGemini ? '?include_gemini=1' : ''}`),
      env,
    );
    const loc = new URL(loginRes.headers.get('location'));
    const stateCookie = extractCookiesFromSetCookie(loginRes.headers);
    const nowSec = Math.floor(Date.now() / 1000);
    const idToken = await signJwt({
      iss: 'https://accounts.google.com',
      aud: env.GOOGLE_OAUTH_CLIENT_ID,
      sub: 'sub-assist',
      email: 'assist@city.example.lg.jp',
      email_verified: true,
      nonce: loc.searchParams.get('nonce'),
      iat: nowSec,
      exp: nowSec + 3600,
    });
    const cbRes = await dispatchGoogleVault(
      new Request(`https://docs.sorane.dev/api/google/auth/callback?code=c1&state=${encodeURIComponent(loc.searchParams.get('state'))}`, {
        headers: { cookie: stateCookie },
      }),
      env,
      {
        oidcJwks: jwks,
        fetchImpl: async () => new Response(JSON.stringify({
          access_token: 'g-assist-tok',
          id_token: idToken,
          scope: includeGemini
            ? 'openid email profile https://www.googleapis.com/auth/drive.file https://www.googleapis.com/auth/generative-language.retriever'
            : 'openid email profile https://www.googleapis.com/auth/drive.file',
        }), { status: 200 }),
      },
    );
    return extractCookiesFromSetCookie(cbRes.headers);
  };

  await t.test('mobile handoff uses a one-time Google code bound to the app verifier', async () => {
    const origin = 'https://docs.sorane.dev';
    const mobile = `${origin}/api/google/mobile`;
    const encoder = new TextEncoder();
    const verifier = 'x'.repeat(43);
    const challenge = base64UrlEncode(new Uint8Array(await crypto.subtle.digest('SHA-256', encoder.encode(verifier))));
    const nowSec = Math.floor(Date.now() / 1000);
    const login = await dispatchGoogleVault(
      new Request(`${mobile}/login?code_challenge=${challenge}`), env, { nowSec: () => nowSec },
    );
    assert.equal(login.status, 302);
    const authorize = new URL(login.headers.get('location'));
    assert.equal(authorize.searchParams.get('redirect_uri'), `${origin}/api/google/auth/callback`);
    assert.equal(authorize.searchParams.get('code_challenge'), challenge);
    assert.ok(authorize.searchParams.get('scope').includes('generative-language.retriever'));
    assert.ok(!authorize.searchParams.get('scope').includes('drive.file'));

    const callback = await dispatchGoogleVault(
      new Request(`${origin}/api/google/auth/callback?code=mobile-code&state=${authorize.searchParams.get('state')}`, {
        headers: { cookie: extractCookiesFromSetCookie(login.headers) },
      }),
      env, { nowSec: () => nowSec, fetchImpl: async () => assert.fail('Callback must not exchange the code') },
    );
    assert.equal(callback.status, 200);
    assert.match(callback.headers.get('Cache-Control'), /no-store/);
    assert.doesNotMatch(callback.headers.get('Set-Cookie'), /sorane_google_session=/);
    const html = await callback.text();
    assert.doesNotMatch(html, /mobile-code/);
    const [link] = html.match(/dev\.sorane\.docs:\/\/google-oauth\/callback[^"]+/);
    const handoff = new URL(link.replaceAll('&amp;', '&'));
    assert.equal(handoff.searchParams.get('challenge'), challenge);
    const ticket = handoff.searchParams.get('ticket');

    const idToken = await signJwt({
      iss: 'https://accounts.google.com', aud: env.GOOGLE_OAUTH_CLIENT_ID, sub: 'sub-assist',
      email: 'assist@city.example.lg.jp', email_verified: true,
      nonce: authorize.searchParams.get('nonce'), iat: nowSec, exp: nowSec + 3600,
    });
    let exchanges = 0;
    const fetchImpl = async (input, init) => {
      const url = new URL(input);
      if (url.hostname === 'oauth2.googleapis.com') {
        const form = new URLSearchParams(init.body);
        if (form.get('grant_type') === 'refresh_token') {
          assert.equal(form.get('refresh_token'), 'mobile-refresh');
          return Response.json({ access_token: 'mobile-new-access', expires_in: 3600 });
        }
        assert.equal(form.get('code_verifier'), verifier);
        assert.equal(form.get('code'), 'mobile-code');
        if (++exchanges > 1) return new Response(null, { status: 400 });
        return Response.json({
          access_token: 'mobile-access', refresh_token: 'mobile-refresh', expires_in: 3600, id_token: idToken,
          scope: 'openid email profile https://www.googleapis.com/auth/generative-language.retriever',
        });
      }
      assert.equal(init.headers.authorization, 'Bearer mobile-new-access');
      assert.match(url.pathname, /:streamGenerateContent$/);
      return new Response('data: {"candidates":[{"content":{"parts":[{"text":"モバイル接続確認"}]}}]}\n\n');
    };
    const redeem = (code_verifier, at = nowSec) => dispatchGoogleVault(
      new Request(`${mobile}/exchange`, { method: 'POST', body: JSON.stringify({ ticket, code_verifier }) }),
      env, { nowSec: () => at, oidcJwks: jwks, fetchImpl },
    );
    assert.equal((await redeem('y'.repeat(43))).status, 400);
    assert.equal((await redeem(verifier, nowSec + 601)).status, 400);
    assert.equal(exchanges, 0);
    const exchange = await redeem(verifier);
    assert.equal(exchange.status, 200);
    const { token, email } = await exchange.json();
    assert.equal(email, 'assist@city.example.lg.jp');
    assert.doesNotMatch(token, /mobile-access|mobile-refresh/);
    assert.equal((await redeem(verifier)).status, 401);

    const noWebSession = await dispatchGoogleVault(new Request(`${origin}/api/google/auth/session`, {
      headers: { cookie: `sorane_google_session=${token}`, authorization: `Bearer ${token}` },
    }), env);
    assert.equal((await noWebSession.json()).authenticated, false);
    const chat = await dispatchGoogleVault(new Request(`${mobile}/chat/completions`, {
      method: 'POST', headers: { authorization: `Bearer ${token}` },
      body: JSON.stringify({ model: 'gemini-3.5-flash-lite', messages: [{ role: 'user', content: '動作確認' }] }),
    }), env, { nowSec: () => nowSec + 3601, fetchImpl });
    assert.equal(chat.status, 200);
    assert.ok(chat.headers.get('X-Sorane-Google-Session'));
    assert.equal(chat.headers.get('Set-Cookie'), null);
    assert.match(await chat.text(), /モバイル接続確認/);

    let liveAuth = '';
    const liveMobile = await dispatchGoogleVault(
      new Request(`${origin}/api/google/gemini/live`, {
        headers: { authorization: `Bearer ${token}`, Upgrade: 'websocket' },
      }),
      env,
      {
        fetchImpl: async (_url, init) => {
          liveAuth = init?.headers?.Authorization ?? '';
          return { status: 101, webSocket: { accept() {}, send() {}, close() {}, addEventListener() {} } };
        },
        webSocketPairFactory: () => [
          { accept() {}, send() {}, close() {}, addEventListener() {} },
          { accept() {}, send() {}, close() {}, addEventListener() {} },
        ],
        webSocketResponseFactory: (client) => ({ status: 101, webSocket: client, headers: new Headers() }),
      },
    );
    assert.equal(liveMobile.status, 101);
    assert.equal(liveAuth, 'Bearer mobile-access');
  });

  await t.test('mobile handoff with include_drive=1 requests drive.file and returns custom scheme link', async () => {
    const origin = 'https://docs.sorane.dev';
    const mobile = `${origin}/api/google/mobile`;
    const encoder = new TextEncoder();
    const verifier = 'y'.repeat(43);
    const challenge = base64UrlEncode(new Uint8Array(await crypto.subtle.digest('SHA-256', encoder.encode(verifier))));
    const nowSec = Math.floor(Date.now() / 1000);
    const login = await dispatchGoogleVault(
      new Request(`${mobile}/login?code_challenge=${challenge}&include_drive=1`), env, { nowSec: () => nowSec },
    );
    assert.equal(login.status, 302);
    const authorize = new URL(login.headers.get('location'));
    assert.ok(authorize.searchParams.get('scope').includes('https://www.googleapis.com/auth/drive.file'));
    assert.ok(authorize.searchParams.get('scope').includes('generative-language.retriever'));

    const callback = await dispatchGoogleVault(
      new Request(`${origin}/api/google/auth/callback?code=macos-code&state=${authorize.searchParams.get('state')}`, {
        headers: { cookie: extractCookiesFromSetCookie(login.headers) },
      }),
      env, { nowSec: () => nowSec, fetchImpl: async () => assert.fail('Callback must not exchange the code') },
    );
    assert.equal(callback.status, 200);
    const html = await callback.text();
    const [link] = html.match(/dev\.sorane\.docs:\/\/google-oauth\/callback[^"]+/);
    const handoff = new URL(link.replaceAll('&amp;', '&'));
    assert.equal(handoff.searchParams.get('challenge'), challenge);
    assert.ok(handoff.searchParams.get('ticket'));
  });

  // Logged in WITHOUT Gemini scope -> 403 gemini_scope_required
  const noGeminiCookie = await loginAndGetCookie(false);
  const noScopeSess = await (await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/auth/session', { headers: { cookie: noGeminiCookie } }),
    env,
  )).json();
  assert.equal(noScopeSess.include_gemini, false);
  const noScopeModels = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/gemini/models', { headers: { cookie: noGeminiCookie } }),
    env,
  );
  assert.equal(noScopeModels.status, 403);
  assert.equal((await noScopeModels.json()).error, 'gemini_scope_required');
  const noScopeGen = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/gemini/generate', {
      method: 'POST',
      headers: {
        cookie: noGeminiCookie,
        'content-type': 'application/json',
        'x-sorane-csrf': noScopeSess.csrf,
      },
      body: JSON.stringify({ model: 'gemini-2.5-flash', request: { contents: [] } }),
    }),
    env,
    { fetchImpl: async () => new Response('should not be called', { status: 500 }) },
  );
  assert.equal(noScopeGen.status, 403);
  assert.equal((await noScopeGen.json()).error, 'gemini_scope_required');

  // Logged in WITH Gemini scope -> models + SSE stream work
  const geminiCookie = await loginAndGetCookie(true);
  const mockFetch = async (url, init) => {
    if (url === 'https://generativelanguage.googleapis.com/v1beta/models') {
      assert.equal(init?.headers?.authorization, 'Bearer g-assist-tok');
      return new Response(JSON.stringify({
        models: [
          { name: 'models/gemini-2.5-flash', displayName: 'Gemini 2.5 Flash', supportedGenerationMethods: ['generateContent'] },
          { name: 'models/gemini-2.5-pro', displayName: 'Gemini 2.5 Pro', supportedGenerationMethods: ['generateContent'] },
          { name: 'models/gemini-3.8-flash', displayName: 'Gemini 3.8 Flash', supportedGenerationMethods: ['generateContent'] },
          { name: 'models/gemini-3.5-flash-lite', displayName: 'Gemini 3.5 Flash Lite', supportedGenerationMethods: ['generateContent'] },
          { name: 'models/gemini-2.5-flash-preview-tts', displayName: 'Gemini TTS', supportedGenerationMethods: ['generateContent'] },
          { name: 'models/gemini-3.1-flash-image-preview', displayName: 'Gemini Image', supportedGenerationMethods: ['generateContent'] },
          { name: 'models/gemini-2.5-flash-native-audio-preview-12-2025', displayName: 'Gemini 2.5 Flash Native Audio', supportedGenerationMethods: ['bidiGenerateContent'] },
          { name: 'models/gemini-3.8-live', displayName: 'Gemini 3.8 Live', supportedGenerationMethods: ['bidiGenerateContent'] },
          { name: 'models/embedding-001', displayName: 'Embedding', supportedGenerationMethods: ['embedContent'] },
        ],
      }), { status: 200 });
    }
    if (url === 'https://generativelanguage.googleapis.com/v1beta/models/gemini-3.5-flash-lite:streamGenerateContent?alt=sse') {
      const sent = JSON.parse(init.body);
      assert.deepEqual(sent.contents, [
        { role: 'user', parts: [{ text: 'こんにちは' }] },
        { role: 'model', parts: [{ text: 'はい' }] },
        { role: 'user', parts: [{ text: '要約して' }] },
      ]);
      const sseBody = [
        'data: {"candidates":[{"content":{"parts":[{"text":"了解"}]}}]}\n\n',
        'data: {"candidates":[{"content":{"parts":[{"text":"しました。"}]},"finishReason":"STOP"}]}\n\n',
      ].join('');
      return new Response(sseBody, { status: 200, headers: { 'content-type': 'text/event-stream' } });
    }
    return new Response('not found', { status: 404 });
  };

  const modelsRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/gemini/models', { headers: { cookie: geminiCookie } }),
    env,
    { fetchImpl: mockFetch },
  );
  assert.equal(modelsRes.status, 200);
  const modelsJson = await modelsRes.json();
  assert.equal(modelsJson.default_model, 'gemini-3.5-flash-lite');
  assert.equal(modelsJson.completion_model, modelsJson.default_model);
  assert.deepEqual(modelsJson.models.map(({ key }) => key), ['gemini-3.8-flash', modelsJson.default_model]);
  assert.equal(modelsJson.default_live_model, 'gemini-3.8-live');
  assert.deepEqual(
    modelsJson.live_models.map(({ key }) => key),
    ['gemini-2.5-flash-native-audio-preview-12-2025', 'gemini-3.8-live'],
  );

  const fallbackRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/gemini/models', { headers: { cookie: geminiCookie } }),
    env,
    { fetchImpl: async () => new Response(null, { status: 503 }) },
  );
  const fallback = await fallbackRes.json();
  assert.equal(fallback.default_model, modelsJson.default_model);
  assert.deepEqual(fallback.models.map(({ key }) => key), [fallback.default_model]);

  const streamRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/gemini/stream', {
      method: 'POST',
      headers: { cookie: geminiCookie, 'content-type': 'application/json', 'x-sorane-csrf': modelsJson.csrf },
      body: JSON.stringify({
        messages: [
          { role: 'user', content: 'こんにちは' },
          { role: 'assistant', content: 'はい' },
          { role: 'user', content: '要約して' },
        ],
      }),
    }),
    env,
    { fetchImpl: mockFetch },
  );
  assert.equal(streamRes.status, 200);
  const streamText = await streamRes.text();
  assert.ok(streamText.includes('"content":"了解"'));
  assert.ok(streamText.includes('"content":"しました。"'));
  assert.ok(streamText.includes('data: [DONE]'));

  // Client wrapper streamGeminiChat + getGeminiModels
  const client = createGoogleVaultClient(async (input, init) => {
    const req = new Request(`https://docs.sorane.dev${input}`, {
      method: init?.method ?? 'GET',
      headers: { ...(init?.headers ?? {}), cookie: geminiCookie },
      body: init?.body,
    });
    return dispatchGoogleVault(req, env, { fetchImpl: mockFetch });
  });
  const catalogText = await client.getGeminiModels();
  assert.equal(JSON.parse(catalogText).default_model, 'gemini-3.5-flash-lite');
  const lines = [];
  await client.streamGeminiChat(
    JSON.stringify({ model: 'gemini-3.5-flash-lite', messages: [{ role: 'user', content: 'こんにちは' }, { role: 'assistant', content: 'はい' }, { role: 'user', content: '要約して' }] }),
    (line) => lines.push(line),
  );
  assert.ok(lines.some((l) => l.includes('"content":"了解"')));
  assert.ok(lines.includes('data: [DONE]'));
});

test('Google Vault Gemini SSE stream translates tools, functionCall, and functionResponse', async () => {
  const env = {
    GOOGLE_OAUTH_CLIENT_ID: 'tool-client.apps.googleusercontent.com',
    GOOGLE_OAUTH_CLIENT_SECRET: 'tool-secret',
    GOOGLE_SESSION_SECRET: 'session-secret-0123456789abcdef',
  };
  const rsaPair = await crypto.subtle.generateKey(
    { name: 'RSASSA-PKCS1-v1_5', modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]), hash: 'SHA-256' },
    true,
    ['sign', 'verify'],
  );
  const rsaPubJwk = await crypto.subtle.exportKey('jwk', rsaPair.publicKey);
  rsaPubJwk.kid = 'g-kid-tool';
  rsaPubJwk.alg = 'RS256';
  const jwks = { keys: [rsaPubJwk] };
  const signJwt = async (claims) => {
    const h = base64UrlEncode(new TextEncoder().encode(JSON.stringify({ alg: 'RS256', typ: 'JWT', kid: 'g-kid-tool' })));
    const p = base64UrlEncode(new TextEncoder().encode(JSON.stringify(claims)));
    const sig = new Uint8Array(await crypto.subtle.sign({ name: 'RSASSA-PKCS1-v1_5' }, rsaPair.privateKey, new TextEncoder().encode(`${h}.${p}`)));
    return `${h}.${p}.${base64UrlEncode(sig)}`;
  };
  const loginRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/auth/login?include_gemini=1'),
    env,
  );
  const loc = new URL(loginRes.headers.get('location'));
  const stateCookie = extractCookiesFromSetCookie(loginRes.headers);
  const nowSec = Math.floor(Date.now() / 1000);
  const idToken = await signJwt({
    iss: 'https://accounts.google.com',
    aud: env.GOOGLE_OAUTH_CLIENT_ID,
    sub: 'sub-tool',
    email: 'tool@city.example.lg.jp',
    email_verified: true,
    nonce: loc.searchParams.get('nonce'),
    iat: nowSec,
    exp: nowSec + 3600,
  });
  const cbRes = await dispatchGoogleVault(
    new Request(`https://docs.sorane.dev/api/google/auth/callback?code=c1&state=${encodeURIComponent(loc.searchParams.get('state'))}`, {
      headers: { cookie: stateCookie },
    }),
    env,
    {
      oidcJwks: jwks,
      fetchImpl: async () => new Response(JSON.stringify({
        access_token: 'g-tool-tok',
        id_token: idToken,
        scope: 'openid email profile https://www.googleapis.com/auth/drive.file https://www.googleapis.com/auth/generative-language.retriever',
      }), { status: 200 }),
    },
  );
  const cookie = extractCookiesFromSetCookie(cbRes.headers);
  const sessForCsrf = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/auth/session', { headers: { cookie } }),
    env,
  );
  const { csrf } = await sessForCsrf.json();

  let seenBody = null;
  const mockFetch = async (_url, init) => {
    seenBody = JSON.parse(init.body);
    return new Response(
      'data: {"candidates":[{"content":{"parts":[{"functionCall":{"name":"open_document","args":{"name":"urban-comfort-analysis.xlsx"}}}]}}]}\n\n',
      { status: 200, headers: { 'content-type': 'text/event-stream' } },
    );
  };

  const res = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/gemini/stream', {
      method: 'POST',
      headers: { cookie, 'content-type': 'application/json', 'x-sorane-csrf': csrf },
      body: JSON.stringify({
        model: 'gemini-2.5-flash',
        tools: [{
          type: 'function',
          function: {
            name: 'open_document',
            description: 'Open document',
            parameters: { type: 'object', additionalProperties: false, properties: { name: { type: 'string' } } },
          },
        }],
        messages: [
          { role: 'user', content: '一覧を見せて' },
          { role: 'assistant', content: null, tool_calls: [{ id: 'call_0', type: 'function', function: { name: 'list_vault_and_samples', arguments: '{}' } }] },
          { role: 'tool', tool_call_id: 'call_0', content: '{"samples":["urban-comfort-analysis.xlsx"]}' },
          { role: 'user', content: 'それを開いて' },
        ],
      }),
    }),
    env,
    { fetchImpl: mockFetch },
  );
  assert.equal(res.status, 200);
  const sse = await res.text();
  assert.ok(sse.includes('"tool_calls"'));
  assert.ok(sse.includes('"name":"open_document"'));
  assert.ok(sse.includes('urban-comfort-analysis.xlsx'));
  assert.equal(seenBody.tools[0].functionDeclarations[0].name, 'open_document');
  assert.equal(seenBody.tools[0].functionDeclarations[0].parameters.additionalProperties, undefined);
  assert.equal(seenBody.contents[1].role, 'model');
  assert.equal(seenBody.contents[1].parts[0].functionCall.name, 'list_vault_and_samples');
  assert.equal(seenBody.contents[2].role, 'user');
  assert.equal(seenBody.contents[2].parts[0].functionResponse.name, 'list_vault_and_samples');

  const parts = [
    { text: '確認中', thought: true, thoughtSignature: 'thinking-signature' },
    { functionCall: { id: 'gemini-open-id', name: 'open_document', args: { path: '/samples/mynumber-law-2023-comparison.jtd' } }, thoughtSignature: 'call-signature' },
    { functionCall: { id: 'gemini-list-id', name: 'list_vault_and_samples', args: {} } },
  ];
  const exchange = (messages, fetchImpl) => dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/gemini/stream', {
      method: 'POST',
      headers: { cookie, 'content-type': 'application/json', 'x-sorane-csrf': csrf },
      body: JSON.stringify({ messages }),
    }),
    env,
    { fetchImpl },
  );
  const prompt = { role: 'user', content: '一太郎のサンプルを見たい' };
  const first = await exchange([prompt], async (url) => {
    assert.match(url, /gemini-3\.5-flash-lite:streamGenerateContent/);
    return new Response(parts.map((part) =>
      `data: ${JSON.stringify({ candidates: [{ content: { parts: [part] } }] })}\n\n`
    ).join('') + 'data: {"candidates":[{"finishReason":"STOP"}]}\n\n');
  });
  const deltas = (await first.text()).split('\n')
    .filter((line) => line.startsWith('data: {'))
    .map((line) => JSON.parse(line.slice(6)).choices[0].delta);
  assert.ok(deltas.every((delta) => delta.content === undefined));
  const calls = deltas.flatMap((delta) => delta.tool_calls ?? []);
  assert.equal(calls.length, 2);
  const results = ['{"error":"document_not_found"}', '{"samples":[]}'];
  const next = await exchange([
    prompt,
    { role: 'assistant', tool_calls: calls, gemini_parts: deltas.flatMap((delta) => delta.gemini_parts) },
    ...calls.map(({ id }, i) => ({ role: 'tool', tool_call_id: id, content: results[i] })),
  ], async (_url, init) => {
    const { contents } = JSON.parse(init.body);
    assert.deepEqual(contents[1], { role: 'model', parts });
    assert.deepEqual(contents[2], {
      role: 'user',
      parts: parts.slice(1).map(({ functionCall }, i) => ({
        functionResponse: { name: functionCall.name, id: functionCall.id, response: JSON.parse(results[i]) },
      })),
    });
    return new Response('data: {"candidates":[{"content":{"parts":[{"text":"結果を確認しました"}]},"finishReason":"STOP"}]}\n\n');
  });
  assert.equal(next.status, 200);
  assert.match(await next.text(), /"content":"結果を確認しました"/);

  const truncated = await exchange([prompt], async () => new Response(
    'data: {"candidates":[{"content":{"parts":[{"text":"途中"}]}}]}\n\n',
  ));
  const truncatedBody = await truncated.text();
  assert.match(truncatedBody, /"content":"途中"/);
  assert.doesNotMatch(truncatedBody, /\[DONE\]|finish_reason/);

  const limited = await exchange([prompt], async () => new Response(
    'data: {"candidates":[{"finishReason":"MAX_TOKENS"}]}\n\n',
  ));
  assert.match(await limited.text(), /"finish_reason":"length"/);

});

function createMockWebSocketPair() {
  const makeSide = () => {
    const listeners = new Map();
    return {
      accepted: false,
      sent: [],
      closedWith: null,
      peer: null,
      accept() {
        this.accepted = true;
      },
      send(data) {
        this.sent.push(data);
        if (this.peer) {
          this.peer._emit('message', { data });
        }
      },
      close(code, reason) {
        this.closedWith = { code, reason };
        if (this.peer) {
          this.peer._emit('close', { code, reason });
        }
      },
      addEventListener(type, fn) {
        if (!listeners.has(type)) listeners.set(type, []);
        listeners.get(type).push(fn);
      },
      _emit(type, event) {
        for (const fn of listeners.get(type) ?? []) {
          fn(event);
        }
      },
    };
  };
  const a = makeSide();
  const b = makeSide();
  a.peer = b;
  b.peer = a;
  return [a, b];
}

test('Google Vault /api/google/gemini/live validates auth, origin, upgrade, and relays WebSocket messages', async () => {
  const env = {
    GOOGLE_OAUTH_CLIENT_ID: 'client-id',
    GOOGLE_OAUTH_CLIENT_SECRET: 'client-secret',
    GOOGLE_SESSION_SECRET: 'session-secret-0123456789abcdef',
  };

  // Unauthenticated -> 401 google_login_required
  const unauthRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/gemini/live', {
      headers: { Upgrade: 'websocket' },
    }),
    env,
  );
  assert.equal(unauthRes.status, 401);
  assert.equal((await unauthRes.json()).error, 'google_login_required');

  // Obtain authenticated cookie with Gemini scope
  const loginRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/auth/login?include_gemini=1'),
    env,
  );
  const loc = new URL(loginRes.headers.get('location'));
  const stateCookie = extractCookiesFromSetCookie(loginRes.headers);
  const rsaPair = await crypto.subtle.generateKey(
    { name: 'RSASSA-PKCS1-v1_5', modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]), hash: 'SHA-256' },
    true,
    ['sign', 'verify'],
  );
  const rsaPubJwk = await crypto.subtle.exportKey('jwk', rsaPair.publicKey);
  rsaPubJwk.kid = 'g-kid-live';
  rsaPubJwk.alg = 'RS256';
  const nowSec = Math.floor(Date.now() / 1000);
  const hdr = base64UrlEncode(new TextEncoder().encode(JSON.stringify({ alg: 'RS256', typ: 'JWT', kid: 'g-kid-live' })));
  const pld = base64UrlEncode(new TextEncoder().encode(JSON.stringify({
    iss: 'https://accounts.google.com',
    aud: env.GOOGLE_OAUTH_CLIENT_ID,
    sub: 'sub-live',
    email: 'live@sorane.dev',
    email_verified: true,
    nonce: loc.searchParams.get('nonce'),
    iat: nowSec,
    exp: nowSec + 3600,
  })));
  const sig = new Uint8Array(await crypto.subtle.sign({ name: 'RSASSA-PKCS1-v1_5' }, rsaPair.privateKey, new TextEncoder().encode(`${hdr}.${pld}`)));
  const idToken = `${hdr}.${pld}.${base64UrlEncode(sig)}`;

  const cbRes = await dispatchGoogleVault(
    new Request(`https://docs.sorane.dev/api/google/auth/callback?code=c1&state=${encodeURIComponent(loc.searchParams.get('state'))}`, {
      headers: { cookie: stateCookie },
    }),
    env,
    {
      oidcJwks: { keys: [rsaPubJwk] },
      fetchImpl: async (url) => {
        if (url === 'https://oauth2.googleapis.com/token') {
          return new Response(JSON.stringify({
            access_token: 'live-access-tok',
            id_token: idToken,
            scope: 'openid email profile https://www.googleapis.com/auth/generative-language.retriever',
          }), { status: 200 });
        }
        return new Response(JSON.stringify({ files: [] }), { status: 200 });
      },
    },
  );
  const cookie = extractCookiesFromSetCookie(cbRes.headers);

  // Cross-origin -> 403 invalid_origin
  const originRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/gemini/live', {
      headers: { cookie, Origin: 'https://evil.example', Upgrade: 'websocket' },
    }),
    env,
  );
  assert.equal(originRes.status, 403);
  assert.equal((await originRes.json()).error, 'invalid_origin');

  // Missing Upgrade: websocket -> 426 upgrade_required
  const noUpgradeRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/gemini/live', {
      headers: { cookie, Origin: 'https://docs.sorane.dev' },
    }),
    env,
  );
  assert.equal(noUpgradeRes.status, 426);
  assert.equal((await noUpgradeRes.json()).error, 'upgrade_required');

  // Valid WebSocket upgrade + bidirectional relay
  const [browserClient, serverSide] = createMockWebSocketPair();
  const [upstreamServerSide, upstreamGemini] = createMockWebSocketPair();
  let seenUpstreamUrl = '';
  let seenUpstreamAuth = '';

  const liveRes = await dispatchGoogleVault(
    new Request('https://docs.sorane.dev/api/google/gemini/live', {
      headers: { cookie, Origin: 'https://docs.sorane.dev', Upgrade: 'websocket' },
    }),
    env,
    {
      fetchImpl: async (url, init) => {
        seenUpstreamUrl = String(url);
        seenUpstreamAuth = init?.headers?.Authorization ?? '';
        return { status: 101, webSocket: upstreamServerSide };
      },
      webSocketPairFactory: () => [browserClient, serverSide],
      webSocketResponseFactory: (client) => ({ status: 101, webSocket: client, headers: new Headers() }),
    },
  );
  assert.equal(liveRes.status, 101);
  assert.equal(
    seenUpstreamUrl,
    'https://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent',
  );
  assert.equal(seenUpstreamAuth, 'Bearer live-access-tok');
  assert.equal(serverSide.accepted, true);
  assert.equal(upstreamServerSide.accepted, true);

  // Browser -> Gemini setup relay
  browserClient.send(JSON.stringify({ setup: { model: 'models/gemini-3.8-live' } }));
  assert.equal(upstreamGemini.sent.length, 0); // upstreamGemini receives via _emit('message')
  assert.equal(upstreamServerSide.sent.length, 1);
  assert.ok(upstreamServerSide.sent[0].includes('models/gemini-3.8-live'));

  // Gemini -> Browser toolCall relay
  upstreamGemini.send(JSON.stringify({ toolCall: { functionCalls: [{ id: 'tc1', name: 'read_active_document', args: {} }] } }));
  assert.equal(serverSide.sent.length, 1);
  assert.ok(serverSide.sent[0].includes('read_active_document'));

  // Close propagation
  browserClient.close(1000, 'done');
  assert.deepEqual(upstreamServerSide.closedWith, { code: 1000, reason: 'done' });
});

test('sorane-gemini-live.js builds Live setup, converts PCM16 audio, and edits active document via tools', async () => {
  const setupMsg = buildLiveSetupMessage({ model: 'gemini-3.8-live' });
  assert.equal(setupMsg.setup.model, 'models/gemini-3.8-live');
  assert.deepEqual(setupMsg.setup.generationConfig.responseModalities, ['AUDIO']);
  const decls = setupMsg.setup.tools[0].functionDeclarations;
  assert.equal(decls.length, 4);
  assert.equal(decls[0].name, 'read_active_document');
  assert.equal(decls[0].behavior, 'NON_BLOCKING');
  assert.equal(decls[1].name, 'replace_document_text');
  assert.equal(decls[1].behavior, 'NON_BLOCKING');
  assert.equal(decls[2].name, 'append_document_text');
  assert.equal(decls[2].behavior, 'NON_BLOCKING');
  assert.equal(decls[3].name, 'undo_last_document_edit');
  assert.equal(decls[3].behavior, 'NON_BLOCKING');

  // Audio PCM16 round-trip
  const src = new Float32Array(480);
  for (let i = 0; i < src.length; i++) src[i] = Math.sin(i * 0.1) * 0.5;
  const b64 = downsampleFloat32ToPcm16Base64(src, 48000, 16000);
  const decoded = pcm16Base64ToFloat32(b64);
  assert.equal(decoded.length, 160);

  // Document tool controller read, replace, append, and undo
  let driveText = '# 議事録\n\n第1案のテキストです。\n';
  const hydrated = [];
  const edits = [];
  const controller = createLiveDocumentController({
    getOpenedFile: () => ({ id: 'file-123', name: 'minutes.md' }),
    readFileText: async () => driveText,
    saveFileText: async ({ content }) => {
      driveText = content;
    },
    onHydrate: (name, content) => hydrated.push({ name, content }),
    onEditRecorded: (ev) => edits.push(ev),
  });

  const readRes = await controller.executeToolCall({ name: 'read_active_document', args: {} });
  assert.equal(readRes.ok, true);
  assert.equal(readRes.name, 'minutes.md');
  assert.ok(readRes.content.includes('第1案のテキストです。'));
  assert.ok(readRes.numbered_content.includes('1: # 議事録'));
  assert.ok(readRes.total_lines >= 3);

  const editRes = await controller.executeToolCall({
    name: 'replace_document_text',
    args: { expected: '第1案のテキストです。', replacement: '音声対話で更新したテキストです。' },
  });
  assert.equal(editRes.ok, true);
  assert.ok(driveText.includes('音声対話で更新したテキストです。'));
  assert.equal(hydrated.length, 1);
  assert.equal(hydrated[0].name, 'minutes.md');

  const appendRes = await controller.executeToolCall({
    name: 'append_document_text',
    args: { text: '## 次回アクション\n- テスト実施' },
  });
  assert.equal(appendRes.ok, true);
  assert.ok(driveText.includes('## 次回アクション'));
  assert.equal(controller.canUndo(), true);

  const undoRes = await controller.executeToolCall({ name: 'undo_last_document_edit', args: {} });
  assert.equal(undoRes.ok, true);
  assert.ok(!driveText.includes('## 次回アクション'));
  assert.ok(driveText.includes('音声対話で更新したテキストです。'));

  const missingRes = await controller.executeToolCall({
    name: 'replace_document_text',
    args: { expected: '存在しない文字列', replacement: 'x' },
  });
  assert.equal(missingRes.error, 'expected_not_found');

  assert.equal(
    selectPreferredLiveModel(
      [{ key: 'gemini-2.5-flash-native-audio-preview-12-2025' }, { key: 'gemini-3.8-live' }],
      undefined,
    ),
    'gemini-3.8-live',
  );
  assert.equal(
    selectPreferredLiveModel(
      [{ key: 'gemini-2.5-flash-native-audio-preview-12-2025' }, { key: 'gemini-3.8-live' }],
      'gemini-2.5-flash-native-audio-preview-12-2025',
    ),
    'gemini-2.5-flash-native-audio-preview-12-2025',
  );
});




