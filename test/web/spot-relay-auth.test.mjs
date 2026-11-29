// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import test from 'node:test';
import { generateRecipientKeyPair, sealSpotEnvelope } from '../../www/spot/cose-envelope.js';
import {
  KEY_TENANT_RE,
  SPOT_AUTH_HEADERS,
  deriveSpotTenantId,
  generateSpotSigningKey,
  signSpotRequest,
  spotTenantIdForKey,
} from '../../www/spot/relay-auth.js';
import { createMemoryRelayStore, dispatchSpotRelay } from '../../worker/spot-relay.js';

const ORIGIN = 'https://spot.sorane.dev';
const inboxUrl = (tenantId, extra = '') =>
  `${ORIGIN}/api/relay/v1/inbox?tenant_id=${encodeURIComponent(tenantId)}${extra}`;

async function seededTenant(alg = 'Ed25519') {
  const store = createMemoryRelayStore();
  const signingKey = await generateSpotSigningKey(alg);
  assert.equal(signingKey.alg, alg);
  const tenantId = await spotTenantIdForKey(signingKey);
  assert.match(tenantId, KEY_TENANT_RE);
  const { publicJwk } = await generateRecipientKeyPair('kid');
  const sealed = await sealSpotEnvelope(publicJwk, { tenantId, formId: 'evac', version: '1' }, { a: 1 });
  const submit = await dispatchSpotRelay(
    new Request(`${ORIGIN}/api/relay/v1/submit`, {
      method: 'POST',
      body: JSON.stringify({
        tenant_id: tenantId,
        items: [{ envelope_id: sealed.envelopeId, form_id: 'evac', envelope: sealed.envelope }],
      }),
    }),
    {},
    store,
  );
  assert.equal(submit?.status, 200);
  return { store, signingKey, tenantId, envelopeId: sealed.envelopeId };
}

async function readInbox(store, url, headers, env = {}) {
  const res = await dispatchSpotRelay(new Request(url, { headers }), env, store);
  return { status: res?.status, body: await res?.json() };
}

for (const alg of ['Ed25519', 'ES256']) {
  test(`signed inbox read succeeds with ${alg} and the nonce cannot be replayed`, async () => {
    const { store, signingKey, tenantId, envelopeId } = await seededTenant(alg);
    const url = inboxUrl(tenantId);
    const headers = await signSpotRequest(signingKey, 'GET', url);
    const ok = await readInbox(store, url, headers);
    assert.equal(ok.status, 200);
    assert.equal(ok.body.items.length, 1);
    assert.equal(ok.body.items[0].envelope_id, envelopeId);

    const replay = await readInbox(store, url, headers);
    assert.equal(replay.status, 401);
    assert.equal(replay.body.reason, 'replayed_nonce');

    // A freshly signed request (new nonce) works again.
    assert.equal((await readInbox(store, url, await signSpotRequest(signingKey, 'GET', url))).status, 200);
  });
}

test('unauthenticated read of a key-derived tenant is rejected', async () => {
  const { store, tenantId } = await seededTenant();
  const res = await readInbox(store, inboxUrl(tenantId), {});
  assert.equal(res.status, 401);
});

test('tampered or foreign signatures are rejected', async () => {
  const { store, signingKey, tenantId } = await seededTenant();
  const url = inboxUrl(tenantId);

  // Bad signature: flip a byte.
  const bad = await signSpotRequest(signingKey, 'GET', url);
  const sig = Buffer.from(bad[SPOT_AUTH_HEADERS.signature], 'base64url');
  sig[0] ^= 0xff;
  bad[SPOT_AUTH_HEADERS.signature] = sig.toString('base64url');
  const badRes = await readInbox(store, url, bad);
  assert.equal(badRes.status, 401);
  assert.equal(badRes.body.reason, 'bad_signature');

  // Signature over a different query (e.g. since=) does not verify for this URL.
  const other = await signSpotRequest(signingKey, 'GET', inboxUrl(tenantId, '&since=5'));
  const otherRes = await readInbox(store, url, other);
  assert.equal(otherRes.body.reason, 'bad_signature');

  // Another key cannot read this tenant (hash(pubkey) != tenant_id).
  const attackerKey = await generateSpotSigningKey();
  const attacker = await signSpotRequest(attackerKey, 'GET', url);
  const attackerRes = await readInbox(store, url, attacker);
  assert.equal(attackerRes.status, 401);
  assert.equal(attackerRes.body.reason, 'tenant_key_mismatch');

  // Claiming the victim's public key with the attacker's signature fails too.
  attacker[SPOT_AUTH_HEADERS.key] = signingKey.public_key;
  const spoofRes = await readInbox(store, url, attacker);
  assert.equal(spoofRes.body.reason, 'bad_signature');

  // Algorithm substitution changes the derived tenant ID.
  const swapped = await signSpotRequest(signingKey, 'GET', url);
  swapped[SPOT_AUTH_HEADERS.alg] = 'ES256';
  assert.equal((await readInbox(store, url, swapped)).status, 401);

  const unknown = await signSpotRequest(signingKey, 'GET', url);
  unknown[SPOT_AUTH_HEADERS.alg] = 'ML-DSA-65';
  assert.equal((await readInbox(store, url, unknown)).body.reason, 'unsupported_alg');
});

test('expired or future timestamps are rejected', async () => {
  const { store, signingKey, tenantId } = await seededTenant();
  const url = inboxUrl(tenantId);
  const old = await signSpotRequest(signingKey, 'GET', url, null, Date.now() - 6 * 60 * 1000);
  assert.equal((await readInbox(store, url, old)).body.reason, 'stale_timestamp');
  const future = await signSpotRequest(signingKey, 'GET', url, null, Date.now() + 6 * 60 * 1000);
  assert.equal((await readInbox(store, url, future)).body.reason, 'stale_timestamp');
  const nearlyOld = await signSpotRequest(signingKey, 'GET', url, null, Date.now() - 4 * 60 * 1000);
  assert.equal((await readInbox(store, url, nearlyOld)).status, 200);
});

test('signatures are not accepted for name-based tenants; admin override still works', async () => {
  const { store, signingKey } = await seededTenant();
  const url = inboxUrl('demo-city');
  const signed = await signSpotRequest(signingKey, 'GET', url);
  const res = await readInbox(store, url, signed);
  assert.equal(res.status, 401);
  assert.equal(res.body.reason, 'tenant_not_key_derived');

  const { tenantId } = await seededTenant();
  const admin = await readInbox(store, inboxUrl(tenantId), { authorization: 'Bearer ops' }, { SPOT_RELAY_READ_TOKEN: 'ops' });
  assert.equal(admin.status, 200);
  const wrongAdmin = await readInbox(store, inboxUrl(tenantId), { authorization: 'Bearer nope' }, { SPOT_RELAY_READ_TOKEN: 'ops' });
  assert.equal(wrongAdmin.status, 401);
});

test('a bearer token never unlocks a key-derived tenant without the operator secret', async () => {
  const { store, tenantId } = await seededTenant();
  assert.equal((await readInbox(store, inboxUrl(tenantId), { authorization: 'Bearer anything' })).status, 401);
  assert.equal(
    (await readInbox(store, inboxUrl(tenantId), { authorization: 'Bearer anything' }, { SPOT_RELAY_READ_TOKEN: 'ops' })).status,
    401,
  );
});

test('tenant ID derivation is deterministic and domain separated', async () => {
  const key = new Uint8Array(32).fill(7);
  const a = await deriveSpotTenantId('Ed25519', key);
  assert.equal(a, await deriveSpotTenantId('Ed25519', key));
  assert.notEqual(a, await deriveSpotTenantId('ES256', key));
  assert.match(a, KEY_TENANT_RE);
});
