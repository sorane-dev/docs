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
  createMemoryBlobStore,
  createMemoryDeliveryRelayStore,
  createMemoryDeliveryThreadStore,
  dispatchDeliveryRelay,
} from '../../worker/delivery-relay.js';

const schemaPath = resolve('docs/schemas/delivery-protocol-v2.schema.json');
const openapiPath = resolve('docs/schemas/delivery-relay-v1.openapi.json');

test('machine-readable protocol schema matches implementation constants and live artifacts', async () => {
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

  // Verify OpenAPI paths cover all core relay, directory, blob, and thread routes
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

  // Generate live EndpointManifest, SealedDeliveryEnvelope, BlobRef, and AliasBindingRecord
  const nowMs = Date.now();
  const signKp = await generateSigningKeyPair();
  const encKp = await generateEncryptionKeyPair('#enc-1');
  const did = didJwkFromPublicJwk(signKp.publicJwk);
  const keyHash = await keyHashFromDid(did);

  const manifest = await createSignedManifest({
    rootPrivateJwk: signKp.privateJwk,
    rootPublicJwk: signKp.publicJwk,
    encryptionKeys: [{ id: encKp.id, alg: encKp.alg, publicKeyJwk: encKp.publicJwk }],
    relays: [{ priority: 1, url: 'https://spot.sorane.dev/api/delivery/v1', provider: 'cloudflare' }],
    seq: 1,
    nowMs,
  });

  // Validate EndpointManifest against schema constraints
  const didRe = new RegExp(schema.$defs.DidJwk.pattern);
  const hashRe = new RegExp(schema.$defs.KeyHash.pattern);
  const envRe = new RegExp(schema.$defs.EnvelopeString.pattern);

  assert.equal(manifest.schema, schema.$defs.EndpointManifest.properties.schema.const);
  assert.match(manifest.subject_did, didRe);
  assert.match(keyHash, hashRe);
  for (const r of manifest.relays) {
    assert.ok(schema.$defs.RelayProvider.enum.includes(r.provider));
  }

  // Validate BlobRef & SealedDeliveryEnvelope
  const blob = await encryptBlobBytes(new TextEncoder().encode('schema test'), {
    filename: 'test.txt',
    mimeType: 'text/plain',
  });
  assert.match(blob.ref.blob_id, hashRe);
  assert.match(blob.ref.plain_sha256, hashRe);

  const sealed = await sealDeliveryEnvelope({
    senderPrivateJwk: signKp.privateJwk,
    senderPublicJwk: signKp.publicJwk,
    recipientManifest: manifest,
    docId: 'doc-schema-1',
    contentType: 'text/plain',
    payload: { kind: 'jtd', filename: 'test.txt', blob_ref: blob.ref },
    nowMs,
  });
  assert.match(sealed.envelope, envRe);
  assert.match(sealed.envelopeId, hashRe);

  // Validate live AliasBindingRecord from dispatchDeliveryRelay
  const store = createMemoryDeliveryRelayStore();
  const bindReq = new Request('https://relay.example.jp/api/delivery/v1/aliases/bind', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({
      alias_key: 'local:schema-check',
      display_name: 'Schema Check',
      manifest,
    }),
  });
  const bindRes = await dispatchDeliveryRelay(bindReq, store, {
    blobStore: createMemoryBlobStore(),
    threadStore: createMemoryDeliveryThreadStore(),
    nowMs: () => nowMs,
  });
  assert.equal(bindRes?.status, 200);
  const bindJson = await bindRes.json();
  const binding = bindJson.binding;
  for (const reqField of schema.$defs.AliasBindingRecord.required) {
    assert.ok(binding[reqField] !== undefined, `Missing required AliasBindingRecord field: ${reqField}`);
  }
  assert.ok(schema.$defs.TrustLevel.enum.includes(binding.trust_level));
  assert.ok(schema.$defs.AliasAttestation.properties.kind.enum.includes(binding.attestation.kind));
});
