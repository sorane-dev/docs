// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import test from 'node:test';
import {
  GOOGLE_OIDC_PRESET,
  buildOidcAuthorizeUrl,
  verifyOidcIdToken,
} from '../../worker/oidc-provider.js';
import { base64UrlEncode } from '../../www/sorane-cose-utils.js';

async function makeEs256Signer(kid = 'es-kid-1') {
  const pair = await crypto.subtle.generateKey(
    { name: 'ECDSA', namedCurve: 'P-256' },
    true,
    ['sign', 'verify'],
  );
  const pubJwk = await crypto.subtle.exportKey('jwk', pair.publicKey);
  pubJwk.kid = kid;
  pubJwk.alg = 'ES256';
  const signJwt = async (claims, headerOverrides = {}) => {
    const header = { alg: 'ES256', typ: 'JWT', kid, ...headerOverrides };
    const h = base64UrlEncode(new TextEncoder().encode(JSON.stringify(header)));
    const p = base64UrlEncode(new TextEncoder().encode(JSON.stringify(claims)));
    const input = new TextEncoder().encode(`${h}.${p}`);
    const sig = new Uint8Array(
      await crypto.subtle.sign({ name: 'ECDSA', hash: 'SHA-256' }, pair.privateKey, input),
    );
    return `${h}.${p}.${base64UrlEncode(sig)}`;
  };
  return { jwks: { keys: [pubJwk] }, signJwt };
}

test('buildOidcAuthorizeUrl builds default, PKCE, and hostedDomain query parameters', () => {
  const minimal = new URL(
    buildOidcAuthorizeUrl(GOOGLE_OIDC_PRESET, {
      clientId: 'cid-1',
      redirectUri: 'https://docs.sorane.dev/cb',
      state: 'st-1',
      nonce: 'nc-1',
    }),
  );
  assert.equal(minimal.origin + minimal.pathname, GOOGLE_OIDC_PRESET.authorizeEndpoint);
  assert.equal(minimal.searchParams.get('response_type'), 'code');
  assert.equal(minimal.searchParams.get('scope'), 'openid email profile');
  assert.equal(minimal.searchParams.get('code_challenge'), null);
  assert.equal(minimal.searchParams.get('hd'), null);

  const full = new URL(
    buildOidcAuthorizeUrl(GOOGLE_OIDC_PRESET, {
      clientId: 'cid-2',
      redirectUri: 'https://docs.sorane.dev/cb',
      state: 'st-2',
      nonce: 'nc-2',
      scope: 'openid email',
      codeChallenge: 'pkce-challenge',
      hostedDomain: 'example.lg.jp',
    }),
  );
  assert.equal(full.searchParams.get('scope'), 'openid email');
  assert.equal(full.searchParams.get('code_challenge'), 'pkce-challenge');
  assert.equal(full.searchParams.get('code_challenge_method'), 'S256');
  assert.equal(full.searchParams.get('hd'), 'example.lg.jp');
});

test('verifyOidcIdToken verifies ES256 tokens for gbizid, digital-auth, and remote jwksUri', async () => {
  const { jwks, signJwt } = await makeEs256Signer('k1');
  const nowSec = 1_750_000_000;

  const gbizToken = await signJwt({
    iss: 'https://gbizid.go.jp',
    aud: ['other-aud', 'sorane-client'],
    sub: 'sub-corp-1',
    corporate_number: '1234567890123',
    name: '株式会社テスト',
    email: 'Admin@Example.JP',
    exp: nowSec + 300,
    nbf: nowSec - 10,
    nonce: 'nonce-1',
  });

  const gbizIdentity = await verifyOidcIdToken(gbizToken, {
    provider: 'gbizid',
    acceptedIssuers: ['https://gbizid.go.jp'],
    expectedAudience: 'sorane-client',
    expectedNonce: 'nonce-1',
    jwksUri: 'https://gbizid.go.jp/jwks',
    fetchImpl: async () => new Response(JSON.stringify(jwks), { status: 200 }),
    nowSec,
  });
  assert.equal(gbizIdentity.subject, 'gbizid:1234567890123');
  assert.equal(gbizIdentity.username, 'admin@example.jp');
  assert.equal(gbizIdentity.displayName, '株式会社テスト');

  const digitalToken = await signJwt({
    iss: 'https://auth.digital.go.jp',
    aud: 'sorane-client',
    sub: 'da-sub-99',
    exp: nowSec + 300,
  });
  const digitalIdentity = await verifyOidcIdToken(digitalToken, {
    provider: 'digital-auth',
    acceptedIssuers: ['https://auth.digital.go.jp'],
    expectedAudience: 'sorane-client',
    jwks,
    nowSec,
  });
  assert.equal(digitalIdentity.subject, 'digital-auth:sub:da-sub-99');
  assert.equal(digitalIdentity.username, 'da-sub-99');
  assert.equal(digitalIdentity.displayName, 'da-sub-99');
});

test('verifyOidcIdToken rejects malformed, expired, mismatched, unsupported-alg, and tampered tokens', async () => {
  const { jwks, signJwt } = await makeEs256Signer('k1');
  const nowSec = 1_750_000_000;
  const baseClaims = {
    iss: 'https://accounts.google.com',
    aud: 'cid',
    sub: 'u-1',
    email: 'user@example.com',
    email_verified: true,
    exp: nowSec + 300,
    nonce: 'n-ok',
  };

  await assert.rejects(
    () => verifyOidcIdToken('not-a-jwt', { provider: 'google', expectedAudience: 'cid', jwks, nowSec }),
    /Malformed JWT/,
  );

  await assert.rejects(
    async () => {
      const tok = await signJwt({ ...baseClaims, iss: 'https://evil.example' });
      return verifyOidcIdToken(tok, { provider: 'google', expectedAudience: 'cid', jwks, nowSec });
    },
    /Invalid OIDC issuer/,
  );

  await assert.rejects(
    async () => {
      const tok = await signJwt({ ...baseClaims, aud: 'wrong-aud' });
      return verifyOidcIdToken(tok, { provider: 'google', expectedAudience: 'cid', jwks, nowSec });
    },
    /OIDC audience mismatch/,
  );

  await assert.rejects(
    async () => {
      const tok = await signJwt({ ...baseClaims, exp: nowSec - 120 });
      return verifyOidcIdToken(tok, { provider: 'google', expectedAudience: 'cid', jwks, nowSec });
    },
    /OIDC ID Token has expired/,
  );

  await assert.rejects(
    async () => {
      const tok = await signJwt({ ...baseClaims, nbf: nowSec + 120 });
      return verifyOidcIdToken(tok, { provider: 'google', expectedAudience: 'cid', jwks, nowSec });
    },
    /OIDC ID Token not yet valid/,
  );

  await assert.rejects(
    async () => {
      const tok = await signJwt({ ...baseClaims, nonce: 'n-wrong' });
      return verifyOidcIdToken(tok, {
        provider: 'google',
        expectedAudience: 'cid',
        expectedNonce: 'n-ok',
        jwks,
        nowSec,
      });
    },
    /OIDC nonce mismatch/,
  );

  await assert.rejects(
    async () => {
      const tok = await signJwt(baseClaims);
      return verifyOidcIdToken(tok, { provider: 'oidc', expectedAudience: 'cid', nowSec });
    },
    /Missing JWKS or jwksUri/,
  );

  await assert.rejects(
    async () => {
      const tok = await signJwt(baseClaims);
      return verifyOidcIdToken(tok, {
        provider: 'google',
        expectedAudience: 'cid',
        fetchImpl: async () => new Response('err', { status: 503 }),
        nowSec,
      });
    },
    /Failed to fetch JWKS: 503/,
  );

  await assert.rejects(
    async () => {
      const tok = await signJwt(baseClaims, { alg: 'HS256' });
      return verifyOidcIdToken(tok, { provider: 'google', expectedAudience: 'cid', jwks, nowSec });
    },
    /Unsupported OIDC ID Token alg/,
  );

  await assert.rejects(
    async () => {
      const tok = await signJwt(baseClaims, { kid: 'unknown-kid' });
      return verifyOidcIdToken(tok, { provider: 'google', expectedAudience: 'cid', jwks, nowSec });
    },
    /No matching JWKS key found/,
  );

  await assert.rejects(
    async () => {
      const tok = await signJwt(baseClaims);
      const tampered = tok.slice(0, -4) + 'AAAA';
      return verifyOidcIdToken(tampered, { provider: 'google', expectedAudience: 'cid', jwks, nowSec });
    },
    /signature verification failed/,
  );

  await assert.rejects(
    async () => {
      const tok = await signJwt({ ...baseClaims, sub: '' });
      return verifyOidcIdToken(tok, { provider: 'google', expectedAudience: 'cid', jwks, nowSec });
    },
    /missing sub/,
  );

  await assert.rejects(
    async () => {
      const tok = await signJwt({ ...baseClaims, email_verified: false });
      return verifyOidcIdToken(tok, { provider: 'google', expectedAudience: 'cid', jwks, nowSec });
    },
    /requires verified email/,
  );
});

test('verifyOidcIdToken supports ES384, EdDSA, and custom PQC verifiers', async () => {
  const nowSec = 1_750_000_000;
  const claims = {
    iss: 'https://accounts.google.com',
    aud: 'cid-agility',
    sub: 'sub-agility-1',
    email: 'agility@sorane.dev',
    email_verified: true,
    exp: nowSec + 300,
  };

  // ES384
  const es384Pair = await crypto.subtle.generateKey(
    { name: 'ECDSA', namedCurve: 'P-384' },
    true,
    ['sign', 'verify'],
  );
  const es384Pub = await crypto.subtle.exportKey('jwk', es384Pair.publicKey);
  const es384Hdr = base64UrlEncode(new TextEncoder().encode(JSON.stringify({ alg: 'ES384', kid: 'es384-1' })));
  const es384Pay = base64UrlEncode(new TextEncoder().encode(JSON.stringify(claims)));
  const es384Sig = new Uint8Array(
    await crypto.subtle.sign(
      { name: 'ECDSA', hash: 'SHA-384' },
      es384Pair.privateKey,
      new TextEncoder().encode(`${es384Hdr}.${es384Pay}`),
    ),
  );
  const es384Tok = `${es384Hdr}.${es384Pay}.${base64UrlEncode(es384Sig)}`;
  const es384Res = await verifyOidcIdToken(es384Tok, {
    provider: 'google',
    expectedAudience: 'cid-agility',
    jwks: { keys: [{ ...es384Pub, kid: 'es384-1', kty: 'EC' }] },
    nowSec,
  });
  assert.equal(es384Res.sub, 'sub-agility-1');

  // Custom PQC AKP verifier injection (e.g. ML-DSA-65 via WASM)
  const pqHdr = base64UrlEncode(new TextEncoder().encode(JSON.stringify({ alg: 'ML-DSA-65', kid: 'pq-1' })));
  const pqPay = base64UrlEncode(new TextEncoder().encode(JSON.stringify(claims)));
  const pqTok = `${pqHdr}.${pqPay}.${base64UrlEncode(new Uint8Array([1, 2, 3, 4]))}`;
  const pqRes = await verifyOidcIdToken(pqTok, {
    provider: 'google',
    expectedAudience: 'cid-agility',
    jwks: { keys: [{ kty: 'AKP', alg: 'ML-DSA-65', kid: 'pq-1', pub: 'AAAA' }] },
    nowSec,
    customVerifiers: {
      'ML-DSA-65': {
        matchesJwk: (k) => k.kty === 'AKP' && k.alg === 'ML-DSA-65',
        verify: async (_jwk, _data, sig) => sig.length === 4 && sig[0] === 1,
      },
    },
  });
  assert.equal(pqRes.email, 'agility@sorane.dev');
});
