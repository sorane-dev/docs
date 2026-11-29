// SPDX-License-Identifier: AGPL-3.0-only
// Portable, zero-knowledge Distributed Document Delivery v2 relay core.
// Uses only Web Standard APIs (Request/Response/crypto.subtle) so it runs identically
// on Cloudflare Workers, Firebase Cloud Functions, or Government Cloud containers.

import {
  base64UrlDecodeBytes,
  keyHashFromDid,
  publicJwkFromDidJwk,
  sha256HexBytes,
  verifyCoseSign1,
  verifySignedManifest,
  type EndpointManifest,
} from '../www/spot/delivery-verify.js';
import {
  fetchGitAccountProfile,
  type FetchLike,
  type GitProviderKind,
} from './git-provider.js';
import {
  verifyOidcIdToken,
  type OidcJwks,
  type OidcProviderKind,
} from './oidc-provider.js';
import { BodyTooLargeError, readBody, readJsonObject } from './request-body.js';

export interface DeliveryEnvelopeInput {
  envelope_id: string;
  envelope: string;
}

export interface DeliveryStoredEnvelope extends DeliveryEnvelopeInput {
  recipient_bucket: string;
  received_at: number;
}

export interface AccountBindingRecord {
  subject: string;
  provider: GitProviderKind | OidcProviderKind;
  host: string;
  username: string;
  display_name: string;
  org_domain?: string;
  did: string;
  key_hash: string;
  updated_at: number;
}

export interface DeliveryRelayStore {
  putManifest(keyHash: string, manifest: EndpointManifest): Promise<'stored' | 'stale_seq'>;
  getManifest(keyHash: string): Promise<EndpointManifest | null>;
  bindAccount(record: AccountBindingRecord): Promise<void>;
  getAccountBinding(subject: string): Promise<AccountBindingRecord | null>;
  putChallenge(nonce: string, recipientBucket: string, expiresAt: number): Promise<void>;
  consumeChallenge(nonce: string, recipientBucket: string, now: number): Promise<boolean>;
  putEnvelopes(
    recipientBucket: string,
    items: DeliveryEnvelopeInput[],
    now: number,
  ): Promise<{ accepted: string[]; duplicates: string[] }>;
  listInbox(recipientBucket: string, since: number): Promise<DeliveryStoredEnvelope[]>;
  ackEnvelopes(recipientBucket: string, envelopeIds: string[]): Promise<number>;
}

export interface DeliveryBlobStore {
  put(blobId: string, bytes: Uint8Array): Promise<'stored' | 'duplicate'>;
  get(blobId: string): Promise<Uint8Array | null>;
  delete(blobId: string): Promise<boolean>;
}

const HEX_SHA256_RE = /^[a-f0-9]{64}$/;
const MAX_BATCH_ITEMS = 50;
const MAX_ENVELOPE_CHARS = 128 * 1024;
const MAX_BLOB_BYTES = 25 * 1024 * 1024;
const CHALLENGE_TTL_MS = 5 * 60 * 1000;

const CORS_HEADERS: Record<string, string> = {
  'access-control-allow-origin': '*',
  'access-control-allow-methods': 'GET, POST, PUT, DELETE, OPTIONS',
  'access-control-allow-headers': 'content-type, authorization, x-delivery-did, x-delivery-nonce, x-delivery-sig',
  'cache-control': 'no-store',
};

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      'content-type': 'application/json; charset=utf-8',
      ...CORS_HEADERS,
    },
  });
}

function randomNonceHex(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
}

export function createMemoryDeliveryRelayStore(): DeliveryRelayStore {
  const manifests = new Map<string, EndpointManifest>();
  const accounts = new Map<string, AccountBindingRecord>();
  const challenges = new Map<string, { bucket: string; expiresAt: number }>();
  const inboxes = new Map<string, Map<string, DeliveryStoredEnvelope>>();

  return {
    async putManifest(keyHash, manifest) {
      const existing = manifests.get(keyHash);
      if (existing && manifest.seq <= existing.seq) {
        return 'stale_seq';
      }
      manifests.set(keyHash, manifest);
      return 'stored';
    },
    async getManifest(keyHash) {
      return manifests.get(keyHash) ?? null;
    },
    async bindAccount(record) {
      accounts.set(record.subject, record);
    },
    async getAccountBinding(subject) {
      return accounts.get(subject) ?? null;
    },
    async putChallenge(nonce, recipientBucket, expiresAt) {
      challenges.set(nonce, { bucket: recipientBucket, expiresAt });
    },
    async consumeChallenge(nonce, recipientBucket, now) {
      const entry = challenges.get(nonce);
      if (!entry) return false;
      challenges.delete(nonce);
      return entry.bucket === recipientBucket && entry.expiresAt > now;
    },
    async putEnvelopes(recipientBucket, items, now) {
      let bucket = inboxes.get(recipientBucket);
      if (!bucket) {
        bucket = new Map();
        inboxes.set(recipientBucket, bucket);
      }
      const accepted: string[] = [];
      const duplicates: string[] = [];
      for (const item of items) {
        if (bucket.has(item.envelope_id)) {
          duplicates.push(item.envelope_id);
          continue;
        }
        bucket.set(item.envelope_id, {
          ...item,
          recipient_bucket: recipientBucket,
          received_at: now,
        });
        accepted.push(item.envelope_id);
      }
      return { accepted, duplicates };
    },
    async listInbox(recipientBucket, since) {
      const bucket = inboxes.get(recipientBucket);
      if (!bucket) return [];
      return Array.from(bucket.values())
        .filter((item) => item.received_at >= since)
        .sort((a, b) => a.received_at - b.received_at);
    },
    async ackEnvelopes(recipientBucket, envelopeIds) {
      const bucket = inboxes.get(recipientBucket);
      if (!bucket) return 0;
      let removed = 0;
      for (const id of envelopeIds) {
        if (bucket.delete(id)) removed++;
      }
      return removed;
    },
  };
}

async function verifyKeyChallenge(
  request: Request,
  store: DeliveryRelayStore,
  nowMs: number,
): Promise<{ ok: true; did: string; bucket: string } | { ok: false; response: Response }> {
  const did = request.headers.get('x-delivery-did') ?? '';
  const nonce = request.headers.get('x-delivery-nonce') ?? '';
  const sigB64 = request.headers.get('x-delivery-sig') ?? '';
  if (!did || !nonce || !sigB64) {
    return { ok: false, response: jsonResponse({ error: 'missing_challenge_headers' }, 401) };
  }

  let bucket: string;
  let pubJwk;
  try {
    pubJwk = publicJwkFromDidJwk(did);
    bucket = await keyHashFromDid(did);
  } catch {
    return { ok: false, response: jsonResponse({ error: 'invalid_did' }, 400) };
  }

  const validNonce = await store.consumeChallenge(nonce, bucket, nowMs);
  if (!validNonce) {
    return { ok: false, response: jsonResponse({ error: 'invalid_or_expired_nonce' }, 401) };
  }

  try {
    const verified = await verifyCoseSign1(base64UrlDecodeBytes(sigB64), pubJwk);
    const signedText = new TextDecoder().decode(verified.payload);
    if (signedText !== `${nonce}:${bucket}`) {
      return { ok: false, response: jsonResponse({ error: 'challenge_payload_mismatch' }, 401) };
    }
  } catch {
    return { ok: false, response: jsonResponse({ error: 'invalid_challenge_signature' }, 401) };
  }

  return { ok: true, did, bucket };
}

const defaultStore = createMemoryDeliveryRelayStore();

export function createMemoryBlobStore(): DeliveryBlobStore {
  const blobs = new Map<string, Uint8Array>();
  return {
    async put(blobId, bytes) {
      if (blobs.has(blobId)) return 'duplicate';
      blobs.set(blobId, bytes);
      return 'stored';
    },
    async get(blobId) {
      return blobs.get(blobId) ?? null;
    },
    async delete(blobId) {
      return blobs.delete(blobId);
    },
  };
}

const defaultBlobStore = createMemoryBlobStore();

export async function dispatchDeliveryRelay(
  request: Request,
  store: DeliveryRelayStore = defaultStore,
  options: { fetchImpl?: FetchLike; nowMs?: () => number; blobStore?: DeliveryBlobStore; oidcJwks?: OidcJwks } = {},
): Promise<Response | null> {
  const url = new URL(request.url);
  if (!url.pathname.startsWith('/api/delivery/v1/')) {
    return null;
  }

  if (request.method === 'OPTIONS') {
    return new Response(null, { status: 204, headers: CORS_HEADERS });
  }

  const blobStore = options.blobStore ?? defaultBlobStore;
  const nowMs = options.nowMs ? options.nowMs() : Date.now();
  const nowSec = Math.floor(nowMs / 1000);

  const blobMatch = url.pathname.match(/^\/api\/delivery\/v1\/blobs\/([a-f0-9]{64})$/);
  if (blobMatch) {
    const blobId = blobMatch[1];
    if (request.method === 'PUT') {
      const rawBuf = await readBody(request, MAX_BLOB_BYTES).catch((err) => {
        if (err instanceof BodyTooLargeError) return 'too_large' as const;
        throw err;
      });
      if (rawBuf === 'too_large') return jsonResponse({ error: 'payload_too_large' }, 413);
      if (rawBuf.byteLength === 0) return jsonResponse({ error: 'empty_blob' }, 400);
      const bytes = new Uint8Array(rawBuf);
      const actualHash = await sha256HexBytes(bytes);
      if (actualHash !== blobId) {
        return jsonResponse({ error: 'blob_hash_mismatch' }, 400);
      }
      const outcome = await blobStore.put(blobId, bytes);
      return jsonResponse({ ok: true, blob_id: blobId, status: outcome }, outcome === 'stored' ? 201 : 200);
    }
    if (request.method === 'GET') {
      const bytes = await blobStore.get(blobId);
      if (!bytes) return jsonResponse({ error: 'blob_not_found' }, 404);
      const copy = new Uint8Array(bytes.byteLength);
      copy.set(bytes);
      return new Response(copy.buffer, {
        status: 200,
        headers: {
          'content-type': 'application/octet-stream',
          'etag': `"${blobId}"`,
          ...CORS_HEADERS,
        },
      });
    }
    if (request.method === 'DELETE') {
      const auth = await verifyKeyChallenge(request, store, nowMs);
      if (!auth.ok) return auth.response;
      const deleted = await blobStore.delete(blobId);
      return jsonResponse({ ok: true, deleted }, 200);
    }
  }

  if (url.pathname === '/api/delivery/v1/challenge' && request.method === 'GET') {
    const bucket = (url.searchParams.get('recipient_bucket') ?? '').toLowerCase();
    if (!HEX_SHA256_RE.test(bucket)) {
      return jsonResponse({ error: 'invalid_recipient_bucket' }, 400);
    }
    const nonce = randomNonceHex();
    await store.putChallenge(nonce, bucket, nowMs + CHALLENGE_TTL_MS);
    return jsonResponse({ nonce, recipient_bucket: bucket, expires_in_ms: CHALLENGE_TTL_MS }, 200);
  }

  const manifestMatch = url.pathname.match(/^\/api\/delivery\/v1\/manifests\/([a-f0-9]{64})$/);
  if (manifestMatch) {
    const keyHash = manifestMatch[1];
    if (request.method === 'GET') {
      const manifest = await store.getManifest(keyHash);
      if (!manifest) return jsonResponse({ error: 'manifest_not_found' }, 404);
      return jsonResponse(manifest, 200);
    }
    if (request.method === 'PUT') {
      const body = await readJsonObject(request, 64 * 1024).catch((err) => {
        if (err instanceof BodyTooLargeError) return 'too_large' as const;
        throw err;
      });
      if (body === 'too_large') return jsonResponse({ error: 'payload_too_large' }, 413);
      if (!body) return jsonResponse({ error: 'invalid_json' }, 400);

      const manifest = body as unknown as EndpointManifest;
      try {
        await verifySignedManifest(manifest, nowSec);
        const computedHash = await keyHashFromDid(manifest.subject_did);
        if (computedHash !== keyHash) {
          return jsonResponse({ error: 'key_hash_mismatch' }, 400);
        }
      } catch (err) {
        return jsonResponse(
          { error: 'invalid_manifest', detail: err instanceof Error ? err.message : String(err) },
          400,
        );
      }

      const outcome = await store.putManifest(keyHash, manifest);
      if (outcome === 'stale_seq') {
        return jsonResponse({ error: 'stale_manifest_seq' }, 409);
      }
      return jsonResponse({ ok: true, key_hash: keyHash, seq: manifest.seq }, 200);
    }
  }

  if (url.pathname === '/api/delivery/v1/accounts/bind' && request.method === 'POST') {
    const body = await readJsonObject(request, 64 * 1024).catch((err) => {
      if (err instanceof BodyTooLargeError) return 'too_large' as const;
      throw err;
    });
    if (body === 'too_large') return jsonResponse({ error: 'payload_too_large' }, 413);
    if (!body) return jsonResponse({ error: 'invalid_json' }, 400);

    const provider = body.provider === 'github' || body.provider === 'gitlab' ? body.provider : null;
    const host = typeof body.host === 'string' ? body.host : undefined;
    const accessToken = typeof body.access_token === 'string' ? body.access_token : '';
    const manifest = body.manifest as EndpointManifest | undefined;
    if (!provider || !accessToken || !manifest) {
      return jsonResponse({ error: 'invalid_bind_request' }, 400);
    }

    let keyHash: string;
    try {
      await verifySignedManifest(manifest, nowSec);
      keyHash = await keyHashFromDid(manifest.subject_did);
    } catch (err) {
      return jsonResponse(
        { error: 'invalid_manifest', detail: err instanceof Error ? err.message : String(err) },
        400,
      );
    }

    let profile;
    try {
      profile = await fetchGitAccountProfile(provider, accessToken, host, options.fetchImpl);
    } catch (err) {
      return jsonResponse(
        { error: 'provider_auth_failed', detail: err instanceof Error ? err.message : String(err) },
        401,
      );
    }

    await store.putManifest(keyHash, manifest);
    const record: AccountBindingRecord = {
      subject: profile.subject,
      provider: profile.provider,
      host: profile.host,
      username: profile.username,
      display_name: profile.displayName,
      did: manifest.subject_did,
      key_hash: keyHash,
      updated_at: nowMs,
    };
    await store.bindAccount(record);
    return jsonResponse({ ok: true, binding: record }, 200);
  }

  if (url.pathname === '/api/delivery/v1/accounts/bind-oidc' && request.method === 'POST') {
    const body = await readJsonObject(request, 64 * 1024).catch((err) => {
      if (err instanceof BodyTooLargeError) return 'too_large' as const;
      throw err;
    });
    if (body === 'too_large') return jsonResponse({ error: 'payload_too_large' }, 413);
    if (!body) return jsonResponse({ error: 'invalid_json' }, 400);

    const provider = (
      body.provider === 'google'
      || body.provider === 'gbizid'
      || body.provider === 'digital-auth'
      || body.provider === 'oidc'
    ) ? body.provider : null;
    const idToken = typeof body.id_token === 'string' ? body.id_token : '';
    const expectedAudience = typeof body.expected_audience === 'string' ? body.expected_audience : '';
    const expectedNonce = typeof body.expected_nonce === 'string' ? body.expected_nonce : undefined;
    const jwksUri = typeof body.jwks_uri === 'string' ? body.jwks_uri : undefined;
    const acceptedIssuers = Array.isArray(body.accepted_issuers)
      ? body.accepted_issuers.filter((i): i is string => typeof i === 'string')
      : undefined;
    const manifest = body.manifest as EndpointManifest | undefined;

    if (!provider || !idToken || !expectedAudience || !manifest) {
      return jsonResponse({ error: 'invalid_oidc_bind_request' }, 400);
    }

    let keyHash: string;
    try {
      await verifySignedManifest(manifest, nowSec);
      keyHash = await keyHashFromDid(manifest.subject_did);
    } catch (err) {
      return jsonResponse(
        { error: 'invalid_manifest', detail: err instanceof Error ? err.message : String(err) },
        400,
      );
    }

    let identity;
    try {
      identity = await verifyOidcIdToken(idToken, {
        provider,
        expectedAudience,
        expectedNonce,
        acceptedIssuers,
        jwksUri,
        jwks: options.oidcJwks,
        fetchImpl: options.fetchImpl,
        nowSec,
      });
    } catch (err) {
      return jsonResponse(
        { error: 'oidc_auth_failed', detail: err instanceof Error ? err.message : String(err) },
        401,
      );
    }

    await store.putManifest(keyHash, manifest);
    const record: AccountBindingRecord = {
      subject: identity.subject,
      provider: identity.provider,
      host: identity.orgDomain ?? identity.issuer,
      username: identity.username,
      display_name: identity.displayName,
      org_domain: identity.orgDomain,
      did: manifest.subject_did,
      key_hash: keyHash,
      updated_at: nowMs,
    };
    await store.bindAccount(record);
    return jsonResponse({ ok: true, binding: record }, 200);
  }

  if (url.pathname === '/api/delivery/v1/accounts' && request.method === 'GET') {
    const subject = url.searchParams.get('subject') ?? '';
    if (!subject) return jsonResponse({ error: 'missing_subject' }, 400);
    const binding = await store.getAccountBinding(subject);
    if (!binding) return jsonResponse({ error: 'account_not_found' }, 404);
    const manifest = await store.getManifest(binding.key_hash);
    return jsonResponse({ binding, manifest }, 200);
  }

  if (url.pathname === '/api/delivery/v1/submit' && request.method === 'POST') {
    const body = await readJsonObject(request, 2 * 1024 * 1024).catch((err) => {
      if (err instanceof BodyTooLargeError) return 'too_large' as const;
      throw err;
    });
    if (body === 'too_large') return jsonResponse({ error: 'payload_too_large' }, 413);
    if (!body) return jsonResponse({ error: 'invalid_json' }, 400);

    const recipientBucket = typeof body.recipient_bucket === 'string' ? body.recipient_bucket.toLowerCase() : '';
    if (!HEX_SHA256_RE.test(recipientBucket)) {
      return jsonResponse({ error: 'invalid_recipient_bucket' }, 400);
    }
    if (!Array.isArray(body.items) || body.items.length === 0 || body.items.length > MAX_BATCH_ITEMS) {
      return jsonResponse({ error: 'invalid_items' }, 400);
    }

    const validItems: DeliveryEnvelopeInput[] = [];
    for (const raw of body.items) {
      if (!raw || typeof raw !== 'object') return jsonResponse({ error: 'invalid_item' }, 400);
      const item = raw as Record<string, unknown>;
      const envelopeId = typeof item.envelope_id === 'string' ? item.envelope_id.toLowerCase() : '';
      const envelope = typeof item.envelope === 'string' ? item.envelope : '';
      if (
        !HEX_SHA256_RE.test(envelopeId)
        || (!envelope.startsWith('sdd1:') && !envelope.startsWith('spot1:'))
        || envelope.length > MAX_ENVELOPE_CHARS
      ) {
        return jsonResponse({ error: 'invalid_envelope' }, 400);
      }
      validItems.push({ envelope_id: envelopeId, envelope });
    }

    const result = await store.putEnvelopes(recipientBucket, validItems, nowMs);
    return jsonResponse({ ok: true, recipient_bucket: recipientBucket, ...result }, 200);
  }

  if (url.pathname === '/api/delivery/v1/inbox' && request.method === 'GET') {
    const auth = await verifyKeyChallenge(request, store, nowMs);
    if (!auth.ok) return auth.response;
    const sinceParam = Number(url.searchParams.get('since') ?? '0');
    const since = Number.isFinite(sinceParam) && sinceParam >= 0 ? sinceParam : 0;
    const items = await store.listInbox(auth.bucket, since);
    return jsonResponse({ recipient_did: auth.did, recipient_bucket: auth.bucket, items }, 200);
  }

  if (url.pathname === '/api/delivery/v1/inbox/ack' && request.method === 'POST') {
    const auth = await verifyKeyChallenge(request, store, nowMs);
    if (!auth.ok) return auth.response;
    const body = await readJsonObject(request, 64 * 1024).catch((err) => {
      if (err instanceof BodyTooLargeError) return 'too_large' as const;
      throw err;
    });
    if (body === 'too_large') return jsonResponse({ error: 'payload_too_large' }, 413);
    if (!body || !Array.isArray(body.envelope_ids)) {
      return jsonResponse({ error: 'invalid_envelope_ids' }, 400);
    }
    const ids = body.envelope_ids.filter((id): id is string => typeof id === 'string' && HEX_SHA256_RE.test(id));
    const removed = await store.ackEnvelopes(auth.bucket, ids);
    return jsonResponse({ ok: true, removed }, 200);
  }

  return jsonResponse({ error: 'not_found' }, 404);
}
