// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import test from 'node:test';
import {
  corporateAliasKey,
  derivePersonBlindAlias,
  isValidCorporateNumber,
  normalizeAddress,
  normalizeBirthDate,
  normalizeJapaneseOrgName,
} from '../../www/spot/alias-resolver.js';

test('Japanese corporate number check-digit and org name normalization', () => {
  // Digital Agency: 8000012010038, National Tax Agency: 7000012050002
  assert.equal(isValidCorporateNumber('8000012010038'), true);
  assert.equal(isValidCorporateNumber('７００００−１２０５−０００２'), true);
  assert.equal(isValidCorporateNumber('8000012010039'), false);
  assert.equal(corporateAliasKey('８００００-１２０１-００３８'), 'corp:jp:8000012010038');

  assert.equal(normalizeJapaneseOrgName('（株）髙橋商事'), normalizeJapaneseOrgName('㈱高橋商事'));
  assert.equal(normalizeJapaneseOrgName('(有) 齋藤工業'), normalizeJapaneseOrgName('有限会社斉藤工業'));
});

test('Japanese era birthDate and address variant normalization', () => {
  assert.equal(normalizeBirthDate('昭和60年5月3日'), '1985-05-03');
  assert.equal(normalizeBirthDate('S60.05.03'), '1985-05-03');
  assert.equal(normalizeBirthDate('令和元年5月1日'), '2019-05-01');
  assert.equal(normalizeBirthDate('20190501'), '2019-05-01');
  assert.throws(() => normalizeBirthDate('2023-02-30'), /Invalid calendar date/);

  assert.equal(
    normalizeAddress('東京都千代田区霞が関一丁目２番３号'),
    normalizeAddress('東京都千代田区霞が関1-2-3'),
  );
  assert.equal(
    normalizeAddress('大阪府大阪市北区梅田二十三丁目四番五号'),
    '大阪府大阪市北区梅田23-4-5',
  );
});

test('derivePersonBlindAlias produces identical blind key across Basic 4 Info variants and isolates tenants', async () => {
  const pepperA = 'tenant-a-secret-pepper-256bit-key';
  const pepperB = 'tenant-b-secret-pepper-256bit-key';

  const v1 = await derivePersonBlindAlias(
    {
      name: '髙橋　太郎',
      birthDate: '昭和60年5月3日',
      address: '東京都千代田区霞が関一丁目２番３号',
      sex: '男',
    },
    pepperA,
  );
  const v2 = await derivePersonBlindAlias(
    {
      name: '高橋太郎',
      birthDate: 'S60.05.03',
      address: '東京都千代田区霞が関1-2-3',
      sex: 'M',
    },
    pepperA,
  );
  assert.ok(v1.aliasKey.startsWith('person:blind:'));
  assert.equal(v1.aliasKey, v2.aliasKey);

  // Different tenant pepper yields completely unrelated blind alias
  const vOtherTenant = await derivePersonBlindAlias(
    {
      name: '高橋太郎',
      birthDate: '1985-05-03',
      address: '東京都千代田区霞が関1-2-3',
      sex: '1',
    },
    pepperB,
  );
  assert.notEqual(v1.aliasKey, vOtherTenant.aliasKey);
});

import {
  createSignedManifest,
  generateEncryptionKeyPair,
  generateSigningKeyPair,
  keyHashFromDid,
} from '../../www/spot/delivery-envelope.js';
import { buildChallengeHeaders } from '../../www/spot/delivery-client.js';
import { base64UrlEncode } from '../../www/spot/cose-envelope.js';
import {
  createMemoryDeliveryRelayStore,
  dispatchDeliveryRelay,
} from '../../worker/delivery-relay.js';
import { createFirestoreDeliveryRelayStore } from '../../deploy/firebase/firestore-delivery-store.js';
import { createSqliteDeliveryRelayStore } from '../../deploy/container/server.mjs';

function createMockFirestoreForAliases() {
  const cols = new Map();
  const getCol = (name) => {
    if (!cols.has(name)) cols.set(name, new Map());
    return cols.get(name);
  };
  return {
    collection(name) {
      const store = getCol(name);
      return {
        doc(id) {
          return {
            async get() {
              const data = store.get(id);
              return { exists: data !== undefined, data: () => data };
            },
            async set(data) {
              store.set(id, data);
            },
            async delete() {
              store.delete(id);
            },
          };
        },
        where() {
          return {
            where() { return this; },
            orderBy() { return this; },
            async get() { return { docs: [] }; },
          };
        },
      };
    },
  };
}

async function signTestJwt(claims, privateJwk, kid = 'k1') {
  const header = { alg: 'ES256', typ: 'JWT', kid };
  const h = base64UrlEncode(new TextEncoder().encode(JSON.stringify(header)));
  const p = base64UrlEncode(new TextEncoder().encode(JSON.stringify(claims)));
  const privKey = await crypto.subtle.importKey(
    'jwk',
    privateJwk,
    { name: 'ECDSA', namedCurve: 'P-256' },
    false,
    ['sign'],
  );
  const sig = new Uint8Array(
    await crypto.subtle.sign({ name: 'ECDSA', hash: 'SHA-256' }, privKey, new TextEncoder().encode(`${h}.${p}`)),
  );
  return `${h}.${p}.${base64UrlEncode(sig)}`;
}

test('Relay API /api/delivery/v1/aliases/* enforces trust levels, blind alias auth, and owner delete', async () => {
  const store = createMemoryDeliveryRelayStore();
  const alice = await generateSigningKeyPair();
  const aliceEnc = await generateEncryptionKeyPair('#enc-1');
  const bob = await generateSigningKeyPair();
  const idpKey = await generateSigningKeyPair();
  const nowSec = Math.floor(Date.now() / 1000);

  const aliceManifest = await createSignedManifest({
    rootPrivateJwk: alice.privateJwk,
    rootPublicJwk: alice.publicJwk,
    seq: 1,
    encryptionKeys: [{ id: aliceEnc.id, publicKeyJwk: aliceEnc.publicJwk }],
    relays: [{ priority: 1, url: 'https://relay.example/api/delivery/v1', provider: 'cloudflare' }],
  });

  const options = {
    nowMs: () => nowSec * 1000,
    tenantAuthTokens: { 'city-a': 'tenant-a-secret-token' },
    oidcJwks: { keys: [{ ...idpKey.publicJwk, kid: 'k1', alg: 'ES256' }] },
    fetchImpl: async (url) => {
      if (url === 'https://api.github.com/user') {
        return new Response(JSON.stringify({ id: 42, login: 'MasanorK', name: 'Masanori K' }), {
          status: 200,
          headers: { 'content-type': 'application/json' },
        });
      }
      throw new Error(`Unexpected fetch: ${url}`);
    },
    verifyVcAttestation: async ({ aliasKey, attestation }) => {
      if (aliasKey === 'corp:jp:7000012050002' && attestation.credential === 'valid-corp-vc') {
        return { verifiedName: '国税庁', credentialDigest: 'a'.repeat(64) };
      }
      return null;
    },
  };

  // 1. Reject self_asserted for corp:jp:* and github:*
  const selfCorpRes = await dispatchDeliveryRelay(
    new Request('https://relay.example/api/delivery/v1/aliases/bind', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        alias_key: 'corp:jp:8000012010038',
        trust_level: 'self_asserted',
        manifest: aliceManifest,
      }),
    }),
    store,
    options,
  );
  assert.equal(selfCorpRes.status, 403);
  assert.equal((await selfCorpRes.json()).error, 'corp_requires_attestation');

  const selfGitRes = await dispatchDeliveryRelay(
    new Request('https://relay.example/api/delivery/v1/aliases/bind', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        alias_key: 'github:masanork',
        trust_level: 'self_asserted',
        manifest: aliceManifest,
      }),
    }),
    store,
    options,
  );
  assert.equal(selfGitRes.status, 403);
  assert.equal((await selfGitRes.json()).error, 'idp_alias_requires_verification');

  // 2. GitHub OAuth bind & public resolve (case-insensitive normalization)
  const gitBindRes = await dispatchDeliveryRelay(
    new Request('https://relay.example/api/delivery/v1/aliases/bind', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        provider: 'github',
        access_token: 'gho_test_token',
        manifest: aliceManifest,
      }),
    }),
    store,
    options,
  );
  assert.equal(gitBindRes.status, 200);
  const gitBindJson = await gitBindRes.json();
  assert.equal(gitBindJson.binding.alias_key, 'github:masanork');
  assert.equal(gitBindJson.binding.trust_level, 'idp_verified');

  const gitResolveRes = await dispatchDeliveryRelay(
    new Request('https://relay.example/api/delivery/v1/aliases/resolve?alias=github:MasanorK'),
    store,
    options,
  );
  assert.equal(gitResolveRes.status, 200);
  const gitResolveJson = await gitResolveRes.json();
  assert.equal(gitResolveJson.did, alice.did);
  assert.equal(gitResolveJson.trust_level, 'idp_verified');
  assert.equal(gitResolveJson.verified_name, 'Masanori K');

  // 3. g-Biz ID OIDC bind for corp:jp:* and Google hd bind
  const gbizJwt = await signTestJwt(
    {
      iss: 'https://gbizid.go.jp',
      sub: 'gbiz-8000012010038',
      aud: 'sorane-delivery',
      name: 'デジタル庁',
      iat: nowSec - 10,
      exp: nowSec + 300,
    },
    idpKey.privateJwk,
  );
  const corpOidcRes = await dispatchDeliveryRelay(
    new Request('https://relay.example/api/delivery/v1/aliases/bind', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        provider: 'gbizid',
        id_token: gbizJwt,
        expected_audience: 'sorane-delivery',
        accepted_issuers: ['https://gbizid.go.jp'],
        alias_key: 'corp:jp:８００００-１２０１-００３８',
        manifest: aliceManifest,
      }),
    }),
    store,
    options,
  );
  assert.equal(corpOidcRes.status, 200);
  const corpResolveRes = await dispatchDeliveryRelay(
    new Request('https://relay.example/api/delivery/v1/aliases/resolve?alias=corp:jp:8000012010038'),
    store,
    options,
  );
  assert.equal(corpResolveRes.status, 200);
  assert.equal((await corpResolveRes.json()).verified_name, 'デジタル庁');

  // 4. VC-attested corporate number
  const vcBindRes = await dispatchDeliveryRelay(
    new Request('https://relay.example/api/delivery/v1/aliases/bind', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        alias_key: 'corp:jp:7000012050002',
        trust_level: 'vc_attested',
        attestation: { format: 'corp-registry', credential: 'valid-corp-vc' },
        manifest: aliceManifest,
      }),
    }),
    store,
    options,
  );
  assert.equal(vcBindRes.status, 200);
  const vcResolveRes = await dispatchDeliveryRelay(
    new Request('https://relay.example/api/delivery/v1/aliases/resolve?alias=corp:jp:7000012050002'),
    store,
    options,
  );
  assert.equal(vcResolveRes.status, 200);
  const vcResolveJson = await vcResolveRes.json();
  assert.equal(vcResolveJson.trust_level, 'vc_attested');
  assert.equal(vcResolveJson.verified_name, '国税庁');

  // 5. Blind person alias requires tenant_id on bind and tenant auth on resolve
  const blind = await derivePersonBlindAlias(
    {
      name: '山田花子',
      birthDate: '平成2年3月4日',
      address: '東京都新宿区西新宿2-8-1',
      sex: '女',
    },
    'tenant-city-a-secret-pepper-256bit',
  );
  const blindBindRes = await dispatchDeliveryRelay(
    new Request('https://relay.example/api/delivery/v1/aliases/bind', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        alias_key: blind.aliasKey,
        tenant_id: 'city-a',
        display_name: '住民窓口A',
        manifest: aliceManifest,
      }),
    }),
    store,
    options,
  );
  assert.equal(blindBindRes.status, 200);

  const blindUnauthRes = await dispatchDeliveryRelay(
    new Request(`https://relay.example/api/delivery/v1/aliases/resolve?alias=${encodeURIComponent(blind.aliasKey)}`),
    store,
    options,
  );
  assert.equal(blindUnauthRes.status, 401);

  const blindAuthRes = await dispatchDeliveryRelay(
    new Request(`https://relay.example/api/delivery/v1/aliases/resolve?alias=${encodeURIComponent(blind.aliasKey)}`, {
      headers: { authorization: 'Bearer tenant-a-secret-token' },
    }),
    store,
    options,
  );
  assert.equal(blindAuthRes.status, 200);
  assert.equal((await blindAuthRes.json()).did, alice.did);

  // 6. DELETE /api/delivery/v1/aliases/bind requires root DID challenge & owner match
  const relayFetch = (url, init) => dispatchDeliveryRelay(new Request(url, init), store, options);
  const bobHeaders = await buildChallengeHeaders(
    bob.privateJwk,
    bob.publicJwk,
    'https://relay.example/api/delivery/v1',
    relayFetch,
  );
  const badDeleteRes = await dispatchDeliveryRelay(
    new Request('https://relay.example/api/delivery/v1/aliases/bind?alias=github:masanork', {
      method: 'DELETE',
      headers: bobHeaders,
    }),
    store,
    options,
  );
  assert.equal(badDeleteRes.status, 403);

  const aliceHeaders = await buildChallengeHeaders(
    alice.privateJwk,
    alice.publicJwk,
    'https://relay.example/api/delivery/v1',
    relayFetch,
  );
  const okDeleteRes = await dispatchDeliveryRelay(
    new Request('https://relay.example/api/delivery/v1/aliases/bind?alias=github:masanork', {
      method: 'DELETE',
      headers: aliceHeaders,
    }),
    store,
    options,
  );
  assert.equal(okDeleteRes.status, 200);

  const afterDeleteRes = await dispatchDeliveryRelay(
    new Request('https://relay.example/api/delivery/v1/aliases/resolve?alias=github:masanork'),
    store,
    options,
  );
  assert.equal(afterDeleteRes.status, 404);
});

test('SQLite and Firestore DeliveryRelayStore adapters persist and delete alias bindings', async () => {
  const sampleRecord = {
    alias_key: 'corp:jp:8000012010038',
    did: 'did:jwk:eyJrdHkiOiJFQyJ9',
    key_hash: 'b'.repeat(64),
    trust_level: 'idp_verified',
    display_name: 'デジタル庁',
    attestation: { kind: 'oidc', provider: 'gbizid', verified_at: 1700000000000 },
    updated_at: 1700000000000,
  };

  const sqliteStore = createSqliteDeliveryRelayStore(':memory:');
  try {
    await sqliteStore.bindAlias(sampleRecord);
    const loaded = await sqliteStore.getAliasBinding(sampleRecord.alias_key);
    assert.deepEqual(loaded, sampleRecord);
    assert.equal(await sqliteStore.deleteAliasBinding(sampleRecord.alias_key), true);
    assert.equal(await sqliteStore.getAliasBinding(sampleRecord.alias_key), null);
  } finally {
    sqliteStore.close();
  }

  const fsStore = createFirestoreDeliveryRelayStore(createMockFirestoreForAliases());
  await fsStore.bindAlias(sampleRecord);
  const fsLoaded = await fsStore.getAliasBinding(sampleRecord.alias_key);
  assert.deepEqual(fsLoaded, sampleRecord);
  assert.equal(await fsStore.deleteAliasBinding(sampleRecord.alias_key), true);
  assert.equal(await fsStore.getAliasBinding(sampleRecord.alias_key), null);
});

import {
  createAliasVaultStore,
  formatTrustBadgeLabel,
  normalizeQueryToAliasKey,
  resolveAliasWithVaultCache,
} from '../../www/spot/alias-vault.js';
import { createDeliveryBridge } from '../../www/sorane-delivery-bridge.js';

test('AliasVaultStore TOFU cache resolves offline after initial Relay/reconcile pin', async () => {
  assert.equal(normalizeQueryToAliasKey('８００００-１２０１-００３８'), 'corp:jp:8000012010038');
  assert.equal(normalizeQueryToAliasKey('Tanaka@City.LG.JP'), 'google:email:tanaka@city.lg.jp');
  assert.equal(normalizeQueryToAliasKey('@MasanorK'), 'github:masanork');
  assert.equal(normalizeQueryToAliasKey('https://github.com/MasanorK'), 'github:masanork');
  assert.equal(formatTrustBadgeLabel('vc_attested'), '公的VC検証済');
  assert.equal(formatTrustBadgeLabel('idp_verified'), 'IdP検証済');
  assert.equal(formatTrustBadgeLabel('self_asserted'), '自己署名・要注意');

  const store = createMemoryDeliveryRelayStore();
  const agency = await generateSigningKeyPair();
  const agencyEnc = await generateEncryptionKeyPair('#enc-1');
  const idpKey = await generateSigningKeyPair();
  const nowSec = Math.floor(Date.now() / 1000);

  const agencyManifest = await createSignedManifest({
    rootPrivateJwk: agency.privateJwk,
    rootPublicJwk: agency.publicJwk,
    seq: 1,
    encryptionKeys: [{ id: agencyEnc.id, publicKeyJwk: agencyEnc.publicJwk }],
    relays: [{ priority: 1, url: 'https://relay.example/api/delivery/v1', provider: 'cloudflare' }],
  });

  const gbizJwt = await signTestJwt(
    {
      iss: 'https://gbizid.go.jp',
      sub: 'gbiz-8000012010038',
      aud: 'sorane-delivery',
      name: 'デジタル庁',
      iat: nowSec - 10,
      exp: nowSec + 300,
    },
    idpKey.privateJwk,
  );

  const relayOptions = {
    nowMs: () => nowSec * 1000,
    oidcJwks: { keys: [{ ...idpKey.publicJwk, kid: 'k1', alg: 'ES256' }] },
  };
  const bindRes = await dispatchDeliveryRelay(
    new Request('https://relay.example/api/delivery/v1/aliases/bind', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        provider: 'gbizid',
        id_token: gbizJwt,
        expected_audience: 'sorane-delivery',
        accepted_issuers: ['https://gbizid.go.jp'],
        alias_key: 'corp:jp:8000012010038',
        manifest: agencyManifest,
      }),
    }),
    store,
    relayOptions,
  );
  assert.equal(bindRes.status, 200);

  // In-memory Storage mock for localStorage persistence test
  const backing = new Map();
  const mockStorage = {
    getItem: (k) => backing.get(k) ?? null,
    setItem: (k, v) => backing.set(k, v),
  };

  let relayOnline = true;
  const flakyFetch = async (url, init) => {
    if (!relayOnline) {
      throw new Error('Disaster: relay unreachable');
    }
    return dispatchDeliveryRelay(new Request(url, init), store, relayOptions);
  };

  const vault1 = createAliasVaultStore(mockStorage);
  const bridge = createDeliveryBridge({
    deliveryBaseUrl: 'https://relay.example/api/delivery/v1',
    fetchImpl: flakyFetch,
    aliasVault: vault1,
  });

  // One-click reconcile resolution pins corp:jp:8000012010038 into Vault
  const rec = await bridge.resolveFromReconcile({
    corporateNumber: '８００００-１２０１-００３８',
    orgName: '（株）デジタル庁',
    address: '東京都千代田区紀尾井町一丁目３番',
  });
  assert.equal(rec.aliasKey, 'corp:jp:8000012010038');
  assert.equal(rec.normalizedAddress, '東京都千代田区紀尾井町1-3');
  assert.equal(rec.resolved?.did, agency.did);
  assert.equal(rec.resolved?.fromCache, false);
  assert.equal(rec.resolved?.trustLevel, 'idp_verified');

  // Simulate disaster (relay offline) and reload Vault from persisted mockStorage
  relayOnline = false;
  const vault2 = createAliasVaultStore(mockStorage);
  const cached = await resolveAliasWithVaultCache('80000-1201-0038', {
    vault: vault2,
    relayUrls: ['https://relay.example/api/delivery/v1'],
    fetchImpl: flakyFetch,
  });
  assert.ok(cached);
  assert.equal(cached.fromCache, true);
  assert.equal(cached.did, agency.did);
  assert.equal(cached.verifiedName, 'デジタル庁');
});

test('Production VC verifier validates SD-JWT signatures, _sd disclosures, kb-jwt sd_hash, and holder-binding', async () => {
  const store = createMemoryDeliveryRelayStore();
  const alice = await generateSigningKeyPair();
  const aliceEnc = await generateEncryptionKeyPair('#enc-1');
  const thief = await generateSigningKeyPair();
  const thiefEnc = await generateEncryptionKeyPair('#enc-1');
  const trustedIssuer = await generateSigningKeyPair();
  const untrustedIssuer = await generateSigningKeyPair();
  const nowSec = Math.floor(Date.now() / 1000);

  const aliceManifest = await createSignedManifest({
    rootPrivateJwk: alice.privateJwk,
    rootPublicJwk: alice.publicJwk,
    seq: 1,
    encryptionKeys: [{ id: aliceEnc.id, publicKeyJwk: aliceEnc.publicJwk }],
    relays: [{ priority: 1, url: 'https://relay.example/api/delivery/v1', provider: 'cloudflare' }],
  });
  const thiefManifest = await createSignedManifest({
    rootPrivateJwk: thief.privateJwk,
    rootPublicJwk: thief.publicJwk,
    seq: 1,
    encryptionKeys: [{ id: thiefEnc.id, publicKeyJwk: thiefEnc.publicJwk }],
    relays: [{ priority: 1, url: 'https://relay.example/api/delivery/v1', provider: 'cloudflare' }],
  });

  const makeSdDisclosure = async (salt, key, val) => {
    const raw = base64UrlEncode(new TextEncoder().encode(JSON.stringify([salt, key, val])));
    const digest = base64UrlEncode(
      new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(raw))),
    );
    return { raw, digest };
  };

  const dCorp = await makeSdDisclosure('s1', 'corporate_number', '8000012010038');
  const dName = await makeSdDisclosure('s2', 'legal_name', 'デジタル庁');

  const issuerJwt = await signTestJwt(
    {
      iss: 'https://issuer.digital.go.jp',
      vct: 'urn:jp:corp:registry',
      cnf: { jwk: alice.publicJwk },
      _sd_alg: 'sha-256',
      _sd: [dCorp.digest, dName.digest],
      iat: nowSec - 10,
      exp: nowSec + 600,
    },
    trustedIssuer.privateJwk,
    'gov-k1',
  );

  const presentedWithoutKb = `${issuerJwt}~${dCorp.raw}~${dName.raw}~`;
  const sdHash = base64UrlEncode(
    new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(presentedWithoutKb))),
  );
  const kbJwt = await signTestJwt(
    { aud: 'https://relay.example', nonce: 'n-123', iat: nowSec, sd_hash: sdHash },
    alice.privateJwk,
    'kb-1',
  );
  const validSdJwtWithKb = `${presentedWithoutKb}${kbJwt}`;

  const options = {
    nowMs: () => nowSec * 1000,
    trustedIssuerJwks: {
      'https://issuer.digital.go.jp': [{ ...trustedIssuer.publicJwk, kid: 'gov-k1', alg: 'ES256' }],
    },
  };

  // 1. Valid SD-JWT + kb-jwt binds corp:jp:8000012010038 as vc_attested
  const okRes = await dispatchDeliveryRelay(
    new Request('https://relay.example/api/delivery/v1/aliases/bind', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        alias_key: 'corp:jp:8000012010038',
        trust_level: 'vc_attested',
        attestation: { format: 'sd-jwt', credential: validSdJwtWithKb },
        manifest: aliceManifest,
      }),
    }),
    store,
    options,
  );
  assert.equal(okRes.status, 200);
  const okJson = await okRes.json();
  assert.equal(okJson.binding.trust_level, 'vc_attested');
  assert.equal(okJson.binding.display_name, 'デジタル庁');

  // 2. Rejects when no trustedIssuerJwks is configured
  const unconfiguredRes = await dispatchDeliveryRelay(
    new Request('https://relay.example/api/delivery/v1/aliases/bind', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        alias_key: 'corp:jp:8000012010038',
        trust_level: 'vc_attested',
        attestation: { format: 'sd-jwt', credential: validSdJwtWithKb },
        manifest: aliceManifest,
      }),
    }),
    store,
    { nowMs: () => nowSec * 1000 },
  );
  assert.equal(unconfiguredRes.status, 401);

  // 3. Rejects stolen VC (holder-binding mismatch against thief's manifest)
  const stolenRes = await dispatchDeliveryRelay(
    new Request('https://relay.example/api/delivery/v1/aliases/bind', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        alias_key: 'corp:jp:8000012010038',
        trust_level: 'vc_attested',
        attestation: { format: 'sd-jwt', credential: validSdJwtWithKb },
        manifest: thiefManifest,
      }),
    }),
    store,
    options,
  );
  assert.equal(stolenRes.status, 401);

  // 4. Rejects corporate number mismatch
  const mismatchRes = await dispatchDeliveryRelay(
    new Request('https://relay.example/api/delivery/v1/aliases/bind', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        alias_key: 'corp:jp:7000012050002',
        trust_level: 'vc_attested',
        attestation: { format: 'sd-jwt', credential: validSdJwtWithKb },
        manifest: aliceManifest,
      }),
    }),
    store,
    options,
  );
  assert.equal(mismatchRes.status, 401);

  // 5. Rejects untrusted issuer signature
  const forgedJwt = await signTestJwt(
    {
      iss: 'https://issuer.digital.go.jp',
      cnf: { jwk: alice.publicJwk },
      _sd: [dCorp.digest],
      iat: nowSec - 10,
      exp: nowSec + 600,
    },
    untrustedIssuer.privateJwk,
    'gov-k1',
  );
  const forgedRes = await dispatchDeliveryRelay(
    new Request('https://relay.example/api/delivery/v1/aliases/bind', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        alias_key: 'corp:jp:8000012010038',
        trust_level: 'vc_attested',
        attestation: { format: 'sd-jwt', credential: `${forgedJwt}~${dCorp.raw}~` },
        manifest: aliceManifest,
      }),
    }),
    store,
    options,
  );
  assert.equal(forgedRes.status, 401);
});

import {
  deriveBlindAliasFromCitizenVcClaims,
  stripSdJwtDisclosures,
} from '../../www/spot/alias-vault.js';

test('My Number Card and ePassport SD-JWT VCs bind blind person and passport aliases without leaking PII', async () => {
  const store = createMemoryDeliveryRelayStore();
  const holder = await generateSigningKeyPair();
  const holderEnc = await generateEncryptionKeyPair('#enc-1');
  const jpkiIssuer = await generateSigningKeyPair();
  const nowSec = Math.floor(Date.now() / 1000);

  const holderManifest = await createSignedManifest({
    rootPrivateJwk: holder.privateJwk,
    rootPublicJwk: holder.publicJwk,
    seq: 1,
    encryptionKeys: [{ id: holderEnc.id, publicKeyJwk: holderEnc.publicJwk }],
    relays: [{ priority: 1, url: 'https://relay.example/api/delivery/v1', provider: 'cloudflare' }],
  });

  const makeSdDisclosure = async (salt, key, val) => {
    const raw = base64UrlEncode(new TextEncoder().encode(JSON.stringify([salt, key, val])));
    const digest = base64UrlEncode(
      new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(raw))),
    );
    return { raw, digest };
  };

  // My Number Card SD-JWT (urn:jp:go:digital:mynumber-card:v1)
  const dName = await makeSdDisclosure('m1', 'name', '髙橋　太郎');
  const dAddr = await makeSdDisclosure('m2', 'address', '東京都千代田区霞が関一丁目２番３号');
  const dBirth = await makeSdDisclosure('m3', 'birth_date', '昭和60年5月3日');
  const dGender = await makeSdDisclosure('m4', 'gender', '男');
  const dProof = await makeSdDisclosure('m5', 'holder_binding_proof', { purpose: 'jpki-holder-passkey-binding' });

  const mynaIssuerJwt = await signTestJwt(
    {
      iss: 'https://jpki-bridge.sorane.dev',
      vct: 'urn:jp:go:digital:mynumber-card:v1',
      cnf: { jwk: holder.publicJwk },
      _sd_alg: 'sha-256',
      _sd: [dName.digest, dAddr.digest, dBirth.digest, dGender.digest, dProof.digest],
      iat: nowSec - 10,
      exp: nowSec + 600,
    },
    jpkiIssuer.privateJwk,
    'jpki-1',
  );
  const fullMynaSdJwt = `${mynaIssuerJwt}~${dName.raw}~${dAddr.raw}~${dBirth.raw}~${dGender.raw}~${dProof.raw}~`;

  // Client derives person:blind:* from Basic 4 Info claims, then strips PII disclosures before sending to Relay
  const blind = await deriveBlindAliasFromCitizenVcClaims(
    {
      name: '髙橋　太郎',
      address: '東京都千代田区霞が関一丁目２番３号',
      birth_date: '昭和60年5月3日',
      gender: '男',
    },
    'city-shelter-secret-pepper-256bit',
  );
  const strippedMynaSdJwt = stripSdJwtDisclosures(fullMynaSdJwt);
  assert.ok(!strippedMynaSdJwt.includes(dName.raw));
  assert.ok(!strippedMynaSdJwt.includes(dAddr.raw));
  assert.ok(strippedMynaSdJwt.includes(dProof.raw));

  const options = {
    nowMs: () => nowSec * 1000,
    tenantAuthTokens: { 'shelter-1': 'shelter-token-1' },
    trustedIssuerJwks: {
      'https://jpki-bridge.sorane.dev': [{ ...jpkiIssuer.publicJwk, kid: 'jpki-1', alg: 'ES256' }],
    },
  };

  const bindBlindRes = await dispatchDeliveryRelay(
    new Request('https://relay.example/api/delivery/v1/aliases/bind', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        alias_key: blind.aliasKey,
        tenant_id: 'shelter-1',
        trust_level: 'vc_attested',
        display_name: '避難所登録者',
        attestation: { format: 'sd-jwt', credential: strippedMynaSdJwt },
        manifest: holderManifest,
      }),
    }),
    store,
    options,
  );
  assert.equal(bindBlindRes.status, 200);
  const bindBlindJson = await bindBlindRes.json();
  assert.equal(bindBlindJson.binding.trust_level, 'vc_attested');

  // ePassport SD-JWT (urn:icao:9303:epassport:v1) with surname + given_names
  const pSurname = await makeSdDisclosure('p1', 'surname', 'KUSUNOKI');
  const pGiven = await makeSdDisclosure('p2', 'given_names', 'MASANORI');
  const passportJwt = await signTestJwt(
    {
      iss: 'https://jpki-bridge.sorane.dev',
      vct: 'urn:icao:9303:epassport:v1',
      cnf: { jwk: holder.publicJwk },
      _sd_alg: 'sha-256',
      _sd: [pSurname.digest, pGiven.digest],
      iat: nowSec - 10,
      exp: nowSec + 600,
    },
    jpkiIssuer.privateJwk,
    'jpki-1',
  );
  const passportRes = await dispatchDeliveryRelay(
    new Request('https://relay.example/api/delivery/v1/aliases/bind', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        alias_key: 'local:passport-holder',
        trust_level: 'vc_attested',
        attestation: { format: 'sd-jwt', credential: `${passportJwt}~${pSurname.raw}~${pGiven.raw}~` },
        manifest: holderManifest,
      }),
    }),
    store,
    options,
  );
  assert.equal(passportRes.status, 200);
  assert.equal((await passportRes.json()).binding.display_name, 'KUSUNOKI MASANORI');
});

test('DeliveryBridge.bindCitizenVcAlias binds My Number Card SD-JWT with stripped PII disclosures', async () => {
  const store = createMemoryDeliveryRelayStore();
  const holder = await generateSigningKeyPair();
  const holderEnc = await generateEncryptionKeyPair('#enc-1');
  const jpkiIssuer = await generateSigningKeyPair();
  const nowSec = Math.floor(Date.now() / 1000);

  const holderManifest = await createSignedManifest({
    rootPrivateJwk: holder.privateJwk,
    rootPublicJwk: holder.publicJwk,
    seq: 1,
    encryptionKeys: [{ id: holderEnc.id, publicKeyJwk: holderEnc.publicJwk }],
    relays: [{ priority: 1, url: 'https://relay.example/api/delivery/v1', provider: 'cloudflare' }],
  });

  const makeSdDisclosure = async (salt, key, val) => {
    const raw = base64UrlEncode(new TextEncoder().encode(JSON.stringify([salt, key, val])));
    const digest = base64UrlEncode(
      new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(raw))),
    );
    return { raw, digest };
  };
  const dName = await makeSdDisclosure('n1', 'name', '佐藤花子');
  const dAddr = await makeSdDisclosure('n2', 'address', '東京都港区芝公園4-2-8');
  const dBirth = await makeSdDisclosure('n3', 'birth_date', '1990-01-02');
  const dGender = await makeSdDisclosure('n4', 'gender', '2');
  const dProof = await makeSdDisclosure('n5', 'holder_binding_proof', { purpose: 'jpki-holder-passkey-binding' });

  const jwt = await signTestJwt(
    {
      iss: 'https://jpki-bridge.sorane.dev',
      vct: 'urn:jp:go:digital:mynumber-card:v1',
      cnf: { jwk: holder.publicJwk },
      _sd: [dName.digest, dAddr.digest, dBirth.digest, dGender.digest, dProof.digest],
      iat: nowSec - 10,
      exp: nowSec + 600,
    },
    jpkiIssuer.privateJwk,
    'jpki-1',
  );
  const fullVc = `${jwt}~${dName.raw}~${dAddr.raw}~${dBirth.raw}~${dGender.raw}~${dProof.raw}~`;

  const relayOptions = {
    nowMs: () => nowSec * 1000,
    tenantAuthTokens: { 'minato-ku': 'minato-read-secret' },
    trustedIssuerJwks: {
      'https://jpki-bridge.sorane.dev': [{ ...jpkiIssuer.publicJwk, kid: 'jpki-1', alg: 'ES256' }],
    },
  };
  const bridge = createDeliveryBridge({
    deliveryBaseUrl: 'https://relay.example/api/delivery/v1',
    fetchImpl: (url, init) => dispatchDeliveryRelay(new Request(url, init), store, relayOptions),
  });

  const bound = await bridge.bindCitizenVcAlias({
    credentialText: fullVc,
    manifest: holderManifest,
    tenantId: 'minato-ku',
    tenantPepper: 'minato-ku-pepper-256bit-secret',
    displayName: '港区避難者',
  });
  assert.equal(bound.ok, true);
  assert.equal(bound.binding.trust_level, 'vc_attested');
  assert.ok(bound.binding.alias_key.startsWith('person:blind:'));

  const resolved = await bridge.resolveRecipient(bound.binding.alias_key, [], {
    tenantReadToken: 'minato-read-secret',
  });
  assert.equal(resolved.manifest.subject_did, holder.did);
  assert.equal(resolved.trustLevel, 'vc_attested');
});





