// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import test from 'node:test';
import {
  didJwkFromPublicJwk,
  generateSigningKeyPair,
  keyHashFromDid,
} from '../../www/spot/delivery-envelope.js';
import { buildChallengeHeaders } from '../../www/spot/delivery-client.js';
import {
  createMemoryDeliveryRelayStore,
  createMemoryDeliveryThreadStore,
  handleDeliveryRequest,
} from '../../worker/delivery-relay.js';

async function authHeaders(store, keyPair, nowMs) {
  const did = await didJwkFromPublicJwk(keyPair.publicJwk);
  const bucket = await keyHashFromDid(did);
  const chRes = await handleDeliveryRequest(
    new Request(`https://relay.example/api/delivery/v1/challenge?recipient_bucket=${bucket}`),
    store,
    { nowMs: () => nowMs },
  );
  assert.equal(chRes.status, 200);
  const { nonce } = await chRes.json();
  const headers = await buildChallengeHeaders({
    did,
    privateJwk: keyPair.privateJwk,
    nonce,
  });
  return { did, bucket, headers };
}

test('delivery threads support bidirectional messages, human handoff invitation, access control, and acceptance', async () => {
  const store = createMemoryDeliveryRelayStore();
  const threadStore = createMemoryDeliveryThreadStore();
  const options = { threadStore, nowMs: () => 1_700_000_000_000 };

  const senderKeys = await generateSigningKeyPair();
  const recipientKeys = await generateSigningKeyPair();
  const supportKeys = await generateSigningKeyPair();
  const outsiderKeys = await generateSigningKeyPair();

  const senderDid = await didJwkFromPublicJwk(senderKeys.publicJwk);
  const senderBucket = await keyHashFromDid(senderDid);
  const recipientDid = await didJwkFromPublicJwk(recipientKeys.publicJwk);
  const recipientBucket = await keyHashFromDid(recipientDid);
  const supportDid = await didJwkFromPublicJwk(supportKeys.publicJwk);
  const supportBucket = await keyHashFromDid(supportDid);

  // 1. Origin school creates thread with initial encrypted submission.
  const a1 = await authHeaders(store, senderKeys, 1_700_000_000_000);
  const createRes = await handleDeliveryRequest(
    new Request('https://relay.example/api/delivery/v1/threads', {
      method: 'POST',
      headers: { 'content-type': 'application/json', ...a1.headers },
      body: JSON.stringify({
        thread_id: 'thr_school_01',
        procedure: 'school-record-transfer',
        participants: [senderBucket, recipientBucket],
        message_id: 'msg_0001',
        envelope: 'encrypted-submission-v1',
      }),
    }),
    store,
    options,
  );
  assert.equal(createRes.status, 201);
  const created = await createRes.json();
  assert.equal(created.thread.status, 'submitted');

  // 2. Destination school posts clarification_request.
  const a2 = await authHeaders(store, recipientKeys, 1_700_000_001_000);
  const clarRes = await handleDeliveryRequest(
    new Request('https://relay.example/api/delivery/v1/threads/message', {
      method: 'POST',
      headers: { 'content-type': 'application/json', ...a2.headers },
      body: JSON.stringify({
        thread_id: 'thr_school_01',
        message_id: 'msg_0002',
        kind: 'clarification_request',
        envelope: 'encrypted-clarification-card',
      }),
    }),
    store,
    { ...options, nowMs: () => 1_700_000_001_000 },
  );
  assert.equal(clarRes.status, 201);
  assert.equal((await clarRes.json()).thread.status, 'needs_clarification');

  // 3. Outsider is forbidden from reading the thread.
  const outsiderAuth = await authHeaders(store, outsiderKeys, 1_700_000_002_000);
  const forbiddenRes = await handleDeliveryRequest(
    new Request('https://relay.example/api/delivery/v1/threads?thread_id=thr_school_01', {
      headers: outsiderAuth.headers,
    }),
    store,
    options,
  );
  assert.equal(forbiddenRes.status, 403);

  // 4. Destination school escalates via handoff, inviting human support bucket.
  const a3 = await authHeaders(store, recipientKeys, 1_700_000_003_000);
  const handoffRes = await handleDeliveryRequest(
    new Request('https://relay.example/api/delivery/v1/threads/message', {
      method: 'POST',
      headers: { 'content-type': 'application/json', ...a3.headers },
      body: JSON.stringify({
        thread_id: 'thr_school_01',
        message_id: 'msg_0003',
        kind: 'handoff',
        invite_bucket: supportBucket,
        envelope: 'encrypted-handoff-context',
      }),
    }),
    store,
    { ...options, nowMs: () => 1_700_000_003_000 },
  );
  assert.equal(handoffRes.status, 201);
  const handoffBody = await handoffRes.json();
  assert.equal(handoffBody.thread.status, 'escalated');
  assert.ok(handoffBody.thread.participants.includes(supportBucket));

  // 5. Human support lists escalated queue and reads full thread messages.
  const s1 = await authHeaders(store, supportKeys, 1_700_000_004_000);
  const listRes = await handleDeliveryRequest(
    new Request('https://relay.example/api/delivery/v1/threads/list?status=escalated', {
      headers: s1.headers,
    }),
    store,
    options,
  );
  assert.equal(listRes.status, 200);
  const listBody = await listRes.json();
  assert.equal(listBody.items.length, 1);
  assert.equal(listBody.items[0].thread_id, 'thr_school_01');

  const s2 = await authHeaders(store, supportKeys, 1_700_000_005_000);
  const readRes = await handleDeliveryRequest(
    new Request('https://relay.example/api/delivery/v1/threads?thread_id=thr_school_01', {
      headers: s2.headers,
    }),
    store,
    options,
  );
  assert.equal(readRes.status, 200);
  const readBody = await readRes.json();
  assert.equal(readBody.items.length, 3);

  // 6. Origin school resubmits and destination school accepts.
  const a4 = await authHeaders(store, senderKeys, 1_700_000_006_000);
  const resubRes = await handleDeliveryRequest(
    new Request('https://relay.example/api/delivery/v1/threads/message', {
      method: 'POST',
      headers: { 'content-type': 'application/json', ...a4.headers },
      body: JSON.stringify({
        thread_id: 'thr_school_01',
        message_id: 'msg_0004',
        kind: 'submission',
        envelope: 'encrypted-resubmission-v2',
      }),
    }),
    store,
    { ...options, nowMs: () => 1_700_000_006_000 },
  );
  assert.equal(resubRes.status, 201);
  assert.equal((await resubRes.json()).thread.status, 'resubmitted');

  const a5 = await authHeaders(store, recipientKeys, 1_700_000_007_000);
  const acceptRes = await handleDeliveryRequest(
    new Request('https://relay.example/api/delivery/v1/threads/message', {
      method: 'POST',
      headers: { 'content-type': 'application/json', ...a5.headers },
      body: JSON.stringify({
        thread_id: 'thr_school_01',
        message_id: 'msg_0005',
        kind: 'acceptance',
        envelope: 'encrypted-acceptance-receipt',
      }),
    }),
    store,
    { ...options, nowMs: () => 1_700_000_007_000 },
  );
  assert.equal(acceptRes.status, 201);
  assert.equal((await acceptRes.json()).thread.status, 'accepted');
});
