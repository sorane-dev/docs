// SPDX-License-Identifier: AGPL-3.0-only
import { inspectDeliveryFixture } from './delivery-inspector-fixture.mjs';
import assert from 'node:assert/strict';
import test from 'node:test';
import {
  createSignedManifest,
  didJwkFromPublicJwk,
  generateEncryptionKeyPair,
  generateSigningKeyPair,
  keyHashFromDid,
} from '../../www/spot/delivery-envelope.js';
import {
  createDeliveryThread,
  getDeliveryThread,
  listDeliveryThreads,
  postDeliveryThreadMessage,
} from '../../www/spot/delivery-client.js';
import {
  createMemoryDeliveryRelayStore,
  createMemoryDeliveryThreadStore,
  deliveryRelayOptionsFromEnv,
  dispatchDeliveryRelay,
} from '../../worker/delivery-relay.js';
import { createDeliveryBridge } from '../../www/sorane-delivery-bridge.js';

function createRelayFetch(store, threadStore, getNowMs) {
  return async (input, init) => {
    const req = new Request(input, init);
    const res = await dispatchDeliveryRelay(req, store, {
      threadStore,
      nowMs: getNowMs,
    });
    return res ?? new Response(null, { status: 404 });
  };
}

test('delivery threads support bidirectional messages, human handoff invitation, access control, and acceptance', async () => {
  const store = createMemoryDeliveryRelayStore();
  const threadStore = createMemoryDeliveryThreadStore();
  let nowMs = 1_700_000_000_000;
  const fetchImpl = createRelayFetch(store, threadStore, () => nowMs);
  const relayBase = 'https://relay.example/api/delivery/v1';

  const senderKeys = await generateSigningKeyPair();
  const recipientKeys = await generateSigningKeyPair();
  const supportKeys = await generateSigningKeyPair();
  const outsiderKeys = await generateSigningKeyPair();

  const senderAuth = { rootPrivateJwk: senderKeys.privateJwk, rootPublicJwk: senderKeys.publicJwk };
  const recipientAuth = { rootPrivateJwk: recipientKeys.privateJwk, rootPublicJwk: recipientKeys.publicJwk };
  const supportAuth = { rootPrivateJwk: supportKeys.privateJwk, rootPublicJwk: supportKeys.publicJwk };
  const outsiderAuth = { rootPrivateJwk: outsiderKeys.privateJwk, rootPublicJwk: outsiderKeys.publicJwk };

  const senderBucket = await keyHashFromDid(didJwkFromPublicJwk(senderKeys.publicJwk));
  const recipientBucket = await keyHashFromDid(didJwkFromPublicJwk(recipientKeys.publicJwk));
  const supportBucket = await keyHashFromDid(didJwkFromPublicJwk(supportKeys.publicJwk));

  // 1. Origin school creates thread with initial encrypted submission.
  const created = await createDeliveryThread(
    relayBase,
    senderAuth,
    {
      threadId: 'thr_school_01',
      procedure: 'school-record-transfer',
      participants: [senderBucket, recipientBucket],
      messageId: 'msg_0001',
      envelope: 'encrypted-submission-v1',
    },
    { fetchImpl },
  );
  assert.equal(created.status, 'submitted');

  // 2. Destination school posts clarification_request.
  nowMs += 1000;
  const clar = await postDeliveryThreadMessage(
    relayBase,
    recipientAuth,
    {
      threadId: 'thr_school_01',
      messageId: 'msg_0002',
      kind: 'clarification_request',
      envelope: 'encrypted-clarification-card',
    },
    { fetchImpl },
  );
  assert.equal(clar.thread.status, 'needs_clarification');

  // 3. Outsider is forbidden from reading the thread.
  nowMs += 1000;
  await assert.rejects(
    () => getDeliveryThread(relayBase, outsiderAuth, 'thr_school_01', { fetchImpl }),
    /403/,
  );

  // 4. Destination school escalates via handoff, inviting human support bucket.
  nowMs += 1000;
  const handoff = await postDeliveryThreadMessage(
    relayBase,
    recipientAuth,
    {
      threadId: 'thr_school_01',
      messageId: 'msg_0003',
      kind: 'handoff',
      inviteBucket: supportBucket,
      envelope: 'encrypted-handoff-context',
    },
    { fetchImpl },
  );
  assert.equal(handoff.thread.status, 'escalated');
  assert.ok(handoff.thread.participants.includes(supportBucket));

  // 5. Human support lists escalated queue and reads full thread messages.
  nowMs += 1000;
  const queue = await listDeliveryThreads(relayBase, supportAuth, {
    status: 'escalated',
    fetchImpl,
  });
  assert.equal(queue.length, 1);
  assert.equal(queue[0].thread_id, 'thr_school_01');

  nowMs += 1000;
  const full = await getDeliveryThread(relayBase, supportAuth, 'thr_school_01', { fetchImpl });
  assert.equal(full.items.length, 3);

  // 6. Origin school resubmits and destination school accepts.
  nowMs += 1000;
  const resub = await postDeliveryThreadMessage(
    relayBase,
    senderAuth,
    {
      threadId: 'thr_school_01',
      messageId: 'msg_0004',
      kind: 'submission',
      envelope: 'encrypted-resubmission-v2',
    },
    { fetchImpl },
  );
  assert.equal(resub.thread.status, 'resubmitted');

  nowMs += 1000;
  const accept = await postDeliveryThreadMessage(
    relayBase,
    recipientAuth,
    {
      threadId: 'thr_school_01',
      messageId: 'msg_0005',
      kind: 'acceptance',
      envelope: 'encrypted-acceptance-receipt',
    },
    { fetchImpl },
  );
  assert.equal(accept.thread.status, 'accepted');
});

test('Track B sorane-delivery-bridge sends encrypted school-record submission and decrypts clarification cards', async () => {
  const store = createMemoryDeliveryRelayStore();
  const threadStore = createMemoryDeliveryThreadStore();
  let nowMs = 1_700_000_000_000;
  const fetchImpl = createRelayFetch(store, threadStore, () => nowMs);
  const relayBase = 'https://relay.example/api/delivery/v1';

  const senderKeys = await generateSigningKeyPair();
  const senderEncKeys = await generateEncryptionKeyPair();
  const recipientKeys = await generateSigningKeyPair();
  const recipientEncKeys = await generateEncryptionKeyPair();

  const senderDid = didJwkFromPublicJwk(senderKeys.publicJwk);
  const recipientDid = didJwkFromPublicJwk(recipientKeys.publicJwk);
  const senderKeyHash = await keyHashFromDid(senderDid);
  const recipientKeyHash = await keyHashFromDid(recipientDid);

  await store.putManifest(
    senderKeyHash,
    await createSignedManifest({
      rootPrivateJwk: senderKeys.privateJwk,
      rootPublicJwk: senderKeys.publicJwk,
      seq: 1,
      encryptionKeys: [{ id: senderEncKeys.id, alg: senderEncKeys.alg, publicKeyJwk: senderEncKeys.publicJwk }],
      relays: [{ priority: 1, url: relayBase, provider: 'cloudflare' }],
    }),
  );
  await store.putManifest(
    recipientKeyHash,
    await createSignedManifest({
      rootPrivateJwk: recipientKeys.privateJwk,
      rootPublicJwk: recipientKeys.publicJwk,
      seq: 1,
      encryptionKeys: [{ id: recipientEncKeys.id, alg: recipientEncKeys.alg, publicKeyJwk: recipientEncKeys.publicJwk }],
      relays: [{ priority: 1, url: relayBase, provider: 'cloudflare' }],
    }),
  );

  const senderBridge = createDeliveryBridge({ inspectDocument: inspectDeliveryFixture, deliveryBaseUrl: relayBase, fetchImpl });
  const recipientBridge = createDeliveryBridge({ inspectDocument: inspectDeliveryFixture, deliveryBaseUrl: relayBase, fetchImpl });

  const senderAuth = { rootPrivateJwk: senderKeys.privateJwk, rootPublicJwk: senderKeys.publicJwk };
  const recipientAuth = { rootPrivateJwk: recipientKeys.privateJwk, rootPublicJwk: recipientKeys.publicJwk };

  const sent = await senderBridge.sendSchoolRecordSubmission({
    auth: senderAuth,
    recipientDidOrSubject: recipientDid,
    title: 'record-a.docx',
    fields: { name: '山田 太郎', birthDate: '2014-04-02', nextSchool: '第一中学校' },
    attachment: {
      bytes: new Uint8Array([0x50, 0x4b, 0x03, 0x04]),
      filename: 'record-a.docx',
    },
  });
  assert.equal(sent.thread.status, 'submitted');
  assert.ok(sent.blobRef?.blob_id);

  nowMs += 1000;
  await recipientBridge.postSchoolRecordThreadCard({
    auth: recipientAuth,
    threadId: sent.threadId,
    kind: 'clarification_request',
    recipientDidOrSubject: senderDid,
    payload: {
      kind: 'clarification_request',
      field_id: 'next_school',
      reason: '転出先の学校コードを確認してください',
    },
  });

  nowMs += 1000;
  const fetched = await senderBridge.fetchSchoolRecordThread({
    auth: senderAuth,
    encPrivateJwk: senderEncKeys.privateJwk,
    threadId: sent.threadId,
  });
  assert.equal(fetched.thread.status, 'needs_clarification');
  assert.equal(fetched.cards.length, 2);
  assert.equal(fetched.cards[1].kind, 'clarification_request');
  assert.equal(fetched.cards[1].payload.field_id, 'next_school');

  // Track A: e-application submission with verifiable_credentials
  nowMs += 1000;
  const eApp = await senderBridge.sendSchoolRecordSubmission({
    auth: senderAuth,
    recipientDidOrSubject: recipientDid,
    procedure: 'e-application',
    title: 'subsidy-application',
    fields: { applicant_name: '山田 太郎' },
    verifiableCredentials: ['eyJhbGciOiJFUzI1NiJ9.dummy.sig~disc~'],
  });
  assert.equal(eApp.thread.procedure, 'e-application');
  assert.equal(eApp.thread.status, 'submitted');
});

test('deliveryRelayOptionsFromEnv forwards threadStore when provided', () => {
  const threadStore = createMemoryDeliveryThreadStore();
  const options = deliveryRelayOptionsFromEnv({}, { threadStore });
  assert.equal(options.threadStore, threadStore);
});
