// SPDX-License-Identifier: AGPL-3.0-only
import { BodyTooLargeError, readJsonObject } from './request-body.js';
import {
  KEY_TENANT_RE,
  MAX_CLOCK_SKEW_SECONDS,
  SPOT_AUTH_HEADERS,
  verifySpotRequestSignature,
} from '../www/spot/relay-auth.js';
// Generic, schema-less, multi-tenant zero-knowledge relay for Spot encrypted form envelopes.
//
// Inbox reads are authenticated by a signature from the tenant's signing key
// (tenant_id = k1.<hash of the public key>, see www/spot/relay-auth.ts).
// SPOT_RELAY_READ_TOKEN is an operator override, and per-tenant read tokens
// registered before the signature scheme keep working for legacy tenants
// until SPOT_RELAY_LEGACY_TOKEN_SUNSET.

export interface SpotRelayItemInput {
  envelope_id: string;
  form_id: string;
  envelope: string;
}

export interface SpotRelayStoredItem extends SpotRelayItemInput {
  tenant_id: string;
  received_at: number;
}

export interface SpotRelayStore {
  putBatch(tenantId: string, items: SpotRelayItemInput[], now: number): Promise<{
    accepted: string[];
    duplicates: string[];
  }>;
  list(tenantId: string, since: number): Promise<SpotRelayStoredItem[]>;
  registerTenant(tenantId: string, readTokenHash: string, now: number): Promise<'created' | 'conflict'>;
  getReadTokenHash(tenantId: string): Promise<string | null>;
  /**
   * Records a signature nonce. Returns false when the nonce was already seen
   * (and has not expired), i.e. the request is a replay.
   */
  consumeNonce(tenantId: string, nonce: string, expiresAt: number, now: number): Promise<boolean>;
}

export interface SpotRelayEnv {
  /** Operator/admin override bearer token; reads any tenant's inbox. */
  SPOT_RELAY_READ_TOKEN?: string;
  /**
   * ISO-8601 date/time after which per-tenant legacy read tokens (registered
   * via POST /tenants before signature auth) are rejected. Unset = still accepted.
   */
  SPOT_RELAY_LEGACY_TOKEN_SUNSET?: string;
}

/** Nonces are remembered for twice the allowed skew so a replay can never outlive them. */
export const NONCE_TTL_MS = 2 * MAX_CLOCK_SKEW_SECONDS * 1000;

const TENANT_OR_FORM_RE = /^[a-zA-Z0-9._-]{1,64}$/;
const HEX_SHA256_RE = /^[a-f0-9]{64}$/;
const MAX_BATCH_ITEMS = 50;
const MAX_ENVELOPE_CHARS = 16_384;

const CORS_HEADERS: Record<string, string> = {
  'access-control-allow-origin': '*',
  'access-control-allow-methods': 'GET, POST, OPTIONS',
  'access-control-allow-headers': [
    'content-type',
    'authorization',
    ...Object.values(SPOT_AUTH_HEADERS),
  ].join(', '),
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

async function sha256Hex(text: string): Promise<string> {
  const bytes = new TextEncoder().encode(text);
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
  return Array.from(digest, (b) => b.toString(16).padStart(2, '0')).join('');
}

function legacyTokensAllowed(env: SpotRelayEnv, now: number): boolean {
  const sunset = env.SPOT_RELAY_LEGACY_TOKEN_SUNSET;
  if (!sunset) return true;
  const at = Date.parse(sunset);
  // A malformed value fails closed.
  return Number.isFinite(at) && now < at;
}

function timingSafeEqualHex(a: string, b: string): boolean {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++) {
    diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
  }
  return diff === 0;
}

export function createMemoryRelayStore(): SpotRelayStore {
  const byTenant = new Map<string, Map<string, SpotRelayStoredItem>>();
  const tenantHashes = new Map<string, string>();
  const nonces = new Map<string, number>();
  return {
    async putBatch(tenantId, items, now) {
      let bucket = byTenant.get(tenantId);
      if (!bucket) {
        bucket = new Map();
        byTenant.set(tenantId, bucket);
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
          tenant_id: tenantId,
          received_at: now,
        });
        accepted.push(item.envelope_id);
      }
      return { accepted, duplicates };
    },
    async list(tenantId, since) {
      const bucket = byTenant.get(tenantId);
      if (!bucket) return [];
      return Array.from(bucket.values())
        .filter((item) => item.received_at >= since)
        .sort((a, b) => a.received_at - b.received_at);
    },
    async registerTenant(tenantId, readTokenHash) {
      if (tenantHashes.has(tenantId)) return 'conflict';
      tenantHashes.set(tenantId, readTokenHash);
      return 'created';
    },
    async getReadTokenHash(tenantId) {
      return tenantHashes.get(tenantId) ?? null;
    },
    async consumeNonce(tenantId, nonce, expiresAt, now) {
      for (const [key, exp] of nonces) {
        if (exp <= now) nonces.delete(key);
      }
      const key = `${tenantId}\n${nonce}`;
      if (nonces.has(key)) return false;
      nonces.set(key, expiresAt);
      return true;
    },
  };
}

const defaultStore = createMemoryRelayStore();

export async function dispatchSpotRelay(
  request: Request,
  env: SpotRelayEnv = {},
  store: SpotRelayStore = defaultStore,
): Promise<Response | null> {
  const url = new URL(request.url);
  if (!url.pathname.startsWith('/api/relay/v1/')) {
    return null;
  }

  if (request.method === 'OPTIONS') {
    return new Response(null, { status: 204, headers: CORS_HEADERS });
  }

  if (url.pathname === '/api/relay/v1/tenants' && request.method === 'POST') {
    const body = await readJsonObject(request, 4 * 1024).catch(error => {
      if (error instanceof BodyTooLargeError) return 'too_large' as const;
      throw error;
    });
    if (body === 'too_large') return jsonResponse({ error: 'payload_too_large' }, 413);
    if (!body) return jsonResponse({ error: 'invalid_json' }, 400);

    // Registering a tenant name + read token let anyone claim an unregistered
    // tenant first. Tenants are now identified by their signing public key
    // (k1.<hash>), which needs no registration and cannot be squatted.
    return jsonResponse({
      error: 'tenant_registration_retired',
      detail: 'Use a signing key; tenant_id = k1.<base64url(SHA-256(domain || alg || public_key))>.',
    }, 410);
  }

  if (url.pathname === '/api/relay/v1/submit' && request.method === 'POST') {
    const body = await readJsonObject(request, 1024 * 1024).catch(error => {
      if (error instanceof BodyTooLargeError) return 'too_large' as const;
      throw error;
    });
    if (body === 'too_large') return jsonResponse({ error: 'payload_too_large' }, 413);
    if (!body) return jsonResponse({ error: 'invalid_json' }, 400);

    const tenantId = typeof body.tenant_id === 'string' ? body.tenant_id : '';
    if (!TENANT_OR_FORM_RE.test(tenantId)) {
      return jsonResponse({ error: 'invalid_tenant_id' }, 400);
    }

    if (!Array.isArray(body.items) || body.items.length === 0 || body.items.length > MAX_BATCH_ITEMS) {
      return jsonResponse({ error: 'invalid_items' }, 400);
    }

    const validItems: SpotRelayItemInput[] = [];
    for (const raw of body.items) {
      if (!raw || typeof raw !== 'object') return jsonResponse({ error: 'invalid_item' }, 400);
      const item = raw as Record<string, unknown>;
      const envelopeId = typeof item.envelope_id === 'string' ? item.envelope_id : '';
      const formId = typeof item.form_id === 'string' ? item.form_id : '';
      const envelope = typeof item.envelope === 'string' ? item.envelope : '';
      if (
        !HEX_SHA256_RE.test(envelopeId)
        || !TENANT_OR_FORM_RE.test(formId)
        || !envelope.startsWith('spot1:')
        || envelope.length > MAX_ENVELOPE_CHARS
      ) {
        return jsonResponse({ error: 'invalid_envelope' }, 400);
      }
      validItems.push({ envelope_id: envelopeId, form_id: formId, envelope });
    }

    const result = await store.putBatch(tenantId, validItems, Date.now());
    return jsonResponse({ ok: true, tenant_id: tenantId, ...result }, 200);
  }

  if (url.pathname === '/api/relay/v1/inbox' && request.method === 'GET') {
    const tenantId = url.searchParams.get('tenant_id') ?? '';
    if (!TENANT_OR_FORM_RE.test(tenantId)) {
      return jsonResponse({ error: 'invalid_tenant_id' }, 400);
    }

    const auth = request.headers.get('authorization') ?? '';
    const bearer = auth.startsWith('Bearer ') ? auth.slice(7) : '';
    const now = Date.now();

    let authorized = false;
    if (request.headers.has(SPOT_AUTH_HEADERS.signature)) {
      // Signature auth: only possible for key-derived tenants.
      if (!KEY_TENANT_RE.test(tenantId)) {
        return jsonResponse({ error: 'unauthorized', reason: 'tenant_not_key_derived' }, 401);
      }
      const check = await verifySpotRequestSignature(
        request.headers,
        tenantId,
        request.method,
        url.pathname + url.search,
        null,
        now,
      );
      if (!check.ok) {
        return jsonResponse({ error: 'unauthorized', reason: check.error }, 401);
      }
      if (!(await store.consumeNonce(tenantId, check.nonce!, now + NONCE_TTL_MS, now))) {
        return jsonResponse({ error: 'unauthorized', reason: 'replayed_nonce' }, 401);
      }
      authorized = true;
    } else if (bearer) {
      const suppliedHash = await sha256Hex(bearer);
      if (env.SPOT_RELAY_READ_TOKEN) {
        const adminHash = await sha256Hex(env.SPOT_RELAY_READ_TOKEN);
        if (timingSafeEqualHex(suppliedHash, adminHash)) authorized = true;
      }
      if (!authorized && !KEY_TENANT_RE.test(tenantId) && legacyTokensAllowed(env, now)) {
        // Legacy per-tenant read token registered before signature auth.
        const tenantHash = await store.getReadTokenHash(tenantId);
        if (tenantHash && timingSafeEqualHex(suppliedHash, tenantHash)) authorized = true;
      }
    }
    if (!authorized) {
      return jsonResponse({ error: 'unauthorized' }, 401);
    }

    const sinceParam = Number(url.searchParams.get('since') ?? '0');
    const since = Number.isFinite(sinceParam) && sinceParam > 0 ? sinceParam : 0;
    const items = await store.list(tenantId, since);
    return jsonResponse({ ok: true, tenant_id: tenantId, items }, 200);
  }

  return jsonResponse({ error: 'not_found' }, 404);
}
