import test from 'node:test';
import assert from 'node:assert/strict';
import {
  clearIssuerKeyCache,
  parseTrustedIssuersEnv,
  resolveDidWebDocumentUrl,
  verifyAliasVcAttestation,
  verifyTenantBearerJwt,
  createTenantJwtReplayCache,
} from '../../worker/vc-verifier.js';
import {
  createMemoryDeliveryRelayStore,
  dispatchDeliveryRelay,
} from '../../worker/delivery-relay.js';
import {
  base64UrlEncodeBytes,
  canonicalPublicP256Jwk,
  didJwkFromPublicJwk,
  sha256HexBytes,
} from '../../www/spot/delivery-verify.js';

function b64Json(obj) {
  return base64UrlEncodeBytes(new TextEncoder().encode(JSON.stringify(obj)));
}

async function createSignedJwt(header, payload, privateKey) {
  const h = b64Json(header);
  const p = b64Json(payload);
  const signingInput = `${h}.${p}`;
  const sig = new Uint8Array(
    await crypto.subtle.sign(
      { name: 'ECDSA', hash: 'SHA-256' },
      privateKey,
      new TextEncoder().encode(signingInput),
    ),
  );
  return `${signingInput}.${base64UrlEncodeBytes(sig)}`;
}

test('parseTrustedIssuersEnv parses comma-separated and JSON arrays', () => {
  assert.equal(parseTrustedIssuersEnv(undefined), undefined);
  assert.equal(parseTrustedIssuersEnv('   '), undefined);
  assert.deepEqual(
    parseTrustedIssuersEnv('https://issuer.example.jp/, did:web:gov.example.jp, bare.example.org/'),
    ['https://issuer.example.jp', 'did:web:gov.example.jp', 'bare.example.org'],
  );
  assert.deepEqual(
    parseTrustedIssuersEnv('["https://a.example.jp/","did:web:b.example.jp"]'),
    ['https://a.example.jp', 'did:web:b.example.jp'],
  );
});

test('resolveDidWebDocumentUrl resolves paths and rejects SSRF targets', () => {
  assert.equal(
    resolveDidWebDocumentUrl('did:web:issuer.example.jp'),
    'https://issuer.example.jp/.well-known/did.json',
  );
  assert.equal(
    resolveDidWebDocumentUrl('did:web:pages.example.jp:tenants:minato'),
    'https://pages.example.jp/tenants/minato/did.json',
  );
  assert.equal(
    resolveDidWebDocumentUrl('did:web:issuer.example.jp%3A8443'),
    'https://issuer.example.jp:8443/.well-known/did.json',
  );
  assert.throws(() => resolveDidWebDocumentUrl('did:web:localhost'), /Unsafe did:web target URL/);
  assert.throws(() => resolveDidWebDocumentUrl('did:web:127.0.0.1'), /Unsafe did:web target URL/);
  assert.throws(() => resolveDidWebDocumentUrl('did:web:169.254.169.254'), /Unsafe did:web target URL/);
});

test('verifyAliasVcAttestation resolves did:web publicKeyJwk dynamically and caches it', async () => {
  clearIssuerKeyCache();
  const issuerKp = await crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign', 'verify']);
  const issuerJwk = await crypto.subtle.exportKey('jwk', issuerKp.publicKey);
  const holderKp = await crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign', 'verify']);
  const holderJwk = canonicalPublicP256Jwk(await crypto.subtle.exportKey('jwk', holderKp.publicKey));
  const holderDid = didJwkFromPublicJwk(holderJwk);

  const nowSec = Math.floor(Date.now() / 1000);
  const jwt = await createSignedJwt(
    { alg: 'ES256', typ: 'JWT', kid: 'did:web:gov.example.jp#key-1' },
    {
      iss: 'did:web:gov.example.jp',
      sub: holderDid,
      iat: nowSec - 10,
      exp: nowSec + 300,
      corporate_number: '4000012010033',
      legal_name: 'Example Gov Corp',
    },
    issuerKp.privateKey,
  );

  let fetchCount = 0;
  const mockFetch = async (url) => {
    fetchCount += 1;
    assert.equal(url, 'https://gov.example.jp/.well-known/did.json');
    return new Response(
      JSON.stringify({
        id: 'did:web:gov.example.jp',
        verificationMethod: [
          {
            id: 'did:web:gov.example.jp#key-1',
            type: 'JsonWebKey2020',
            controller: 'did:web:gov.example.jp',
            publicKeyJwk: issuerJwk,
          },
        ],
        assertionMethod: ['did:web:gov.example.jp#key-1'],
      }),
      { status: 200, headers: { 'content-type': 'application/json' } },
    );
  };

  const res1 = await verifyAliasVcAttestation({
    aliasKey: 'corp:jp:4000012010033',
    did: holderDid,
    attestation: { format: 'jwt-vc', credential: jwt },
    trustedIssuers: ['did:web:gov.example.jp'],
    issuerFetch: mockFetch,
    nowSec,
  });
  assert.equal(res1.verifiedName, 'Example Gov Corp');
  assert.equal(fetchCount, 1);

  // Second verification uses cached key without fetching again
  const res2 = await verifyAliasVcAttestation({
    aliasKey: 'corp:jp:4000012010033',
    did: holderDid,
    attestation: { format: 'jwt-vc', credential: jwt },
    trustedIssuers: ['did:web:gov.example.jp'],
    issuerFetch: mockFetch,
    nowSec: nowSec + 5,
  });
  assert.equal(res2.verifiedName, 'Example Gov Corp');
  assert.equal(fetchCount, 1);

  // Untrusted issuer is rejected before fetching
  await assert.rejects(
    () => verifyAliasVcAttestation({
      aliasKey: 'corp:jp:4000012010033',
      did: holderDid,
      attestation: { format: 'jwt-vc', credential: jwt },
      trustedIssuers: ['did:web:other.example.jp'],
      issuerFetch: mockFetch,
      nowSec,
    }),
    /Untrusted VC issuer/,
  );
});

test('verifyAliasVcAttestation resolves https issuer via openid-configuration and jwks.json fallback', async () => {
  clearIssuerKeyCache();
  const issuerKp = await crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign', 'verify']);
  const issuerJwk = { ...(await crypto.subtle.exportKey('jwk', issuerKp.publicKey)), kid: 'k1' };
  const holderKp = await crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign', 'verify']);
  const holderJwk = canonicalPublicP256Jwk(await crypto.subtle.exportKey('jwk', holderKp.publicKey));
  const holderDid = didJwkFromPublicJwk(holderJwk);

  const nowSec = Math.floor(Date.now() / 1000);
  const jwt = await createSignedJwt(
    { alg: 'ES256', typ: 'JWT', kid: 'k1' },
    {
      iss: 'https://issuer.example.jp',
      sub: holderDid,
      iat: nowSec - 10,
      exp: nowSec + 300,
      org_domain: 'example.jp',
      name: 'Issuer Org',
    },
    issuerKp.privateKey,
  );

  const visited = [];
  const oidcFetch = async (url) => {
    visited.push(url);
    if (url === 'https://issuer.example.jp/.well-known/openid-configuration') {
      return new Response(JSON.stringify({ issuer: 'https://issuer.example.jp', jwks_uri: 'https://cdn.example.jp/keys.json' }), { status: 200 });
    }
    if (url === 'https://cdn.example.jp/keys.json') {
      return new Response(JSON.stringify({ keys: [issuerJwk] }), { status: 200 });
    }
    return new Response('not found', { status: 404 });
  };

  const res = await verifyAliasVcAttestation({
    aliasKey: 'google:hd:example.jp',
    did: holderDid,
    attestation: { format: 'jwt-vc', credential: jwt },
    trustedIssuers: ['issuer.example.jp'],
    issuerFetch: oidcFetch,
    nowSec,
  });
  assert.equal(res.orgDomain, 'example.jp');
  assert.deepEqual(visited, [
    'https://issuer.example.jp/.well-known/openid-configuration',
    'https://cdn.example.jp/keys.json',
  ]);

  // Fallback to /.well-known/jwks.json when openid-configuration returns 404
  clearIssuerKeyCache();
  const fallbackVisited = [];
  const fallbackFetch = async (url) => {
    fallbackVisited.push(url);
    if (url === 'https://issuer.example.jp/.well-known/openid-configuration') {
      return new Response('not found', { status: 404 });
    }
    if (url === 'https://issuer.example.jp/.well-known/jwks.json') {
      return new Response(JSON.stringify({ keys: [issuerJwk] }), { status: 200 });
    }
    return new Response('not found', { status: 404 });
  };
  const res2 = await verifyAliasVcAttestation({
    aliasKey: 'google:hd:example.jp',
    did: holderDid,
    attestation: { format: 'jwt-vc', credential: jwt },
    trustedIssuers: ['https://issuer.example.jp'],
    issuerFetch: fallbackFetch,
    nowSec,
  });
  assert.equal(res2.orgDomain, 'example.jp');
  assert.deepEqual(fallbackVisited, [
    'https://issuer.example.jp/.well-known/openid-configuration',
    'https://issuer.example.jp/.well-known/jwks.json',
  ]);

  // Rejects SSRF jwks_uri in openid-configuration
  clearIssuerKeyCache();
  const ssrfFetch = async (url) => {
    if (url === 'https://issuer.example.jp/.well-known/openid-configuration') {
      return new Response(JSON.stringify({ issuer: 'https://issuer.example.jp', jwks_uri: 'https://169.254.169.254/latest' }), { status: 200 });
    }
    return new Response('not found', { status: 404 });
  };
  await assert.rejects(
    () => verifyAliasVcAttestation({
      aliasKey: 'google:hd:example.jp',
      did: holderDid,
      attestation: { format: 'jwt-vc', credential: jwt },
      trustedIssuers: ['https://issuer.example.jp'],
      issuerFetch: ssrfFetch,
      nowSec,
    }),
    /Unsafe issuer discovery URL/,
  );
});

test('dispatchDeliveryRelay resolves person:blind alias using did:web PoP JWT or OIDC hd without shared secrets', async () => {
  clearIssuerKeyCache();
  const tenantKp = await crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign', 'verify']);
  const tenantJwk = await crypto.subtle.exportKey('jwk', tenantKp.publicKey);
  const holderKp = await crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign', 'verify']);
  const holderJwk = canonicalPublicP256Jwk(await crypto.subtle.exportKey('jwk', holderKp.publicKey));
  const holderDid = didJwkFromPublicJwk(holderJwk);
  const keyHash = await sha256HexBytes(new TextEncoder().encode(holderDid));

  const store = createMemoryDeliveryRelayStore();
  const blindAlias = `person:blind:${'a'.repeat(64)}`;
  const nowSec = Math.floor(Date.now() / 1000);

  await store.putManifest(keyHash, {
    version: 2,
    subject_did: holderDid,
    signing_public_jwk: holderJwk,
    encryption_public_jwk: holderJwk,
    inbox_url: 'https://relay.example.jp/api/delivery/v1/inbox',
    updated_at: nowSec * 1000,
    sig: 'test',
  });
  await store.bindAlias({
    alias_key: blindAlias,
    did: holderDid,
    key_hash: keyHash,
    trust_level: 'self_asserted',
    display_name: 'Alice',
    tenant_id: 'minato.example.go.jp',
    org_domain: 'minato.example.go.jp',
    attestation: { kind: 'self_asserted', verified_at: nowSec * 1000 },
    updated_at: nowSec * 1000,
  });

  const tenantFetch = async (url) => {
    if (url === 'https://minato.example.go.jp/.well-known/did.json') {
      return new Response(
        JSON.stringify({
          id: 'did:web:minato.example.go.jp',
          verificationMethod: [{ id: 'did:web:minato.example.go.jp#key-1', publicKeyJwk: tenantJwk }],
          assertionMethod: ['#key-1'],
        }),
        { status: 200 },
      );
    }
    return new Response('not found', { status: 404 });
  };

  // 1) Valid did:web PoP JWT succeeds without tenantAuthTokens / blindAliasReadToken
  const validJwt = await createSignedJwt(
    { alg: 'ES256', typ: 'JWT', kid: 'did:web:minato.example.go.jp#key-1' },
    { iss: 'did:web:minato.example.go.jp', aud: 'https://relay.example.jp', iat: nowSec - 5, exp: nowSec + 120, jti: 'tenant-jwt-valid-0001' },
    tenantKp.privateKey,
  );
  const resOk = await dispatchDeliveryRelay(
    new Request(`https://relay.example.jp/api/delivery/v1/aliases/resolve?alias=${encodeURIComponent(blindAlias)}`, {
      headers: { authorization: `Bearer ${validJwt}` },
    }),
    store,
    { issuerFetch: tenantFetch, nowMs: () => nowSec * 1000 },
  );
  assert.equal(resOk?.status, 200);
  const bodyOk = await resOk.json();
  assert.equal(bodyOk.did, holderDid);

  // 2) Wrong tenant issuer is rejected with 401
  const wrongTenantJwt = await createSignedJwt(
    { alg: 'ES256', typ: 'JWT', kid: 'did:web:evil.example.jp#key-1' },
    { iss: 'did:web:evil.example.jp', aud: 'https://relay.example.jp', iat: nowSec - 5, exp: nowSec + 120, jti: 'tenant-jwt-evil-0001' },
    tenantKp.privateKey,
  );
  const resWrongTenant = await dispatchDeliveryRelay(
    new Request(`https://relay.example.jp/api/delivery/v1/aliases/resolve?alias=${encodeURIComponent(blindAlias)}`, {
      headers: { authorization: `Bearer ${wrongTenantJwt}` },
    }),
    store,
    { issuerFetch: tenantFetch, nowMs: () => nowSec * 1000 },
  );
  assert.equal(resWrongTenant?.status, 401);

  // 3) Wrong audience is rejected with 401
  const wrongAud = await verifyTenantBearerJwt({
    token: validJwt,
    tenantId: 'minato.example.go.jp',
    audience: 'https://other-relay.example.jp',
    fetchImpl: tenantFetch,
    nowSec,
  });
  assert.equal(wrongAud, null);

  // 4) Google OIDC ID token with matching hd claim succeeds without shared secrets
  const oidcJwt = await createSignedJwt(
    { alg: 'ES256', typ: 'JWT', kid: 'google-k1' },
    {
      iss: 'https://accounts.google.com',
      aud: 'test-google-client-id',
      sub: 'user-123',
      email: 'alice@minato.example.go.jp',
      email_verified: true,
      hd: 'minato.example.go.jp',
      iat: nowSec - 5,
      exp: nowSec + 120,
    },
    tenantKp.privateKey,
  );
  const resOidc = await dispatchDeliveryRelay(
    new Request(`https://relay.example.jp/api/delivery/v1/aliases/resolve?alias=${encodeURIComponent(blindAlias)}`, {
      headers: { authorization: `Bearer ${oidcJwt}` },
    }),
    store,
    {
      oidcAudience: 'test-google-client-id',
      oidcJwks: { keys: [{ ...tenantJwk, kid: 'google-k1' }] },
      nowMs: () => nowSec * 1000,
    },
  );
  assert.equal(resOidc?.status, 200);

  // 5) The tenant PoP JWT is single-use, fresh and short-lived
  const resolveWith = async (jwt) => {
    const res = await dispatchDeliveryRelay(
      new Request(`https://relay.example.jp/api/delivery/v1/aliases/resolve?alias=${encodeURIComponent(blindAlias)}`, {
        headers: { authorization: `Bearer ${jwt}` },
      }),
      store,
      { issuerFetch: tenantFetch, nowMs: () => nowSec * 1000 },
    );
    return res?.status;
  };
  const tenantJwt = (claims) => createSignedJwt(
    { alg: 'ES256', typ: 'JWT', kid: 'did:web:minato.example.go.jp#key-1' },
    { iss: 'did:web:minato.example.go.jp', aud: 'https://relay.example.jp', ...claims },
    tenantKp.privateKey,
  );
  assert.equal(await resolveWith(validJwt), 401, 'a replayed jti is rejected');
  assert.equal(await resolveWith(await tenantJwt({ iat: nowSec, exp: nowSec + 120 })), 401, 'jti is required');
  assert.equal(await resolveWith(await tenantJwt({ exp: nowSec + 120, jti: 'tenant-jwt-no-iat-001' })), 401, 'iat is required');
  assert.equal(
    await resolveWith(await tenantJwt({ iat: nowSec, exp: nowSec + 3600, jti: 'tenant-jwt-long-0001' })),
    401,
    'a lifetime over 5 minutes is rejected',
  );
  assert.equal(await resolveWith(await tenantJwt({ iat: nowSec, exp: nowSec + 120, jti: 'tenant-jwt-fresh-001' })), 200);
});

test('the tenant JWT replay cache forgets expired entries and stays bounded', () => {
  const cache = createTenantJwtReplayCache(2);
  assert.equal(cache.claim('a', 100, 50), true);
  assert.equal(cache.claim('a', 100, 60), false);
  assert.equal(cache.claim('a', 200, 150), true, 'an expired entry can be claimed again');
  assert.equal(cache.claim('b', 300, 150), true);
  assert.equal(cache.claim('c', 300, 150), true, 'a full cache evicts instead of refusing');
  assert.equal(cache.claim('c', 300, 160), false);
});


test('issuer discovery: host entries trust only the host issuer, did docs must match and assert, OIDC issuer must match', async () => {
  const issuerKp = await crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign', 'verify']);
  const issuerJwk = { ...(await crypto.subtle.exportKey('jwk', issuerKp.publicKey)), kid: 'k1' };
  const holderKp = await crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign', 'verify']);
  const holderDid = didJwkFromPublicJwk(canonicalPublicP256Jwk(await crypto.subtle.exportKey('jwk', holderKp.publicKey)));
  const nowSec = Math.floor(Date.now() / 1000);
  const vc = (iss) => createSignedJwt(
    { alg: 'ES256', typ: 'JWT', kid: 'k1' },
    { iss, sub: holderDid, iat: nowSec - 10, exp: nowSec + 300, org_domain: 'example.jp', name: 'Org' },
    issuerKp.privateKey,
  );
  const verify = async (iss, trustedIssuers, issuerFetch) => verifyAliasVcAttestation({
    aliasKey: 'google:hd:example.jp',
    did: holderDid,
    attestation: { format: 'jwt-vc', credential: await vc(iss) },
    trustedIssuers,
    issuerFetch,
    nowSec,
  });
  const json = (body) => new Response(JSON.stringify(body), { status: 200 });

  // A bare host entry does not cover path tenants on that host.
  clearIssuerKeyCache();
  const never = async () => { throw new Error('must not fetch'); };
  await assert.rejects(() => verify('https://shared.example.jp/tenant-b', ['shared.example.jp'], never), /Untrusted VC issuer/);
  await assert.rejects(() => verify('did:web:shared.example.jp:tenant-b', ['shared.example.jp'], never), /Untrusted VC issuer/);

  // did document id must be the issuer, and only assertionMethod keys count.
  clearIssuerKeyCache();
  const vm = { id: 'did:web:a.example.jp#k1', type: 'JsonWebKey2020', publicKeyJwk: issuerJwk };
  await assert.rejects(
    () => verify('did:web:a.example.jp', ['did:web:a.example.jp'], async () => json({ id: 'did:web:b.example.jp', verificationMethod: [vm], assertionMethod: ['#k1'] })),
    /document id does not match/,
  );
  clearIssuerKeyCache();
  await assert.rejects(
    () => verify('did:web:a.example.jp', ['did:web:a.example.jp'], async () => json({ id: 'did:web:a.example.jp', verificationMethod: [vm], authentication: ['#k1'] })),
    /No assertionMethod publicKeyJwk/,
  );
  clearIssuerKeyCache();
  const ok = await verify('did:web:a.example.jp', ['did:web:a.example.jp'], async () => json({ id: 'did:web:a.example.jp', verificationMethod: [vm], assertionMethod: ['#k1'] }));
  assert.equal(ok.orgDomain, 'example.jp');

  // The OpenID configuration must name the same issuer.
  clearIssuerKeyCache();
  await assert.rejects(
    () => verify('https://c.example.jp', ['https://c.example.jp'], async (url) => (url.endsWith('openid-configuration')
      ? json({ issuer: 'https://evil.example.jp', jwks_uri: 'https://c.example.jp/keys' })
      : json({ keys: [issuerJwk] }))),
    /OpenID configuration issuer does not match/,
  );

  // Oversized documents are refused, and a failed discovery is not refetched for a minute.
  clearIssuerKeyCache();
  let fetches = 0;
  const huge = async () => {
    fetches += 1;
    return new Response(JSON.stringify({ id: 'did:web:d.example.jp', pad: 'x'.repeat(70 * 1024) }), { status: 200 });
  };
  await assert.rejects(() => verify('did:web:d.example.jp', ['did:web:d.example.jp'], huge), /too large/);
  await assert.rejects(() => verify('did:web:d.example.jp', ['did:web:d.example.jp'], huge), /too large/);
  assert.equal(fetches, 1);
});
