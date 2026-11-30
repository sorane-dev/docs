// SPDX-License-Identifier: AGPL-3.0-only
// Production Verifiable Credential (SD-JWT / JWT-VC / Domain Linkage) verifier
// for Distributed Document Delivery v2 alias attestation.
// Uses only Web Standard APIs (crypto.subtle) so it runs identically on
// Cloudflare Workers, Firebase Cloud Functions, and Node.js 22 containers.

import { normalizeJapaneseCorporateNumber } from '../www/spot/alias-normalization.js';
import {
  base64UrlDecodeBytes,
  base64UrlEncodeBytes,
  canonicalPublicP256Jwk,
  didJwkFromPublicJwk,
  sha256HexBytes,
} from '../www/spot/delivery-verify.js';
import type { JwkKeyEntry } from './oidc-provider.js';

export type TrustedIssuerJwksMap = Record<string, JwkKeyEntry | JwkKeyEntry[]>;

export interface VerifiedAliasVcResult {
  verifiedName?: string;
  orgDomain?: string;
  credentialDigest: string;
  /** The nonce of the SD-JWT key-binding JWT. The caller must check that it issued it (and
   * consume it), which is what makes a presentation single-use. */
  keyBindingNonce?: string;
}

/** What the SD-JWT key-binding JWT must say: the holder presented the credential to this
 * relay (`aud`), just now (`iat`), in answer to a challenge (`nonce`, checked by the caller). */
export interface KeyBindingPolicy {
  audience: string | readonly string[];
  /** How old `iat` may be, in seconds (default 300). */
  maxAgeSec?: number;
}

/** How far in the future a key-binding `iat` may be, for clock skew (seconds). */
const KB_FUTURE_SKEW_SEC = 60;
const KB_DEFAULT_MAX_AGE_SEC = 300;

export interface VerifiedSdJwt {
  claims: Record<string, unknown>;
  keyBindingNonce: string;
}

function toArrayBuffer(bytes: Uint8Array): ArrayBuffer {
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  return copy.buffer;
}

function decodeJsonBase64Url<T>(part: string): T {
  const bytes = base64UrlDecodeBytes(part);
  return JSON.parse(new TextDecoder().decode(bytes)) as T;
}

export function parseTrustedIssuerJwksEnv(raw?: string): TrustedIssuerJwksMap | undefined {
  if (!raw || !raw.trim()) return undefined;
  try {
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return undefined;
    return parsed as TrustedIssuerJwksMap;
  } catch {
    return undefined;
  }
}

async function verifyJwtWithKeys(
  signingInput: string,
  signatureB64: string,
  alg: string | undefined,
  kid: string | undefined,
  keys: JwkKeyEntry[],
): Promise<boolean> {
  if (alg !== 'ES256' && alg !== 'RS256') {
    throw new Error(`Unsupported VC alg: ${String(alg)}`);
  }
  const candidates = keys.filter((k) => {
    if (kid && k.kid && k.kid !== kid) return false;
    if (alg === 'ES256') return k.kty === 'EC' && k.crv === 'P-256';
    return k.kty === 'RSA';
  });
  if (candidates.length === 0) return false;

  const dataBytes = toArrayBuffer(new TextEncoder().encode(signingInput));
  const sigBytes = toArrayBuffer(base64UrlDecodeBytes(signatureB64));

  for (const jwk of candidates) {
    try {
      const key = alg === 'RS256'
        ? await crypto.subtle.importKey(
            'jwk',
            jwk as JsonWebKey,
            { name: 'RSASSA-PKCS1-v1_5', hash: 'SHA-256' },
            false,
            ['verify'],
          )
        : await crypto.subtle.importKey(
            'jwk',
            jwk as JsonWebKey,
            { name: 'ECDSA', namedCurve: 'P-256' },
            false,
            ['verify'],
          );
      const ok = await crypto.subtle.verify(
        alg === 'RS256'
          ? { name: 'RSASSA-PKCS1-v1_5' }
          : { name: 'ECDSA', hash: 'SHA-256' },
        key,
        sigBytes,
        dataBytes,
      );
      if (ok) return true;
    } catch {
      // Try next candidate key
    }
  }
  return false;
}

function collectSdDigests(obj: unknown, out: Set<string>): void {
  if (!obj || typeof obj !== 'object') return;
  if (Array.isArray(obj)) {
    for (const item of obj) collectSdDigests(item, out);
    return;
  }
  const rec = obj as Record<string, unknown>;
  if (Array.isArray(rec._sd)) {
    for (const d of rec._sd) {
      if (typeof d === 'string') out.add(d);
    }
  }
  for (const [k, v] of Object.entries(rec)) {
    if (k !== '_sd') collectSdDigests(v, out);
  }
}

function validateTimeClaims(claims: Record<string, unknown>, nowSec: number): void {
  // A credential without an expiry would attest an alias forever, past any revocation of
  // what it says; the issuers this relay trusts all set one.
  if (typeof claims.exp !== 'number' || !Number.isFinite(claims.exp)) {
    throw new Error('VC has no expiry (exp)');
  }
  if (nowSec > claims.exp + 60) {
    throw new Error('VC has expired');
  }
  if (typeof claims.nbf === 'number' && nowSec + 60 < claims.nbf) {
    throw new Error('VC is not yet valid');
  }
}

function getTrustedKeysForIssuer(
  iss: unknown,
  trustedIssuerJwks: TrustedIssuerJwksMap,
): JwkKeyEntry[] {
  if (typeof iss !== 'string' || !iss) {
    throw new Error('Missing VC issuer (iss)');
  }
  const entry = trustedIssuerJwks[iss];
  if (!entry) {
    throw new Error(`Untrusted VC issuer: ${iss}`);
  }
  return Array.isArray(entry) ? entry : [entry];
}

export async function verifySdJwtCredential(
  sdJwtCompact: string,
  expectedHolderDid: string,
  trustedIssuerJwks: TrustedIssuerJwksMap,
  keyBinding: KeyBindingPolicy,
  nowSec = Math.floor(Date.now() / 1000),
): Promise<VerifiedSdJwt> {
  const segments = sdJwtCompact.split('~');
  const issuerJwt = segments[0] ?? '';
  const jwtParts = issuerJwt.split('.');
  if (jwtParts.length !== 3) {
    throw new Error('Malformed SD-JWT compact string');
  }
  const [headerPart, payloadPart, sigPart] = jwtParts;
  const header = decodeJsonBase64Url<{ alg?: string; kid?: string }>(headerPart);
  const claims = decodeJsonBase64Url<Record<string, unknown>>(payloadPart);

  const issuerKeys = getTrustedKeysForIssuer(claims.iss, trustedIssuerJwks);
  const sigOk = await verifyJwtWithKeys(
    `${headerPart}.${payloadPart}`,
    sigPart,
    header.alg,
    header.kid,
    issuerKeys,
  );
  if (!sigOk) {
    throw new Error('SD-JWT issuer signature verification failed');
  }
  validateTimeClaims(claims, nowSec);

  const cnf = claims.cnf as { jwk?: { kty?: string; crv?: string; x?: string; y?: string } } | undefined;
  if (!cnf?.jwk) {
    throw new Error('SD-JWT missing holder-binding cnf.jwk');
  }
  const holderJwk = canonicalPublicP256Jwk(cnf.jwk);
  const holderDid = didJwkFromPublicJwk(holderJwk);
  if (holderDid !== expectedHolderDid) {
    throw new Error(`VC holder-binding mismatch: expected ${expectedHolderDid}, got ${holderDid}`);
  }

  const trailing = segments.slice(1);
  let kbJwt: string | null = null;
  let disclosureSegments = trailing;
  const lastSeg = trailing[trailing.length - 1] ?? '';
  if (lastSeg && lastSeg.split('.').length === 3) {
    kbJwt = lastSeg;
    disclosureSegments = trailing.slice(0, -1);
  }
  const disclosures = disclosureSegments.filter((s) => s.length > 0);

  const sdDigests = new Set<string>();
  collectSdDigests(claims, sdDigests);

  const mergedClaims: Record<string, unknown> = { ...claims };
  if (claims.credentialSubject && typeof claims.credentialSubject === 'object') {
    Object.assign(mergedClaims, claims.credentialSubject as Record<string, unknown>);
  }

  for (const rawDisclosure of disclosures) {
    const hashBytes = new Uint8Array(
      await crypto.subtle.digest('SHA-256', toArrayBuffer(new TextEncoder().encode(rawDisclosure))),
    );
    const digest = base64UrlEncodeBytes(hashBytes);
    if (!sdDigests.has(digest)) {
      throw new Error('SD-JWT disclosure digest mismatch');
    }
    const decoded = decodeJsonBase64Url<unknown>(rawDisclosure);
    if (!Array.isArray(decoded) || decoded.length !== 3 || typeof decoded[1] !== 'string') {
      throw new Error('Malformed SD-JWT disclosure');
    }
    mergedClaims[decoded[1]] = decoded[2];
  }

  // The key-binding JWT is what shows that the holder (not whoever copied the credential)
  // presents it, here and now; without it a leaked SD-JWT could be replayed.
  if (!kbJwt) {
    throw new Error('SD-JWT key-binding JWT is required');
  }
  {
    const kbParts = kbJwt.split('.');
    const kbHeader = decodeJsonBase64Url<{ alg?: string; typ?: string }>(kbParts[0]);
    if (kbHeader.typ !== 'kb+jwt') {
      throw new Error('SD-JWT key-binding JWT must have typ kb+jwt');
    }
    if (kbHeader.alg !== 'ES256') {
      throw new Error(`Unsupported key-binding alg: ${String(kbHeader.alg)}`);
    }
    const kbClaims = decodeJsonBase64Url<Record<string, unknown>>(kbParts[1]);
    const kbOk = await verifyJwtWithKeys(
      `${kbParts[0]}.${kbParts[1]}`,
      kbParts[2],
      kbHeader.alg,
      undefined,
      [holderJwk as unknown as JwkKeyEntry],
    );
    if (!kbOk) {
      throw new Error('SD-JWT key-binding signature verification failed');
    }
    const presentedWithoutKb = `${[issuerJwt, ...disclosures].join('~')}~`;
    const expectedSdHashBytes = new Uint8Array(
      await crypto.subtle.digest('SHA-256', toArrayBuffer(new TextEncoder().encode(presentedWithoutKb))),
    );
    const expectedSdHash = base64UrlEncodeBytes(expectedSdHashBytes);
    if (kbClaims.sd_hash !== expectedSdHash) {
      throw new Error('SD-JWT kb-jwt sd_hash mismatch');
    }
    const audiences = typeof keyBinding.audience === 'string' ? [keyBinding.audience] : keyBinding.audience;
    if (typeof kbClaims.aud !== 'string' || !audiences.includes(kbClaims.aud)) {
      throw new Error('SD-JWT kb-jwt aud mismatch');
    }
    const maxAge = keyBinding.maxAgeSec ?? KB_DEFAULT_MAX_AGE_SEC;
    if (
      typeof kbClaims.iat !== 'number'
      || !Number.isFinite(kbClaims.iat)
      || kbClaims.iat > nowSec + KB_FUTURE_SKEW_SEC
      || kbClaims.iat < nowSec - maxAge
    ) {
      throw new Error('SD-JWT kb-jwt iat is missing or not recent');
    }
    if (typeof kbClaims.nonce !== 'string' || !kbClaims.nonce) {
      throw new Error('SD-JWT kb-jwt nonce is missing');
    }
    return { claims: mergedClaims, keyBindingNonce: kbClaims.nonce };
  }
}

export async function verifyJwtVcCredential(
  jwtCompact: string,
  expectedHolderDid: string,
  trustedIssuerJwks: TrustedIssuerJwksMap,
  nowSec = Math.floor(Date.now() / 1000),
): Promise<Record<string, unknown>> {
  const parts = jwtCompact.split('.');
  if (parts.length !== 3) {
    throw new Error('Malformed JWT-VC string');
  }
  const [headerPart, payloadPart, sigPart] = parts;
  const header = decodeJsonBase64Url<{ alg?: string; kid?: string }>(headerPart);
  const claims = decodeJsonBase64Url<Record<string, unknown>>(payloadPart);

  const issuerKeys = getTrustedKeysForIssuer(claims.iss, trustedIssuerJwks);
  const sigOk = await verifyJwtWithKeys(
    `${headerPart}.${payloadPart}`,
    sigPart,
    header.alg,
    header.kid,
    issuerKeys,
  );
  if (!sigOk) {
    throw new Error('JWT-VC issuer signature verification failed');
  }
  validateTimeClaims(claims, nowSec);

  const merged: Record<string, unknown> = { ...claims };
  const vcObj = (claims.vc && typeof claims.vc === 'object') ? (claims.vc as Record<string, unknown>) : null;
  const credSub = (vcObj?.credentialSubject ?? claims.credentialSubject) as Record<string, unknown> | undefined;
  if (credSub && typeof credSub === 'object') {
    Object.assign(merged, credSub);
  }

  const cnf = claims.cnf as { jwk?: { kty?: string; crv?: string; x?: string; y?: string } } | undefined;
  if (cnf?.jwk) {
    const holderDid = didJwkFromPublicJwk(canonicalPublicP256Jwk(cnf.jwk));
    if (holderDid !== expectedHolderDid) {
      throw new Error(`VC holder-binding mismatch: expected ${expectedHolderDid}, got ${holderDid}`);
    }
  } else {
    const subDid = typeof merged.id === 'string' ? merged.id : (typeof claims.sub === 'string' ? claims.sub : '');
    if (subDid !== expectedHolderDid) {
      throw new Error(`VC subject mismatch: expected ${expectedHolderDid}, got ${subDid || 'none'}`);
    }
  }

  return merged;
}

export async function verifyAliasVcAttestation(input: {
  aliasKey: string;
  did: string;
  attestation: Record<string, unknown>;
  trustedIssuerJwks?: TrustedIssuerJwksMap;
  /** The `aud` an SD-JWT key-binding JWT must name (this relay). */
  keyBindingAudience?: string | readonly string[];
  nowSec?: number;
}): Promise<VerifiedAliasVcResult> {
  const credential = typeof input.attestation.credential === 'string' ? input.attestation.credential.trim() : '';
  if (!credential) {
    throw new Error('Missing VC credential');
  }
  if (!input.trustedIssuerJwks || Object.keys(input.trustedIssuerJwks).length === 0) {
    throw new Error('No trusted VC issuer JWKS configured');
  }

  const nowSec = input.nowSec ?? Math.floor(Date.now() / 1000);
  const format = input.attestation.format;
  let claims: Record<string, unknown>;
  let keyBindingNonce: string | undefined;
  if (format === 'sd-jwt' || credential.includes('~')) {
    const audience = input.keyBindingAudience;
    if (!audience || (typeof audience !== 'string' && audience.length === 0)) {
      throw new Error('No key-binding audience configured');
    }
    const verified = await verifySdJwtCredential(
      credential,
      input.did,
      input.trustedIssuerJwks,
      { audience },
      nowSec,
    );
    claims = verified.claims;
    keyBindingNonce = verified.keyBindingNonce;
  } else {
    claims = await verifyJwtVcCredential(credential, input.did, input.trustedIssuerJwks, nowSec);
  }

  if (input.aliasKey.startsWith('corp:jp:')) {
    const expectedCorp = input.aliasKey.slice('corp:jp:'.length);
    const rawCorp = claims.corporate_number
      ?? claims.company_number
      ?? claims.corp_id
      ?? claims.legal_entity_id;
    if (typeof rawCorp === 'string') {
      const normalizedCorp = normalizeJapaneseCorporateNumber(rawCorp);
      if (normalizedCorp !== expectedCorp) {
        throw new Error(`VC corporate_number mismatch: expected ${expectedCorp}, got ${normalizedCorp}`);
      }
    } else if (claims.alias_key !== input.aliasKey) {
      throw new Error('VC missing corporate_number claim for corp:jp alias');
    }
  } else if (input.aliasKey.startsWith('google:hd:')) {
    const expectedDomain = input.aliasKey.slice('google:hd:'.length).toLowerCase();
    const rawDomain = claims.org_domain ?? claims.domain ?? claims.hd;
    if (typeof rawDomain !== 'string' || rawDomain.trim().toLowerCase() !== expectedDomain) {
      throw new Error('VC domain claim mismatch for google:hd alias');
    }
  } else if (input.aliasKey.startsWith('person:blind:')) {
    // A blind alias is a keyed hash the relay cannot recompute, so the credential itself must
    // name it; otherwise any credential of the holder would vouch for any blind alias.
    if (claims.alias_key !== input.aliasKey) {
      throw new Error('VC does not bind this person:blind alias (alias_key)');
    }
  }

  const verifiedName = typeof claims.legal_name === 'string'
    ? claims.legal_name
    : typeof claims.company_name === 'string'
      ? claims.company_name
      : typeof claims.name === 'string'
        ? claims.name
        : typeof claims.display_name === 'string'
          ? claims.display_name
          : (typeof claims.family_name === 'string' && typeof claims.given_name === 'string')
            ? `${claims.family_name} ${claims.given_name}`
            : (typeof claims.surname === 'string' && typeof claims.given_names === 'string')
              ? `${claims.surname} ${claims.given_names}`
              : undefined;

  const rawOrgDomain = claims.org_domain ?? claims.domain ?? claims.hd;
  const orgDomain = typeof rawOrgDomain === 'string' && rawOrgDomain.trim()
    ? rawOrgDomain.trim().toLowerCase()
    : undefined;

  const credentialDigest = await sha256HexBytes(new TextEncoder().encode(credential));
  return {
    verifiedName,
    orgDomain,
    credentialDigest,
    ...(keyBindingNonce ? { keyBindingNonce } : {}),
  };
}
