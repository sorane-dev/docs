// SPDX-License-Identifier: AGPL-3.0-only
// Firestore adapter for Distributed Document Delivery v2 (Public Node B on Firebase).
// Uses a minimal FirestoreLike interface so it works with firebase-admin/firestore
// and can also be unit-tested without external network calls.

import type {
  AccountBindingRecord,
  AliasBindingRecord,
  DeliveryEnvelopeInput,
  DeliveryRelayStore,
  DeliveryStoredEnvelope,
} from '../../worker/delivery-relay.js';
import type { EndpointManifest } from '../../www/spot/delivery-verify.js';

export interface FirestoreDocSnapshotLike {
  exists: boolean;
  data(): Record<string, unknown> | undefined;
}

export interface FirestoreDocRefLike {
  get(): Promise<FirestoreDocSnapshotLike>;
  set(data: Record<string, unknown>, options?: { merge?: boolean }): Promise<unknown>;
  delete(): Promise<unknown>;
}

export interface FirestoreQuerySnapshotLike {
  docs: Array<{ data(): Record<string, unknown> }>;
}

export interface FirestoreQueryLike {
  where(field: string, op: '>=' | '==', value: unknown): FirestoreQueryLike;
  orderBy(field: string, direction?: 'asc' | 'desc'): FirestoreQueryLike;
  get(): Promise<FirestoreQuerySnapshotLike>;
}

export interface FirestoreCollectionLike {
  doc(id: string): FirestoreDocRefLike;
  where(field: string, op: '>=' | '==', value: unknown): FirestoreQueryLike;
}

export interface FirestoreLike {
  collection(name: string): FirestoreCollectionLike;
}

export function createFirestoreDeliveryRelayStore(
  db: FirestoreLike,
  prefix = 'sdd_',
): DeliveryRelayStore {
  const manifestsCol = () => db.collection(`${prefix}manifests`);
  const accountsCol = () => db.collection(`${prefix}accounts`);
  const aliasesCol = () => db.collection(`${prefix}aliases`);
  const challengesCol = () => db.collection(`${prefix}challenges`);
  const envelopesCol = (bucket: string) => db.collection(`${prefix}inbox_${bucket}`);

  return {
    async putManifest(keyHash, manifest) {
      const ref = manifestsCol().doc(keyHash);
      const snap = await ref.get();
      if (snap.exists) {
        const currentSeq = Number(snap.data()?.seq ?? 0);
        if (manifest.seq <= currentSeq) {
          return 'stale_seq';
        }
      }
      await ref.set({
        seq: manifest.seq,
        manifest_json: JSON.stringify(manifest),
      });
      return 'stored';
    },

    async getManifest(keyHash) {
      const snap = await manifestsCol().doc(keyHash).get();
      if (!snap.exists) return null;
      const raw = snap.data()?.manifest_json;
      return typeof raw === 'string' ? (JSON.parse(raw) as EndpointManifest) : null;
    },

    async bindAccount(record) {
      await accountsCol().doc(encodeURIComponent(record.subject)).set({
        record_json: JSON.stringify(record),
      });
    },

    async getAccountBinding(subject) {
      const snap = await accountsCol().doc(encodeURIComponent(subject)).get();
      if (!snap.exists) return null;
      const raw = snap.data()?.record_json;
      return typeof raw === 'string' ? (JSON.parse(raw) as AccountBindingRecord) : null;
    },

    async bindAlias(record) {
      await aliasesCol().doc(encodeURIComponent(record.alias_key)).set({
        record_json: JSON.stringify(record),
      });
    },

    async getAliasBinding(aliasKey) {
      const snap = await aliasesCol().doc(encodeURIComponent(aliasKey)).get();
      if (!snap.exists) return null;
      const raw = snap.data()?.record_json;
      return typeof raw === 'string' ? (JSON.parse(raw) as AliasBindingRecord) : null;
    },

    async deleteAliasBinding(aliasKey) {
      const ref = aliasesCol().doc(encodeURIComponent(aliasKey));
      const snap = await ref.get();
      if (!snap.exists) return false;
      await ref.delete();
      return true;
    },

    async putChallenge(nonce, recipientBucket, expiresAt) {
      await challengesCol().doc(nonce).set({
        recipient_bucket: recipientBucket,
        expires_at: expiresAt,
      });
    },

    async consumeChallenge(nonce, recipientBucket, now) {
      const ref = challengesCol().doc(nonce);
      const snap = await ref.get();
      if (!snap.exists) return false;
      const data = snap.data();
      await ref.delete();
      return data?.recipient_bucket === recipientBucket && Number(data?.expires_at ?? 0) > now;
    },

    async putEnvelopes(recipientBucket, items, now) {
      const col = envelopesCol(recipientBucket);
      const accepted: string[] = [];
      const duplicates: string[] = [];
      for (const item of items) {
        const ref = col.doc(item.envelope_id);
        const snap = await ref.get();
        if (snap.exists) {
          duplicates.push(item.envelope_id);
          continue;
        }
        await ref.set({
          envelope_id: item.envelope_id,
          recipient_bucket: recipientBucket,
          envelope: item.envelope,
          received_at: now,
        });
        accepted.push(item.envelope_id);
      }
      return { accepted, duplicates };
    },

    async listInbox(recipientBucket, since) {
      const q = await envelopesCol(recipientBucket)
        .where('received_at', '>=', since)
        .orderBy('received_at', 'asc')
        .get();
      return q.docs.map((doc) => {
        const d = doc.data();
        return {
          envelope_id: String(d.envelope_id),
          recipient_bucket: String(d.recipient_bucket),
          envelope: String(d.envelope),
          received_at: Number(d.received_at),
        } satisfies DeliveryStoredEnvelope;
      });
    },

    async ackEnvelopes(recipientBucket, envelopeIds) {
      const col = envelopesCol(recipientBucket);
      let removed = 0;
      for (const id of envelopeIds) {
        const ref = col.doc(id);
        const snap = await ref.get();
        if (snap.exists) {
          await ref.delete();
          removed++;
        }
      }
      return removed;
    },
  };
}
