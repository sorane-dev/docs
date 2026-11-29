// SPDX-License-Identifier: AGPL-3.0-only
// Disaster-resilient multi-node client for Distributed Document Delivery v2.
// Supports fallback / parallel fan-out submission and idempotent multi-relay inbox aggregation.

import { base64UrlEncode } from './cose-envelope.js';
import {
  didJwkFromPublicJwk,
  keyHashFromDid,
  signCoseSign1,
  type EndpointManifest,
  type P256Jwk,
  type RelayEndpoint,
  type SealedDeliveryEnvelope,
} from './delivery-envelope.js';

export type FetchLike = (input: string, init?: RequestInit) => Promise<Response>;

export interface RelayDeliveryAttempt {
  url: string;
  provider: RelayEndpoint['provider'];
  ok: boolean;
  status?: number;
  error?: string;
}

export interface MultiRelaySubmitResult {
  envelopeId: string;
  succeeded: RelayDeliveryAttempt[];
  failed: RelayDeliveryAttempt[];
}

export interface CollectedInboxItem {
  envelope_id: string;
  envelope: string;
  received_at: number;
  sources: string[];
}

function normalizeRelayBase(url: string): string {
  return url.replace(/\/+$/g, '');
}

export async function deliverEnvelopeToRelays(
  manifest: EndpointManifest,
  sealed: SealedDeliveryEnvelope,
  options: {
    mode?: 'fallback' | 'fanout';
    fetchImpl?: FetchLike;
  } = {},
): Promise<MultiRelaySubmitResult> {
  const mode = options.mode ?? 'fallback';
  const fetchImpl = options.fetchImpl ?? fetch;
  const bucket = await keyHashFromDid(manifest.subject_did);
  const relays = [...manifest.relays]
    .filter((r) => r.provider !== 'github-drop' && r.provider !== 'gitlab-drop')
    .sort((a, b) => a.priority - b.priority);

  const submitOne = async (relay: RelayEndpoint): Promise<RelayDeliveryAttempt> => {
    const endpoint = `${normalizeRelayBase(relay.url)}/submit`;
    try {
      const res = await fetchImpl(endpoint, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({
          recipient_bucket: bucket,
          items: [{ envelope_id: sealed.envelopeId, envelope: sealed.envelope }],
        }),
      });
      if (!res.ok) {
        return { url: relay.url, provider: relay.provider, ok: false, status: res.status };
      }
      return { url: relay.url, provider: relay.provider, ok: true, status: res.status };
    } catch (err) {
      return {
        url: relay.url,
        provider: relay.provider,
        ok: false,
        error: err instanceof Error ? err.message : String(err),
      };
    }
  };

  const succeeded: RelayDeliveryAttempt[] = [];
  const failed: RelayDeliveryAttempt[] = [];

  if (mode === 'fanout') {
    const results = await Promise.all(relays.map((r) => submitOne(r)));
    for (const r of results) {
      if (r.ok) succeeded.push(r);
      else failed.push(r);
    }
  } else {
    for (const relay of relays) {
      const res = await submitOne(relay);
      if (res.ok) {
        succeeded.push(res);
        break;
      }
      failed.push(res);
    }
  }

  if (succeeded.length === 0) {
    throw new Error(`All relay deliveries failed (${failed.length} attempted)`);
  }

  return {
    envelopeId: sealed.envelopeId,
    succeeded,
    failed,
  };
}

export async function buildChallengeHeaders(
  rootPrivateJwk: P256Jwk,
  rootPublicJwk: P256Jwk,
  relayBaseUrl: string,
  fetchImpl: FetchLike = fetch,
): Promise<Record<string, string>> {
  const did = didJwkFromPublicJwk(rootPublicJwk);
  const bucket = await keyHashFromDid(did);
  const base = normalizeRelayBase(relayBaseUrl);
  const chRes = await fetchImpl(`${base}/challenge?recipient_bucket=${bucket}`);
  if (!chRes.ok) {
    throw new Error(`Challenge request failed: ${chRes.status}`);
  }
  const chJson = (await chRes.json()) as { nonce: string };
  const payload = new TextEncoder().encode(`${chJson.nonce}:${bucket}`);
  const sigBytes = await signCoseSign1(payload, rootPrivateJwk, { kid: `${did}#root` });
  return {
    'x-delivery-did': did,
    'x-delivery-nonce': chJson.nonce,
    'x-delivery-sig': base64UrlEncode(sigBytes),
  };
}

export async function collectInboxFromRelays(
  relays: RelayEndpoint[],
  rootPrivateJwk: P256Jwk,
  rootPublicJwk: P256Jwk,
  options: { since?: number; fetchImpl?: FetchLike } = {},
): Promise<{
  items: CollectedInboxItem[];
  errors: Array<{ url: string; error: string }>;
}> {
  const fetchImpl = options.fetchImpl ?? fetch;
  const since = options.since ?? 0;
  const deduped = new Map<string, CollectedInboxItem>();
  const errors: Array<{ url: string; error: string }> = [];

  for (const relay of relays) {
    if (relay.provider === 'github-drop' || relay.provider === 'gitlab-drop') continue;
    const base = normalizeRelayBase(relay.url);
    try {
      const headers = await buildChallengeHeaders(rootPrivateJwk, rootPublicJwk, base, fetchImpl);
      const res = await fetchImpl(`${base}/inbox?since=${since}`, { headers });
      if (!res.ok) {
        errors.push({ url: relay.url, error: `HTTP ${res.status}` });
        continue;
      }
      const data = (await res.json()) as {
        items: Array<{ envelope_id: string; envelope: string; received_at: number }>;
      };
      for (const item of data.items) {
        const existing = deduped.get(item.envelope_id);
        if (existing) {
          existing.sources.push(relay.url);
        } else {
          deduped.set(item.envelope_id, {
            envelope_id: item.envelope_id,
            envelope: item.envelope,
            received_at: item.received_at,
            sources: [relay.url],
          });
        }
      }
    } catch (err) {
      errors.push({ url: relay.url, error: err instanceof Error ? err.message : String(err) });
    }
  }

  return {
    items: Array.from(deduped.values()).sort((a, b) => a.received_at - b.received_at),
    errors,
  };
}
