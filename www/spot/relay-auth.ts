// SPDX-License-Identifier: AGPL-3.0-only
// Asymmetric (signature) authentication for the Spot relay inbox.
//
// Shared by the browser client (www/spot/app.ts) and the Worker
// (worker/spot-relay.ts) so both sides build byte-identical canonical strings
// and tenant IDs. Uses only WebCrypto + TextEncoder + btoa/atob, which are
// available in browsers, Cloudflare Workers and Node.js.
//
// Crypto agility: every request names its algorithm in `x-spot-alg`, and the
// tenant ID commits to that algorithm. New algorithms (ML-DSA, or a hybrid
// Ed25519+ML-DSA composite) are added by registering a verifier in
// SPOT_SIGNATURE_ALGORITHMS; the wire format does not change.

export type SpotSignatureAlg = 'Ed25519' | 'ES256';

export interface SpotSignatureAlgorithm {
  /** Expected raw public key length in bytes. */
  publicKeyLength: number;
  /** Verifies `signature` over `message` with a raw public key. */
  verify(publicKey: Uint8Array, signature: Uint8Array, message: Uint8Array): Promise<boolean>;
}

export interface SpotSigningKey {
  alg: SpotSignatureAlg;
  /** Private JWK (`kty: OKP` for Ed25519, `kty: EC` for ES256). */
  private_jwk: JsonWebKey;
  /** base64url raw public key (Ed25519: 32 bytes, ES256: 65-byte uncompressed point). */
  public_key: string;
}

export const SPOT_AUTH_HEADERS = {
  alg: 'x-spot-alg',
  key: 'x-spot-key',
  timestamp: 'x-spot-timestamp',
  nonce: 'x-spot-nonce',
  signature: 'x-spot-signature',
} as const;

/** Prefix of tenant IDs that are derived from a signing public key. */
export const KEY_TENANT_PREFIX = 'k1.';
export const KEY_TENANT_RE = /^k1\.[A-Za-z0-9_-]{43}$/;
export const NONCE_RE = /^[A-Za-z0-9_-]{16,64}$/;
/** Allowed clock skew between client and relay, in seconds. */
export const MAX_CLOCK_SKEW_SECONDS = 300;

const TENANT_DOMAIN = 'sorane.spot.tenant.v1';
const SIGNATURE_DOMAIN = 'sorane.spot.relay.sig.v1';

function toArrayBuffer(bytes: Uint8Array): ArrayBuffer {
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  return copy.buffer;
}

export function b64u(bytes: Uint8Array): string {
  let binary = '';
  for (let i = 0; i < bytes.length; i++) binary += String.fromCharCode(bytes[i]);
  return btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/g, '');
}

/** Strict base64url decoder; returns null on malformed input. */
export function b64uDecode(text: string): Uint8Array | null {
  if (!/^[A-Za-z0-9_-]*$/.test(text) || text.length % 4 === 1) return null;
  try {
    const padded = text.replace(/-/g, '+').replace(/_/g, '/') + '==='.slice((text.length + 3) % 4);
    const binary = atob(padded);
    const out = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i++) out[i] = binary.charCodeAt(i);
    return out;
  } catch {
    return null;
  }
}

async function sha256(bytes: Uint8Array): Promise<Uint8Array> {
  return new Uint8Array(await crypto.subtle.digest('SHA-256', toArrayBuffer(bytes)));
}

export const SPOT_SIGNATURE_ALGORITHMS: Record<string, SpotSignatureAlgorithm> = {
  Ed25519: {
    publicKeyLength: 32,
    async verify(publicKey, signature, message) {
      if (signature.length !== 64) return false;
      const key = await crypto.subtle.importKey('raw', toArrayBuffer(publicKey), { name: 'Ed25519' }, false, ['verify']);
      return crypto.subtle.verify({ name: 'Ed25519' }, key, toArrayBuffer(signature), toArrayBuffer(message));
    },
  },
  ES256: {
    publicKeyLength: 65,
    async verify(publicKey, signature, message) {
      // IEEE P1363 (r || s), which is what WebCrypto produces.
      if (signature.length !== 64 || publicKey[0] !== 0x04) return false;
      const key = await crypto.subtle.importKey(
        'raw',
        toArrayBuffer(publicKey),
        { name: 'ECDSA', namedCurve: 'P-256' },
        false,
        ['verify'],
      );
      return crypto.subtle.verify(
        { name: 'ECDSA', hash: 'SHA-256' },
        key,
        toArrayBuffer(signature),
        toArrayBuffer(message),
      );
    },
  },
  // Future: 'ML-DSA-65' and 'Ed25519+ML-DSA-65' (composite: both signatures
  // must verify) can be registered here without changing the wire format.
};

export function isSupportedSpotAlg(alg: string): alg is SpotSignatureAlg {
  return Object.prototype.hasOwnProperty.call(SPOT_SIGNATURE_ALGORITHMS, alg);
}

/**
 * tenant_id = "k1." + base64url(SHA-256("sorane.spot.tenant.v1" 0x00 alg 0x00 raw_public_key)).
 * Binding the algorithm prevents cross-algorithm key confusion and makes
 * squatting impossible: only the holder of the private key can read the inbox.
 */
export async function deriveSpotTenantId(alg: string, publicKey: Uint8Array): Promise<string> {
  const enc = new TextEncoder();
  const prefix = enc.encode(`${TENANT_DOMAIN}\u0000${alg}\u0000`);
  const material = new Uint8Array(prefix.length + publicKey.length);
  material.set(prefix, 0);
  material.set(publicKey, prefix.length);
  return KEY_TENANT_PREFIX + b64u(await sha256(material));
}

export interface SpotCanonicalRequest {
  alg: string;
  tenantId: string;
  method: string;
  /** Path plus query exactly as sent, e.g. `/api/relay/v1/inbox?tenant_id=...&since=0`. */
  pathAndQuery: string;
  timestamp: string;
  nonce: string;
  /** Raw request body, if any. Empty/absent bodies hash to the empty string field. */
  body?: Uint8Array | null;
}

export async function buildSpotCanonicalString(req: SpotCanonicalRequest): Promise<string> {
  const bodyHash = req.body && req.body.length > 0 ? b64u(await sha256(req.body)) : '';
  return [
    SIGNATURE_DOMAIN,
    req.alg,
    req.tenantId,
    req.method.toUpperCase(),
    req.pathAndQuery,
    req.timestamp,
    req.nonce,
    bodyHash,
  ].join('\n');
}

// Plain object types so this file type-checks under both DOM and Workers libs.
function signParams(alg: SpotSignatureAlg): {
  importAlg: { name: string; namedCurve?: string };
  signAlg: { name: string; hash?: string };
} {
  return alg === 'Ed25519'
    ? { importAlg: { name: 'Ed25519' }, signAlg: { name: 'Ed25519' } }
    : { importAlg: { name: 'ECDSA', namedCurve: 'P-256' }, signAlg: { name: 'ECDSA', hash: 'SHA-256' } };
}

/**
 * Generates a dedicated signing keypair, separate from the ECDH encryption
 * key. Prefers Ed25519 and falls back to ECDSA P-256 on browsers without
 * WebCrypto Ed25519.
 */
export async function generateSpotSigningKey(preferred: SpotSignatureAlg = 'Ed25519'): Promise<SpotSigningKey> {
  const order: SpotSignatureAlg[] = preferred === 'Ed25519' ? ['Ed25519', 'ES256'] : ['ES256', 'Ed25519'];
  let lastError: unknown = null;
  for (const alg of order) {
    try {
      const { importAlg } = signParams(alg);
      const pair = (await crypto.subtle.generateKey(importAlg, true, ['sign', 'verify'])) as CryptoKeyPair;
      const raw = new Uint8Array((await crypto.subtle.exportKey('raw', pair.publicKey)) as ArrayBuffer);
      const privateJwk = (await crypto.subtle.exportKey('jwk', pair.privateKey)) as JsonWebKey;
      return { alg, private_jwk: privateJwk, public_key: b64u(raw) };
    } catch (error) {
      lastError = error;
    }
  }
  throw new Error(`No supported signature algorithm: ${String(lastError)}`);
}

export async function spotTenantIdForKey(key: SpotSigningKey): Promise<string> {
  const raw = b64uDecode(key.public_key);
  if (!raw) throw new Error('Invalid signing public key');
  return deriveSpotTenantId(key.alg, raw);
}

function randomNonce(): string {
  return b64u(crypto.getRandomValues(new Uint8Array(18)));
}

/**
 * Returns the `x-spot-*` headers authenticating one request as the tenant
 * owning `key`. `url` must be the exact URL that will be fetched.
 */
export async function signSpotRequest(
  key: SpotSigningKey,
  method: string,
  url: string | URL,
  body?: Uint8Array | null,
  now: number = Date.now(),
): Promise<Record<string, string>> {
  const parsed = new URL(url.toString(), 'https://relay.invalid');
  const tenantId = await spotTenantIdForKey(key);
  const timestamp = String(Math.floor(now / 1000));
  const nonce = randomNonce();
  const canonical = await buildSpotCanonicalString({
    alg: key.alg,
    tenantId,
    method,
    pathAndQuery: parsed.pathname + parsed.search,
    timestamp,
    nonce,
    body,
  });
  const { importAlg, signAlg } = signParams(key.alg);
  const privateKey = await crypto.subtle.importKey('jwk', key.private_jwk, importAlg, false, ['sign']);
  const signature = new Uint8Array(
    await crypto.subtle.sign(signAlg, privateKey, toArrayBuffer(new TextEncoder().encode(canonical))),
  );
  return {
    [SPOT_AUTH_HEADERS.alg]: key.alg,
    [SPOT_AUTH_HEADERS.key]: key.public_key,
    [SPOT_AUTH_HEADERS.timestamp]: timestamp,
    [SPOT_AUTH_HEADERS.nonce]: nonce,
    [SPOT_AUTH_HEADERS.signature]: b64u(signature),
  };
}

export type SpotSignatureFailure =
  | 'missing_signature'
  | 'unsupported_alg'
  | 'invalid_key'
  | 'tenant_key_mismatch'
  | 'invalid_timestamp'
  | 'stale_timestamp'
  | 'invalid_nonce'
  | 'bad_signature';

export interface SpotSignatureCheck {
  ok: boolean;
  error?: SpotSignatureFailure;
  nonce?: string;
  timestamp?: number;
}

/**
 * Verifies the `x-spot-*` signature headers (everything except nonce replay,
 * which needs storage and is handled by the caller).
 */
export async function verifySpotRequestSignature(
  headers: Headers,
  tenantId: string,
  method: string,
  pathAndQuery: string,
  body: Uint8Array | null,
  nowMs: number,
): Promise<SpotSignatureCheck> {
  const alg = headers.get(SPOT_AUTH_HEADERS.alg) ?? '';
  const keyText = headers.get(SPOT_AUTH_HEADERS.key) ?? '';
  const tsText = headers.get(SPOT_AUTH_HEADERS.timestamp) ?? '';
  const nonce = headers.get(SPOT_AUTH_HEADERS.nonce) ?? '';
  const sigText = headers.get(SPOT_AUTH_HEADERS.signature) ?? '';
  if (!alg || !keyText || !sigText) return { ok: false, error: 'missing_signature' };
  if (!isSupportedSpotAlg(alg)) return { ok: false, error: 'unsupported_alg' };
  const algorithm = SPOT_SIGNATURE_ALGORITHMS[alg];

  const publicKey = b64uDecode(keyText);
  if (!publicKey || publicKey.length !== algorithm.publicKeyLength) return { ok: false, error: 'invalid_key' };
  if ((await deriveSpotTenantId(alg, publicKey)) !== tenantId) return { ok: false, error: 'tenant_key_mismatch' };

  if (!/^\d{1,12}$/.test(tsText)) return { ok: false, error: 'invalid_timestamp' };
  const timestamp = Number(tsText);
  if (Math.abs(nowMs / 1000 - timestamp) > MAX_CLOCK_SKEW_SECONDS) return { ok: false, error: 'stale_timestamp' };
  if (!NONCE_RE.test(nonce)) return { ok: false, error: 'invalid_nonce' };

  const signature = b64uDecode(sigText);
  if (!signature) return { ok: false, error: 'bad_signature' };
  const canonical = await buildSpotCanonicalString({
    alg, tenantId, method, pathAndQuery, timestamp: tsText, nonce, body,
  });
  let valid = false;
  try {
    valid = await algorithm.verify(publicKey, signature, new TextEncoder().encode(canonical));
  } catch {
    valid = false;
  }
  if (!valid) return { ok: false, error: 'bad_signature' };
  return { ok: true, nonce, timestamp };
}
