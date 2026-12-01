// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { createSqliteDeliveryThreadStore } from '../../deploy/container/server.mjs';
import { createFirestoreDeliveryThreadStore } from '../../deploy/firebase/firestore-delivery-store.js';
import {
  createSignedManifest,
  decryptBlobBytes,
  didJwkFromPublicJwk,
  encryptBlobBytes,
  generateEncryptionKeyPair,
  generateSigningKeyPair,
  keyHashFromDid,
  openDeliveryEnvelope,
  sealDeliveryEnvelope,
} from '../../www/spot/delivery-envelope.js';
import {
  collectInboxFromRelays,
  createDeliveryThreadOnRelays,
  deliverEnvelopeToRelays,
  downloadEncryptedBlobFromRelays,
  getDeliveryThreadFromRelays,
  listDeliveryThreadsFromRelays,
  postDeliveryThreadMessageOnRelays,
  uploadEncryptedBlobToRelays,
} from '../../www/spot/delivery-client.js';
import {
  createMemoryBlobStore,
  createMemoryDeliveryRelayStore,
  createMemoryDeliveryThreadStore,
  dispatchDeliveryRelay,
} from '../../worker/delivery-relay.js';

function createMultiRelayRouter(relaysMap) {
  return async (input, init) => {
    const req = input instanceof Request ? input : new Request(String(input), init);
    const url = new URL(req.url);
    const entry = relaysMap.get(url.origin);
    if (!entry) {
      return new Response(JSON.stringify({ error: 'unknown_relay' }), { status: 404 });
    }
    if (entry.down) {
      throw new Error(`Simulated network outage for ${url.origin}`);
    }
    const res = await dispatchDeliveryRelay(req, entry.store, {
      blobStore: entry.blobStore,
      threadStore: entry.threadStore,
      nowMs: () => entry.nowMs(),
    });
    return res ?? new Response('not found', { status: 404 });
  };
}

test('BCP multi-relay: threads and envelope/blob_ref survive primary relay outage end-to-end', async () => {
  let nowMs = Date.now();
  const relayA = {
    origin: 'https://relay-a.example.jp',
    store: createMemoryDeliveryRelayStore(),
    threadStore: createMemoryDeliveryThreadStore(),
    blobStore: createMemoryBlobStore(),
    down: false,
    nowMs: () => nowMs,
  };
  const relayB = {
    origin: 'https://relay-b.example.jp',
    store: createMemoryDeliveryRelayStore(),
    threadStore: createMemoryDeliveryThreadStore(),
    blobStore: createMemoryBlobStore(),
    down: false,
    nowMs: () => nowMs,
  };
  const fetchImpl = createMultiRelayRouter(new Map([
    [relayA.origin, relayA],
    [relayB.origin, relayB],
  ]));

  const aliceSign = await generateSigningKeyPair();
  const aliceDid = didJwkFromPublicJwk(aliceSign.publicJwk);
  const aliceBucket = await keyHashFromDid(aliceDid);
  const bobSign = await generateSigningKeyPair();
  const bobDid = didJwkFromPublicJwk(bobSign.publicJwk);
  const bobBucket = await keyHashFromDid(bobDid);
  const bobEnc = await generateEncryptionKeyPair('#enc-1');

  const relays = [
    { priority: 1, url: `${relayA.origin}/api/delivery/v1`, provider: 'cloudflare' },
    { priority: 2, url: `${relayB.origin}/api/delivery/v1`, provider: 'cloudflare' },
  ];

  const bobManifest = await createSignedManifest({
    rootPrivateJwk: bobSign.privateJwk,
    rootPublicJwk: bobSign.publicJwk,
    encryptionKeys: [{ id: bobEnc.id, alg: bobEnc.alg, publicKeyJwk: bobEnc.publicJwk }],
    relays,
    seq: 1,
    nowMs,
  });

  const aliceAuth = { rootPrivateJwk: aliceSign.privateJwk, rootPublicJwk: aliceSign.publicJwk };
  const bobAuth = { rootPrivateJwk: bobSign.privateJwk, rootPublicJwk: bobSign.publicJwk };

  // 1) Create thread via fanout to both relays
  const created = await createDeliveryThreadOnRelays(
    relays,
    aliceAuth,
    {
      threadId: 'thread-bcp-1',
      procedure: 'school_record',
      participants: [aliceBucket, bobBucket],
      messageId: 'msg-1',
      envelope: 'enc-msg-1',
    },
    { mode: 'fanout', fetchImpl },
  );
  assert.equal(created.results.filter((r) => r.ok).length, 2);

  // 2) Simulate primary relay A outage -> fallback post msg-2 succeeds on relay B
  nowMs += 1000;
  relayA.down = true;
  const posted2 = await postDeliveryThreadMessageOnRelays(
    relays,
    bobAuth,
    {
      threadId: 'thread-bcp-1',
      messageId: 'msg-2',
      kind: 'clarification_request',
      envelope: 'enc-msg-2',
    },
    { mode: 'fallback', fetchImpl },
  );
  assert.equal(posted2.results.some((r) => r.relay.includes('relay-b') && r.ok), true);

  // 3) Read thread & list threads while relay A is down
  const fetchedWhileDown = await getDeliveryThreadFromRelays(relays, aliceAuth, 'thread-bcp-1', { fetchImpl });
  assert.equal(fetchedWhileDown.errors.length, 1);
  assert.deepEqual(fetchedWhileDown.items.map((i) => i.message_id), ['msg-1', 'msg-2']);

  const listedWhileDown = await listDeliveryThreadsFromRelays(relays, aliceAuth, { fetchImpl });
  assert.equal(listedWhileDown.errors.length, 1);
  assert.equal(listedWhileDown.items[0].thread_id, 'thread-bcp-1');

  // 4) Recover relay A, post msg-3 only to relay A, then aggregate from both relays
  nowMs += 1000;
  relayA.down = false;
  await postDeliveryThreadMessageOnRelays(
    [relays[0]],
    aliceAuth,
    {
      threadId: 'thread-bcp-1',
      messageId: 'msg-3',
      kind: 'clarification_request',
      envelope: 'enc-msg-3',
    },
    { mode: 'fallback', fetchImpl },
  );
  const merged = await getDeliveryThreadFromRelays(relays, aliceAuth, 'thread-bcp-1', { fetchImpl });
  assert.equal(merged.errors.length, 0);
  assert.deepEqual(merged.items.map((i) => i.message_id), ['msg-1', 'msg-2', 'msg-3']);

  // 5) Envelope + encrypted blob_ref fanout -> primary outage -> receive & decrypt from backup relay B
  const payloadBytes = new TextEncoder().encode('BCP multi-relay encrypted payload');
  const encryptedBlob = await encryptBlobBytes(payloadBytes, {
    filename: 'bcp.jtd',
    mimeType: 'text/plain',
  });
  await uploadEncryptedBlobToRelays(relays, encryptedBlob.ref.blob_id, encryptedBlob.encryptedBytes, {
    mode: 'fanout',
    auth: aliceAuth,
    fetchImpl,
  });

  const sealed = await sealDeliveryEnvelope({
    envelopeId: 'env-bcp-1',
    senderPrivateJwk: aliceSign.privateJwk,
    senderPublicJwk: aliceSign.publicJwk,
    recipientManifest: bobManifest,
    docId: 'doc-bcp-1',
    contentType: 'text/plain',
    payload: { kind: 'jtd', filename: 'bcp.jtd', text: 'BCP Test', blob_ref: encryptedBlob.ref },
    nowMs,
  });
  const delivered = await deliverEnvelopeToRelays(bobManifest, sealed, { mode: 'fanout', fetchImpl });
  assert.equal(delivered.succeeded.length, 2);

  // Take relay A down again; Bob collects inbox and downloads blob from relay B
  relayA.down = true;
  const inbox = await collectInboxFromRelays(relays, bobSign.privateJwk, bobSign.publicJwk, { fetchImpl });
  assert.equal(inbox.items.length, 1);
  assert.equal(inbox.errors.length, 1);

  const opened = await openDeliveryEnvelope(inbox.items[0].envelope, {
    recipientDid: bobDid,
    recipientPrivateJwk: bobEnc.privateJwk,
  });
  assert.ok(opened.payload.blob_ref);
  const dlBytes = await downloadEncryptedBlobFromRelays(relays, opened.payload.blob_ref.blob_id, { fetchImpl });
  const plainBytes = await decryptBlobBytes(dlBytes, opened.payload.blob_ref);
  assert.equal(new TextDecoder().decode(plainBytes), 'BCP multi-relay encrypted payload');
});

test('container SQLite DeliveryThreadStore persists threads and messages across reopen', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'sorane-sqlite-threads-'));
  const dbPath = join(dir, 'delivery.sqlite');
  try {
    const store1 = createSqliteDeliveryThreadStore(dbPath);
    const alice = 'a'.repeat(64);
    const bob = 'b'.repeat(64);
    const carol = 'c'.repeat(64);
    const created = await store1.createThread(
      {
        thread_id: 'th-sqlite-1',
        procedure: 'school_record',
        participants: [alice, bob],
        status: 'submitted',
        created_at: 1000,
        updated_at: 1000,
      },
      {
        message_id: 'm-1',
        thread_id: 'th-sqlite-1',
        sender_bucket: alice,
        kind: 'submission',
        envelope: 'enc-1',
        created_at: 1000,
      },
    );
    assert.equal(created, 'created');
    const appRes = await store1.appendMessage({
      message: {
        message_id: 'm-2',
        thread_id: 'th-sqlite-1',
        sender_bucket: bob,
        kind: 'handoff',
        envelope: 'enc-2',
        created_at: 2000,
      },
      nextStatus: 'escalated',
      inviteBucket: carol,
    });
    assert.equal(appRes.ok, true);
    store1.close();

    const store2 = createSqliteDeliveryThreadStore(dbPath);
    const thread = await store2.getThread('th-sqlite-1');
    assert.ok(thread);
    assert.equal(thread.status, 'escalated');
    assert.deepEqual(thread.participants, [alice, bob, carol]);
    const msgs = await store2.listMessages('th-sqlite-1', 0);
    assert.deepEqual(msgs.map((m) => m.message_id), ['m-1', 'm-2']);
    const carolThreads = await store2.listThreadsForParticipant(carol, 'escalated');
    assert.equal(carolThreads.length, 1);
    store2.close();
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('firebase Firestore DeliveryThreadStore creates, appends, invites, and queries threads', async () => {
  const collections = new Map();
  const getCol = (name) => {
    if (!collections.has(name)) collections.set(name, new Map());
    return collections.get(name);
  };
  const makeQuery = (colMap, filters = [], order = null) => ({
    where(field, op, value) {
      return makeQuery(colMap, [...filters, { field, op, value }], order);
    },
    orderBy(field, direction = 'asc') {
      return makeQuery(colMap, filters, { field, direction });
    },
    async get() {
      let rows = [...colMap.values()];
      for (const f of filters) {
        rows = rows.filter((r) => {
          if (f.op === '==') return r[f.field] === f.value;
          if (f.op === '>=') return Number(r[f.field]) >= Number(f.value);
          if (f.op === 'array-contains') return Array.isArray(r[f.field]) && r[f.field].includes(f.value);
          return false;
        });
      }
      if (order) {
        rows.sort((a, b) => (
          order.direction === 'desc'
            ? Number(b[order.field]) - Number(a[order.field])
            : Number(a[order.field]) - Number(b[order.field])
        ));
      }
      return { docs: rows.map((r) => ({ data: () => ({ ...r }) })) };
    },
  });
  const mockDb = {
    collection(name) {
      const colMap = getCol(name);
      return {
        doc(id) {
          return {
            async get() {
              const data = colMap.get(id);
              return { exists: data !== undefined, data: () => (data ? { ...data } : undefined) };
            },
            async set(data, options) {
              if (options?.merge && colMap.has(id)) {
                colMap.set(id, { ...colMap.get(id), ...data });
              } else {
                colMap.set(id, { ...data });
              }
            },
            async delete() {
              colMap.delete(id);
            },
          };
        },
        where(field, op, value) {
          return makeQuery(colMap, [{ field, op, value }]);
        },
      };
    },
  };

  const threadStore = createFirestoreDeliveryThreadStore(mockDb);
  const alice = 'a'.repeat(64);
  const bob = 'b'.repeat(64);
  const carol = 'c'.repeat(64);

  const created = await threadStore.createThread(
    {
      thread_id: 'th-fs-1',
      procedure: 'school_record',
      participants: [alice, bob],
      status: 'submitted',
      created_at: 1000,
      updated_at: 1000,
    },
    {
      message_id: 'm-1',
      thread_id: 'th-fs-1',
      sender_bucket: alice,
      kind: 'submission',
      envelope: 'enc-1',
      created_at: 1000,
    },
  );
  assert.equal(created, 'created');
  assert.equal(
    await threadStore.createThread({
      thread_id: 'th-fs-1',
      procedure: 'school_record',
      participants: [alice, bob],
      status: 'submitted',
      created_at: 1000,
      updated_at: 1000,
    }),
    'duplicate',
  );

  const appended = await threadStore.appendMessage({
    message: {
      message_id: 'm-2',
      thread_id: 'th-fs-1',
      sender_bucket: bob,
      kind: 'handoff',
      envelope: 'enc-2',
      created_at: 2000,
    },
    nextStatus: 'escalated',
    inviteBucket: carol,
  });
  assert.equal(appended.ok, true);
  if (appended.ok) {
    assert.equal(appended.duplicate, false);
    assert.deepEqual(appended.thread.participants, [alice, bob, carol]);
  }

  const msgs = await threadStore.listMessages('th-fs-1', 0);
  assert.deepEqual(msgs.map((m) => m.message_id), ['m-1', 'm-2']);

  const carolThreads = await threadStore.listThreadsForParticipant(carol, 'escalated');
  assert.equal(carolThreads.length, 1);
  assert.equal(carolThreads[0].thread_id, 'th-fs-1');
});
