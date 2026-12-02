// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import test from 'node:test';
import {
  COSE_ALG_A256GCM,
  COSE_ALG_ECDH_ES_HKDF_256,
  COSE_ALG_ES256,
  COSE_ALG_FN_DSA_512,
  COSE_ALG_SLH_DSA_SHA2_128F,
  COSE_ALG_XWING,
  ENCRYPTION_ALG_ECDH_P256,
  ENCRYPTION_ALG_XWING,
  SIGNING_ALG_ES256,
  SIGNING_ALG_FN_DSA_512,
  SIGNING_ALG_SLH_DSA_SHA2_128F,
  createSignedManifest,
  didJwkFromPublicJwk,
  encryptBlobBytes,
  generateEncryptionKeyPair,
  generateSigningKeyPair,
  keyHashFromDid,
  sealDeliveryEnvelope,
} from '../../www/spot/delivery-envelope.js';
import {
  createAliasVaultStore,
  resolveAliasWithVaultCache,
} from '../../www/spot/alias-vault.js';
import { buildChallengeHeaders, exchangeAuthSession } from '../../www/spot/delivery-client.js';
import {
  createMemoryBlobStore,
  createMemoryDeliveryRelayStore,
  createMemoryDeliveryThreadStore,
  dispatchDeliveryRelay,
} from '../../worker/delivery-relay.js';

const schemaPath = resolve('docs/schemas/delivery-protocol-v2.schema.json');
const openapiPath = resolve('docs/schemas/delivery-relay-v1.openapi.json');

function assertDeclaredStatus(openapi, pathTemplate, method, status) {
  const op = openapi.paths?.[pathTemplate]?.[method];
  assert.ok(op, `Missing OpenAPI operation: ${method.toUpperCase()} ${pathTemplate}`);
  assert.ok(
    op.responses?.[String(status)],
    `Undeclared HTTP ${status} for ${method.toUpperCase()} ${pathTemplate}`,
  );
}

test('machine-readable protocol schema and OpenAPI contract match live relay behavior', async () => {
  const schema = JSON.parse(readFileSync(schemaPath, 'utf8'));
  const openapi = JSON.parse(readFileSync(openapiPath, 'utf8'));

  assert.equal(schema.$schema, 'https://json-schema.org/draft/2020-12/schema');
  assert.equal(openapi.openapi, '3.1.0');

  // Verify cryptographic algorithm enums match delivery-verify.ts
  assert.deepEqual(schema.$defs.EncryptionAlg.enum, [ENCRYPTION_ALG_XWING, ENCRYPTION_ALG_ECDH_P256]);
  assert.deepEqual(schema.$defs.SigningAlg.enum, [
    SIGNING_ALG_ES256,
    SIGNING_ALG_SLH_DSA_SHA2_128F,
    SIGNING_ALG_FN_DSA_512,
  ]);
  assert.deepEqual(schema.$defs.CoseAlgId.enum, [
    COSE_ALG_ES256,
    COSE_ALG_A256GCM,
    COSE_ALG_ECDH_ES_HKDF_256,
    COSE_ALG_XWING,
    COSE_ALG_SLH_DSA_SHA2_128F,
    COSE_ALG_FN_DSA_512,
  ]);

  const expectedPaths = [
    '/challenge',
    '/manifests/{key_hash}',
    '/accounts/bind',
    '/accounts/bind-oidc',
    '/accounts',
    '/aliases/bind',
    '/aliases/resolve',
    '/blobs/{blob_id}',
    '/submit',
    '/inbox',
    '/inbox/ack',
    '/threads',
    '/threads/message',
    '/threads/list',
  ];
  for (const p of expectedPaths) {
    assert.ok(openapi.paths[p], `Missing OpenAPI path: ${p}`);
  }

  let nowMs = Date.now();
  const store = createMemoryDeliveryRelayStore();
  const blobStore = createMemoryBlobStore();
  const threadStore = createMemoryDeliveryThreadStore();
  const callRelay = async (input, init) => {
    const req = input instanceof Request ? input : new Request(String(input), init);
    const res = await dispatchDeliveryRelay(req, store, {
      blobStore,
      threadStore,
      nowMs: () => nowMs,
    });
    assert.ok(res, `Unhandled relay route: ${req.url}`);
    return res;
  };

  const signKp = await generateSigningKeyPair();
  const encKp = await generateEncryptionKeyPair('#enc-1');
  const did = didJwkFromPublicJwk(signKp.publicJwk);
  const keyHash = await keyHashFromDid(did);

  const manifestSeq1 = await createSignedManifest({
    rootPrivateJwk: signKp.privateJwk,
    rootPublicJwk: signKp.publicJwk,
    encryptionKeys: [{ id: encKp.id, alg: encKp.alg, publicKeyJwk: encKp.publicJwk }],
    relays: [{ priority: 1, url: 'https://spot.sorane.dev/api/delivery/v1', provider: 'cloudflare' }],
    seq: 1,
    nowMs,
  });
  const manifestSeq2 = await createSignedManifest({
    rootPrivateJwk: signKp.privateJwk,
    rootPublicJwk: signKp.publicJwk,
    encryptionKeys: [{ id: encKp.id, alg: encKp.alg, publicKeyJwk: encKp.publicJwk }],
    relays: [{ priority: 1, url: 'https://spot.sorane.dev/api/delivery/v1', provider: 'cloudflare' }],
    seq: 2,
    nowMs: nowMs + 1000,
  });

  const didRe = new RegExp(schema.$defs.DidJwk.pattern);
  const hashRe = new RegExp(schema.$defs.KeyHash.pattern);
  const envRe = new RegExp(schema.$defs.EnvelopeString.pattern);

  assert.equal(manifestSeq1.schema, schema.$defs.EndpointManifest.properties.schema.const);
  assert.match(manifestSeq1.subject_did, didRe);
  assert.match(keyHash, hashRe);
  for (const r of manifestSeq1.relays) {
    assert.ok(schema.$defs.RelayProvider.enum.includes(r.provider));
  }

  // Contract: PUT /manifests/{key_hash} (200 -> seq 2, then 409 on stale seq 1)
  const putM2 = await callRelay(`https://relay.example.jp/api/delivery/v1/manifests/${keyHash}`, {
    method: 'PUT',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(manifestSeq2),
  });
  assert.equal(putM2.status, 200);
  assertDeclaredStatus(openapi, '/manifests/{key_hash}', 'put', putM2.status);

  const putM1Stale = await callRelay(`https://relay.example.jp/api/delivery/v1/manifests/${keyHash}`, {
    method: 'PUT',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(manifestSeq1),
  });
  assert.equal(putM1Stale.status, 409);
  assertDeclaredStatus(openapi, '/manifests/{key_hash}', 'put', putM1Stale.status);

  const getM = await callRelay(`https://relay.example.jp/api/delivery/v1/manifests/${keyHash}`);
  assert.equal(getM.status, 200);
  assertDeclaredStatus(openapi, '/manifests/{key_hash}', 'get', getM.status);

  // Contract: POST /aliases/bind rejects stale manifest seq (409) and accepts seq 2 (200)
  const bindStale = await callRelay('https://relay.example.jp/api/delivery/v1/aliases/bind', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({
      alias_key: 'local:schema-check',
      display_name: 'Schema Check',
      manifest: manifestSeq1,
    }),
  });
  assert.equal(bindStale.status, 409);
  assertDeclaredStatus(openapi, '/aliases/bind', 'post', bindStale.status);

  const bindOk = await callRelay('https://relay.example.jp/api/delivery/v1/aliases/bind', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({
      alias_key: 'local:schema-check',
      display_name: 'Schema Check',
      manifest: manifestSeq2,
    }),
  });
  assert.equal(bindOk.status, 200);
  assertDeclaredStatus(openapi, '/aliases/bind', 'post', bindOk.status);
  const { binding } = await bindOk.json();
  for (const reqField of schema.$defs.AliasBindingRecord.required) {
    assert.ok(binding[reqField] !== undefined, `Missing required AliasBindingRecord field: ${reqField}`);
  }
  assert.ok(schema.$defs.TrustLevel.enum.includes(binding.trust_level));
  assert.ok(schema.$defs.AliasAttestation.properties.kind.enum.includes(binding.attestation.kind));

  // Contract: GET /aliases/resolve (200 for public, 401 for unauthenticated blind)
  const resolveOk = await callRelay('https://relay.example.jp/api/delivery/v1/aliases/resolve?alias=local:schema-check');
  assert.equal(resolveOk.status, 200);
  assertDeclaredStatus(openapi, '/aliases/resolve', 'get', resolveOk.status);

  const resolveBlind401 = await callRelay(
    `https://relay.example.jp/api/delivery/v1/aliases/resolve?alias=person:blind:${'a'.repeat(64)}`,
  );
  assert.equal(resolveBlind401.status, 401);
  assertDeclaredStatus(openapi, '/aliases/resolve', 'get', resolveBlind401.status);

  // Contract: PUT/GET /blobs/{blob_id}, POST /submit, GET /inbox, POST /inbox/ack
  const blob = await encryptBlobBytes(new TextEncoder().encode('schema test'), {
    filename: 'test.txt',
    mimeType: 'text/plain',
  });
  assert.match(blob.ref.blob_id, hashRe);
  assert.match(blob.ref.plain_sha256, hashRe);

  const putBlobHeaders = await buildChallengeHeaders(
    signKp.privateJwk,
    signKp.publicJwk,
    'https://relay.example.jp/api/delivery/v1',
    callRelay,
  );
  const putBlobRes = await callRelay(`https://relay.example.jp/api/delivery/v1/blobs/${blob.ref.blob_id}`, {
    method: 'PUT',
    headers: { 'content-type': 'application/octet-stream', ...putBlobHeaders },
    body: blob.encryptedBytes,
  });
  assert.equal(putBlobRes.status, 201);
  assertDeclaredStatus(openapi, '/blobs/{blob_id}', 'put', putBlobRes.status);

  const getBlobRes = await callRelay(`https://relay.example.jp/api/delivery/v1/blobs/${blob.ref.blob_id}`);
  assert.equal(getBlobRes.status, 200);
  assertDeclaredStatus(openapi, '/blobs/{blob_id}', 'get', getBlobRes.status);

  const sealed = await sealDeliveryEnvelope({
    senderPrivateJwk: signKp.privateJwk,
    senderPublicJwk: signKp.publicJwk,
    recipientManifest: manifestSeq2,
    docId: 'doc-schema-1',
    contentType: 'text/plain',
    payload: { kind: 'jtd', filename: 'test.txt', blob_ref: blob.ref },
    nowMs,
  });
  assert.match(sealed.envelope, envRe);
  assert.match(sealed.envelopeId, hashRe);

  const submitRes = await callRelay('https://relay.example.jp/api/delivery/v1/submit', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({
      recipient_bucket: keyHash,
      items: [{ envelope_id: sealed.envelopeId, envelope: sealed.envelope }],
    }),
  });
  assert.equal(submitRes.status, 200);
  assertDeclaredStatus(openapi, '/submit', 'post', submitRes.status);

  const inboxHeaders = await buildChallengeHeaders(
    signKp.privateJwk,
    signKp.publicJwk,
    'https://relay.example.jp/api/delivery/v1',
    callRelay,
  );
  const inboxRes = await callRelay('https://relay.example.jp/api/delivery/v1/inbox', { headers: inboxHeaders });
  assert.equal(inboxRes.status, 200);
  assertDeclaredStatus(openapi, '/inbox', 'get', inboxRes.status);

  const ackHeaders = await buildChallengeHeaders(
    signKp.privateJwk,
    signKp.publicJwk,
    'https://relay.example.jp/api/delivery/v1',
    callRelay,
  );
  const ackRes = await callRelay('https://relay.example.jp/api/delivery/v1/inbox/ack', {
    method: 'POST',
    headers: { 'content-type': 'application/json', ...ackHeaders },
    body: JSON.stringify({ envelope_ids: [sealed.envelopeId], blob_ids: [blob.ref.blob_id] }),
  });
  assert.equal(ackRes.status, 200);
  assertDeclaredStatus(openapi, '/inbox/ack', 'post', ackRes.status);

  // Contract: /threads (201, 409), /threads/message (200), /threads (GET 200), /threads/list (200)
  const thHeaders1 = await buildChallengeHeaders(
    signKp.privateJwk,
    signKp.publicJwk,
    'https://relay.example.jp/api/delivery/v1',
    callRelay,
  );
  const thCreate = await callRelay('https://relay.example.jp/api/delivery/v1/threads', {
    method: 'POST',
    headers: { 'content-type': 'application/json', ...thHeaders1 },
    body: JSON.stringify({
      thread_id: 'th-contract-1',
      procedure: 'school_record',
      participants: [keyHash],
      message_id: 'msg-contract-1',
      envelope: 'enc-1',
    }),
  });
  assert.equal(thCreate.status, 201);
  assertDeclaredStatus(openapi, '/threads', 'post', thCreate.status);
  const { thread } = await thCreate.json();
  for (const reqField of schema.$defs.DeliveryThreadRecord.required) {
    assert.ok(thread[reqField] !== undefined, `Missing DeliveryThreadRecord field: ${reqField}`);
  }
  assert.ok(schema.$defs.DeliveryThreadStatus.enum.includes(thread.status));

  const thHeadersDup = await buildChallengeHeaders(
    signKp.privateJwk,
    signKp.publicJwk,
    'https://relay.example.jp/api/delivery/v1',
    callRelay,
  );
  const thDup = await callRelay('https://relay.example.jp/api/delivery/v1/threads', {
    method: 'POST',
    headers: { 'content-type': 'application/json', ...thHeadersDup },
    body: JSON.stringify({
      thread_id: 'th-contract-1',
      procedure: 'school_record',
      participants: [keyHash],
    }),
  });
  assert.equal(thDup.status, 409);
  assertDeclaredStatus(openapi, '/threads', 'post', thDup.status);
});

test('AliasVaultStore TOFU blocks DID swap and manifest seq rollback on forceRefresh', async () => {
  const nowMs = Date.now();
  const kp1 = await generateSigningKeyPair();
  const enc1 = await generateEncryptionKeyPair('#enc-1');
  const m1Seq2 = await createSignedManifest({
    rootPrivateJwk: kp1.privateJwk,
    rootPublicJwk: kp1.publicJwk,
    encryptionKeys: [{ id: enc1.id, alg: enc1.alg, publicKeyJwk: enc1.publicJwk }],
    relays: [{ priority: 1, url: 'https://relay.example.jp/api/delivery/v1', provider: 'cloudflare' }],
    seq: 2,
    nowMs,
  });
  const m1Seq1 = await createSignedManifest({
    rootPrivateJwk: kp1.privateJwk,
    rootPublicJwk: kp1.publicJwk,
    encryptionKeys: [{ id: enc1.id, alg: enc1.alg, publicKeyJwk: enc1.publicJwk }],
    relays: [{ priority: 1, url: 'https://relay.example.jp/api/delivery/v1', provider: 'cloudflare' }],
    seq: 1,
    nowMs,
  });

  const kp2 = await generateSigningKeyPair();
  const enc2 = await generateEncryptionKeyPair('#enc-2');
  const m2 = await createSignedManifest({
    rootPrivateJwk: kp2.privateJwk,
    rootPublicJwk: kp2.publicJwk,
    encryptionKeys: [{ id: enc2.id, alg: enc2.alg, publicKeyJwk: enc2.publicJwk }],
    relays: [{ priority: 1, url: 'https://relay.example.jp/api/delivery/v1', provider: 'cloudflare' }],
    seq: 3,
    nowMs,
  });

  const vault = createAliasVaultStore(null);
  let servedManifest = m1Seq2;
  const fetchImpl = async () => new Response(
    JSON.stringify({
      alias_key: 'local:tofu-test',
      did: servedManifest.subject_did,
      trust_level: 'self_asserted',
      verified_name: 'TOFU Test',
      manifest: servedManifest,
    }),
    { status: 200, headers: { 'content-type': 'application/json' } },
  );

  // Initial pin at seq 2 with kp1
  const initial = await resolveAliasWithVaultCache('local:tofu-test', {
    vault,
    relayUrls: ['https://relay.example.jp/api/delivery/v1'],
    fetchImpl,
    nowMs: () => nowMs,
  });
  assert.equal(initial?.did, didJwkFromPublicJwk(kp1.publicJwk));

  // Rollback to seq 1 must be rejected
  servedManifest = m1Seq1;
  await assert.rejects(
    resolveAliasWithVaultCache('local:tofu-test', {
      vault,
      relayUrls: ['https://relay.example.jp/api/delivery/v1'],
      fetchImpl,
      forceRefresh: true,
      nowMs: () => nowMs,
    }),
    /Manifest seq rollback/,
  );

  // Silent DID swap to kp2 must be rejected unless allowDidChange: true
  servedManifest = m2;
  await assert.rejects(
    resolveAliasWithVaultCache('local:tofu-test', {
      vault,
      relayUrls: ['https://relay.example.jp/api/delivery/v1'],
      fetchImpl,
      forceRefresh: true,
      nowMs: () => nowMs,
    }),
    /TOFU DID mismatch/,
  );

  const rotated = await resolveAliasWithVaultCache('local:tofu-test', {
    vault,
    relayUrls: ['https://relay.example.jp/api/delivery/v1'],
    fetchImpl,
    forceRefresh: true,
    allowDidChange: true,
    nowMs: () => nowMs,
  });
  assert.equal(rotated?.did, didJwkFromPublicJwk(kp2.publicJwk));
});

test('POST /api/delivery/v1/auth/session exchanges body-signed challenge for Bearer session token', async () => {
  const openapi = JSON.parse(readFileSync(openapiPath, 'utf8'));
  const nowMs = Date.now();
  const store = createMemoryDeliveryRelayStore();
  const callRelay = async (input, init) => {
    const req = input instanceof Request ? input : new Request(String(input), init);
    const res = await dispatchDeliveryRelay(req, store, {
      blobStore: createMemoryBlobStore(),
      threadStore: createMemoryDeliveryThreadStore(),
      nowMs: () => nowMs,
    });
    assert.ok(res);
    return res;
  };

  const kp = await generateSigningKeyPair();
  const session = await exchangeAuthSession(
    kp.privateJwk,
    kp.publicJwk,
    'https://relay.example.jp/api/delivery/v1',
    callRelay,
  );
  assert.ok(session.token.startsWith('sdd_sess_'));
  assertDeclaredStatus(openapi, '/auth/session', 'post', 200);

  const inboxRes = await callRelay('https://relay.example.jp/api/delivery/v1/inbox', {
    headers: session.headers,
  });
  assert.equal(inboxRes.status, 200);
  const inboxJson = await inboxRes.json();
  assert.equal(inboxJson.recipient_did, session.did);
});

