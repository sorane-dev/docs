// SPDX-License-Identifier: AGPL-3.0-only
// Distributed Document Delivery v2: key-based DID (did:jwk), signed Endpoint Manifest,
// document-bound recipient extraction, and COSE Sign-then-Encrypt (COSE_Sign1 + COSE_Encrypt).

import {
  base64UrlDecode,
  base64UrlEncode,
  compressPayload,
  concatBytes,
  coseKeyFromP256Jwk,
  decodeCborAt,
  decompressPayload,
  encodeCbor,
  encodeHeader,
  p256JwkFromCoseKey,
  sha256Hex,
  toArrayBuffer,
} from './cose-envelope.js';

export interface P256Jwk extends JsonWebKey {
  kty: 'EC';
  crv: 'P-256';
  x: string;
  y: string;
  d?: string;
  kid?: string;
}

export interface RelayEndpoint {
  priority: number;
  url: string;
  provider: 'cloudflare' | 'firebase' | 'github-drop' | 'gitlab-drop' | 'googledrive-drop' | 'govcloud' | 'custom';
}

export interface ManifestEncryptionKey {
  id: string;
  publicKeyJwk: P256Jwk;
}

export interface EndpointManifest {
  schema: 'sorane.delivery.manifest.v2';
  subject_did: string;
  seq: number;
  updated_at: number;
  expires_at: number;
  encryption_keys: ManifestEncryptionKey[];
  relays: RelayEndpoint[];
  proof: string; // base64url(COSE_Sign1)
}

export interface DeliveryEnvelopeContext {
  senderDid: string;
  recipientDid: string;
  docId: string;
  contentType: string;
  docSha256?: string;
}

export interface SealedDeliveryEnvelope {
  envelope: string;
  envelopeId: string;
  bytes: Uint8Array;
}

export interface OpenedDeliveryEnvelope<T = unknown> {
  envelopeId: string;
  senderDid: string;
  recipientDid: string;
  docId: string;
  contentType: string;
  issuedAt: number;
  payload: T;
}

const SDD_PREFIX = 'sdd1:';
const COSE_SIGN1_TAG = 18;
const COSE_ENCRYPT_TAG = 96;
const ALG_ES256 = -7;
const ALG_A256GCM = 3;
const ALG_ECDH_ES_HKDF_256 = -29;

function canonicalPublicP256Jwk(jwk: P256Jwk): P256Jwk {
  if (jwk.kty !== 'EC' || jwk.crv !== 'P-256' || !jwk.x || !jwk.y) {
    throw new Error('Invalid P-256 JWK');
  }
  return {
    crv: 'P-256',
    kty: 'EC',
    x: jwk.x,
    y: jwk.y,
  };
}

export function didJwkFromPublicJwk(publicJwk: P256Jwk): string {
  const canonical = canonicalPublicP256Jwk(publicJwk);
  const bytes = new TextEncoder().encode(JSON.stringify(canonical));
  return `did:jwk:${base64UrlEncode(bytes)}`;
}

export function publicJwkFromDidJwk(did: string): P256Jwk {
  if (!did.startsWith('did:jwk:')) {
    throw new Error(`Unsupported DID method (expected did:jwk): ${did}`);
  }
  const encoded = did.slice('did:jwk:'.length).split('#')[0];
  const parsed = JSON.parse(new TextDecoder().decode(base64UrlDecode(encoded))) as P256Jwk;
  return canonicalPublicP256Jwk(parsed);
}

export async function keyHashFromDid(did: string): Promise<string> {
  const canonical = canonicalPublicP256Jwk(publicJwkFromDidJwk(did));
  return sha256Hex(new TextEncoder().encode(JSON.stringify(canonical)));
}

export async function generateSigningKeyPair(): Promise<{
  did: string;
  publicJwk: P256Jwk;
  privateJwk: P256Jwk;
}> {
  const pair = await crypto.subtle.generateKey(
    { name: 'ECDSA', namedCurve: 'P-256' },
    true,
    ['sign', 'verify'],
  );
  const publicJwk = canonicalPublicP256Jwk(
    (await crypto.subtle.exportKey('jwk', pair.publicKey)) as P256Jwk,
  );
  const privateJwk = (await crypto.subtle.exportKey('jwk', pair.privateKey)) as P256Jwk;
  return {
    did: didJwkFromPublicJwk(publicJwk),
    publicJwk,
    privateJwk,
  };
}

export async function generateEncryptionKeyPair(id = '#enc-1'): Promise<{
  id: string;
  publicJwk: P256Jwk;
  privateJwk: P256Jwk;
}> {
  const pair = await crypto.subtle.generateKey(
    { name: 'ECDH', namedCurve: 'P-256' },
    true,
    ['deriveBits'],
  );
  const publicJwk = canonicalPublicP256Jwk(
    (await crypto.subtle.exportKey('jwk', pair.publicKey)) as P256Jwk,
  );
  publicJwk.kid = id;
  const privateJwk = (await crypto.subtle.exportKey('jwk', pair.privateKey)) as P256Jwk;
  privateJwk.kid = id;
  return { id, publicJwk, privateJwk };
}

function buildSigStructure(protectedBytes: Uint8Array, externalAad: Uint8Array, payloadBytes: Uint8Array): Uint8Array {
  return encodeCbor(['Signature1', protectedBytes, externalAad, payloadBytes]);
}

export async function signCoseSign1(
  payloadBytes: Uint8Array,
  signingPrivateJwk: P256Jwk,
  options: { kid?: string; externalAad?: Uint8Array; unprotected?: Map<number | string, number | string | Uint8Array> } = {},
): Promise<Uint8Array> {
  const privateKey = await crypto.subtle.importKey(
    'jwk',
    signingPrivateJwk,
    { name: 'ECDSA', namedCurve: 'P-256' },
    false,
    ['sign'],
  );
  const protectedMap = new Map<number | string, number | string | Uint8Array>([[1, ALG_ES256]]);
  if (options.kid) {
    protectedMap.set(4, new TextEncoder().encode(options.kid));
  }
  const protectedBytes = encodeCbor(protectedMap);
  const externalAad = options.externalAad ?? new Uint8Array(0);
  const toBeSigned = buildSigStructure(protectedBytes, externalAad, payloadBytes);
  const signature = new Uint8Array(
    await crypto.subtle.sign(
      { name: 'ECDSA', hash: 'SHA-256' },
      privateKey,
      toArrayBuffer(toBeSigned),
    ),
  );
  const unprotected = options.unprotected ?? new Map();
  const body = encodeCbor([protectedBytes, unprotected, payloadBytes, signature]);
  return concatBytes(encodeHeader(6, COSE_SIGN1_TAG), body);
}

export async function verifyCoseSign1(
  coseBytes: Uint8Array,
  signingPublicJwk: P256Jwk,
  externalAad: Uint8Array = new Uint8Array(0),
): Promise<{
  payload: Uint8Array;
  kid: string | null;
  unprotected: Map<number | string, unknown>;
}> {
  const decoded = decodeCborAt(coseBytes, 0);
  if (decoded.tag !== COSE_SIGN1_TAG || !Array.isArray(decoded.value) || decoded.value.length !== 4) {
    throw new Error('Invalid COSE_Sign1 structure');
  }
  const [protectedBytes, unprotected, payloadBytes, signature] = decoded.value;
  if (
    !(protectedBytes instanceof Uint8Array)
    || !(unprotected instanceof Map)
    || !(payloadBytes instanceof Uint8Array)
    || !(signature instanceof Uint8Array)
  ) {
    throw new Error('Malformed COSE_Sign1 fields');
  }
  const protectedMap = decodeCborAt(protectedBytes, 0).value;
  if (!(protectedMap instanceof Map) || protectedMap.get(1) !== ALG_ES256) {
    throw new Error('Unsupported COSE_Sign1 algorithm');
  }
  const rawKid = protectedMap.get(4);
  const kid = rawKid instanceof Uint8Array ? new TextDecoder().decode(rawKid) : null;

  const publicKey = await crypto.subtle.importKey(
    'jwk',
    canonicalPublicP256Jwk(signingPublicJwk),
    { name: 'ECDSA', namedCurve: 'P-256' },
    false,
    ['verify'],
  );
  const toBeSigned = buildSigStructure(protectedBytes, externalAad, payloadBytes);
  const ok = await crypto.subtle.verify(
    { name: 'ECDSA', hash: 'SHA-256' },
    publicKey,
    toArrayBuffer(signature),
    toArrayBuffer(toBeSigned),
  );
  if (!ok) {
    throw new Error('COSE_Sign1 signature verification failed');
  }
  return { payload: payloadBytes, kid, unprotected };
}

function canonicalManifestPayload(manifest: Omit<EndpointManifest, 'proof'>): Uint8Array {
  const ordered = {
    schema: manifest.schema,
    subject_did: manifest.subject_did,
    seq: manifest.seq,
    updated_at: manifest.updated_at,
    expires_at: manifest.expires_at,
    encryption_keys: manifest.encryption_keys.map((k) => ({
      id: k.id,
      publicKeyJwk: canonicalPublicP256Jwk(k.publicKeyJwk),
    })),
    relays: manifest.relays.map((r) => ({
      priority: r.priority,
      url: r.url,
      provider: r.provider,
    })),
  };
  return new TextEncoder().encode(JSON.stringify(ordered));
}

export async function createSignedManifest(input: {
  rootPrivateJwk: P256Jwk;
  rootPublicJwk?: P256Jwk;
  seq: number;
  encryptionKeys: ManifestEncryptionKey[];
  relays: RelayEndpoint[];
  now?: number;
  ttlSeconds?: number;
}): Promise<EndpointManifest> {
  const now = input.now ?? Math.floor(Date.now() / 1000);
  const ttl = input.ttlSeconds ?? 60 * 60 * 24 * 90;
  const publicJwk = input.rootPublicJwk ?? canonicalPublicP256Jwk(input.rootPrivateJwk);
  const subjectDid = didJwkFromPublicJwk(publicJwk);
  const body: Omit<EndpointManifest, 'proof'> = {
    schema: 'sorane.delivery.manifest.v2',
    subject_did: subjectDid,
    seq: input.seq,
    updated_at: now,
    expires_at: now + ttl,
    encryption_keys: input.encryptionKeys.map((k) => ({
      id: k.id,
      publicKeyJwk: canonicalPublicP256Jwk(k.publicKeyJwk),
    })),
    relays: [...input.relays].sort((a, b) => a.priority - b.priority),
  };
  const coseSig = await signCoseSign1(canonicalManifestPayload(body), input.rootPrivateJwk, {
    kid: `${subjectDid}#root`,
  });
  return {
    ...body,
    proof: base64UrlEncode(coseSig),
  };
}

export async function verifySignedManifest(
  manifest: EndpointManifest,
  now = Math.floor(Date.now() / 1000),
): Promise<EndpointManifest> {
  if (manifest.schema !== 'sorane.delivery.manifest.v2') {
    throw new Error('Invalid manifest schema');
  }
  if (!Number.isInteger(manifest.seq) || manifest.seq < 1) {
    throw new Error('Invalid manifest seq');
  }
  if (manifest.expires_at <= now) {
    throw new Error('Manifest has expired');
  }
  if (!Array.isArray(manifest.encryption_keys) || manifest.encryption_keys.length === 0) {
    throw new Error('Manifest has no encryption keys');
  }
  const rootPublicJwk = publicJwkFromDidJwk(manifest.subject_did);
  const { proof, ...body } = manifest;
  const verified = await verifyCoseSign1(base64UrlDecode(proof), rootPublicJwk);
  const expectedBytes = canonicalManifestPayload(body);
  if (
    verified.payload.length !== expectedBytes.length
    || verified.payload.some((b, i) => b !== expectedBytes[i])
  ) {
    throw new Error('Manifest payload mismatch');
  }
  return manifest;
}

export function extractRecipientDidFromDocument(
  documentText: string,
  format: 'markdown' | 'json',
): string | null {
  if (format === 'json') {
    const parsed = JSON.parse(documentText) as Record<string, unknown>;
    if (typeof parsed.recipient_did === 'string' && parsed.recipient_did.trim()) {
      return parsed.recipient_did.trim();
    }
    const recipient = parsed.recipient;
    if (recipient && typeof recipient === 'object') {
      const did = (recipient as Record<string, unknown>).did;
      if (typeof did === 'string' && did.trim()) return did.trim();
    }
    return null;
  }

  const fmMatch = documentText.match(/^---\r?\n([\s\S]*?)\r?\n---/);
  if (!fmMatch) return null;
  const frontmatter = fmMatch[1];
  const direct = frontmatter.match(/^recipient_did\s*:\s*["']?([^\s"']+)["']?/m);
  if (direct?.[1]) return direct[1].trim();
  const nested = frontmatter.match(/^recipient\s*:\s*\r?\n(?:[ \t]+.*\r?\n)*?[ \t]+did\s*:\s*["']?([^\s"']+)["']?/m);
  return nested?.[1]?.trim() ?? null;
}

export function assertRecipientMatches(extractedDid: string | null, targetDid: string): void {
  if (!extractedDid) {
    throw new Error('Document does not specify a recipient_did field');
  }
  if (extractedDid !== targetDid) {
    throw new Error(`Recipient mismatch: document specifies ${extractedDid}, target is ${targetDid}`);
  }
}

function buildDeliveryExternalAad(ctx: DeliveryEnvelopeContext): Uint8Array {
  return encodeCbor([
    'sorane.delivery.v2',
    ctx.senderDid,
    ctx.recipientDid,
    ctx.docId,
    ctx.contentType,
    ctx.docSha256 ?? '',
  ]);
}

async function deriveKek(
  privateKey: CryptoKey,
  publicKey: CryptoKey,
  recipProtectedBytes: Uint8Array,
): Promise<CryptoKey> {
  const sharedBits = await crypto.subtle.deriveBits(
    { name: 'ECDH', public: publicKey },
    privateKey,
    256,
  );
  const hkdfKey = await crypto.subtle.importKey('raw', sharedBits, 'HKDF', false, ['deriveKey']);
  const info = encodeCbor(['sorane.delivery.kek.v2', recipProtectedBytes]);
  return crypto.subtle.deriveKey(
    { name: 'HKDF', hash: 'SHA-256', salt: new Uint8Array(32), info: toArrayBuffer(info) },
    hkdfKey,
    { name: 'AES-GCM', length: 256 },
    false,
    ['encrypt', 'decrypt'],
  );
}

export async function sealDeliveryEnvelope(input: {
  senderPrivateJwk: P256Jwk;
  senderPublicJwk?: P256Jwk;
  recipientManifest: EndpointManifest;
  docId: string;
  contentType: string;
  payload: unknown;
  docSha256?: string;
  now?: number;
}): Promise<SealedDeliveryEnvelope> {
  const now = input.now ?? Math.floor(Date.now() / 1000);
  await verifySignedManifest(input.recipientManifest, now);

  const senderPublic = input.senderPublicJwk ?? canonicalPublicP256Jwk(input.senderPrivateJwk);
  const senderDid = didJwkFromPublicJwk(senderPublic);
  const recipientDid = input.recipientManifest.subject_did;

  const ctx: DeliveryEnvelopeContext = {
    senderDid,
    recipientDid,
    docId: input.docId,
    contentType: input.contentType,
    docSha256: input.docSha256,
  };
  const externalAad = buildDeliveryExternalAad(ctx);

  const payloadBytes = new TextEncoder().encode(JSON.stringify(input.payload));
  const sign1Bytes = await signCoseSign1(payloadBytes, input.senderPrivateJwk, {
    kid: `${senderDid}#root`,
    externalAad,
    unprotected: new Map<number | string, number | string>([
      ['iat', now],
      ['sender_did', senderDid],
    ]),
  });

  const compressedSign1 = await compressPayload(sign1Bytes);
  const cekRaw = crypto.getRandomValues(new Uint8Array(32));
  const cekKey = await crypto.subtle.importKey(
    'raw',
    toArrayBuffer(cekRaw),
    { name: 'AES-GCM', length: 256 },
    false,
    ['encrypt'],
  );

  const encProtectedBytes = encodeCbor(new Map<number | string, number>([[1, ALG_A256GCM]]));
  const encIv = crypto.getRandomValues(new Uint8Array(12));
  const encAad = encodeCbor(['Encrypt', encProtectedBytes, externalAad]);
  const ciphertext = new Uint8Array(
    await crypto.subtle.encrypt(
      { name: 'AES-GCM', iv: toArrayBuffer(encIv), additionalData: toArrayBuffer(encAad) },
      cekKey,
      toArrayBuffer(compressedSign1),
    ),
  );

  const recipients: unknown[] = [];
  for (const keyEntry of input.recipientManifest.encryption_keys) {
    const recipPub = await crypto.subtle.importKey(
      'jwk',
      canonicalPublicP256Jwk(keyEntry.publicKeyJwk),
      { name: 'ECDH', namedCurve: 'P-256' },
      false,
      [],
    );
    const eph = await crypto.subtle.generateKey(
      { name: 'ECDH', namedCurve: 'P-256' },
      true,
      ['deriveBits'],
    );
    const ephPubJwk = await crypto.subtle.exportKey('jwk', eph.publicKey);
    const recipProtected = encodeCbor(
      new Map<number | string, number | Uint8Array>([
        [1, ALG_ECDH_ES_HKDF_256],
        [4, new TextEncoder().encode(keyEntry.id)],
      ]),
    );
    const wrapIv = crypto.getRandomValues(new Uint8Array(12));
    const kek = await deriveKek(eph.privateKey, recipPub, recipProtected);
    const wrappedCek = new Uint8Array(
      await crypto.subtle.encrypt(
        { name: 'AES-GCM', iv: toArrayBuffer(wrapIv), additionalData: toArrayBuffer(recipProtected) },
        kek,
        toArrayBuffer(cekRaw),
      ),
    );
    const recipUnprotected = new Map<number | string, unknown>([
      [-1, coseKeyFromP256Jwk(ephPubJwk)],
      [5, wrapIv],
    ]);
    recipients.push([recipProtected, recipUnprotected, wrappedCek]);
  }

  const encUnprotected = new Map<number | string, unknown>([
    [5, encIv],
    ['sender_did', senderDid],
    ['recipient_did', recipientDid],
    ['doc_id', input.docId],
    ['content_type', input.contentType],
  ]);

  const body = encodeCbor([
    encProtectedBytes,
    encUnprotected as never,
    ciphertext,
    recipients as never,
  ]);
  const coseBytes = concatBytes(encodeHeader(6, COSE_ENCRYPT_TAG), body);
  const envelopeId = await sha256Hex(coseBytes);
  return {
    envelope: `${SDD_PREFIX}${base64UrlEncode(coseBytes)}`,
    envelopeId,
    bytes: coseBytes,
  };
}

export async function openDeliveryEnvelope<T = unknown>(
  envelopeStr: string,
  input: {
    recipientPrivateJwk: P256Jwk;
    recipientDid: string;
    expectedSenderDid?: string;
    docSha256?: string;
  },
): Promise<OpenedDeliveryEnvelope<T>> {
  if (!envelopeStr.startsWith(SDD_PREFIX)) {
    throw new Error('Invalid delivery envelope prefix');
  }
  const coseBytes = base64UrlDecode(envelopeStr.slice(SDD_PREFIX.length));
  const envelopeId = await sha256Hex(coseBytes);
  const decoded = decodeCborAt(coseBytes, 0);
  if (decoded.tag !== COSE_ENCRYPT_TAG || !Array.isArray(decoded.value) || decoded.value.length !== 4) {
    throw new Error('Invalid COSE_Encrypt structure');
  }
  const [encProtectedBytes, encUnprotected, ciphertext, recipients] = decoded.value;
  if (
    !(encProtectedBytes instanceof Uint8Array)
    || !(encUnprotected instanceof Map)
    || !(ciphertext instanceof Uint8Array)
    || !Array.isArray(recipients)
  ) {
    throw new Error('Malformed COSE_Encrypt fields');
  }

  const senderDid = encUnprotected.get('sender_did');
  const recipientDid = encUnprotected.get('recipient_did');
  const docId = encUnprotected.get('doc_id');
  const contentType = encUnprotected.get('content_type');
  const encIv = encUnprotected.get(5);
  if (
    typeof senderDid !== 'string'
    || typeof recipientDid !== 'string'
    || typeof docId !== 'string'
    || typeof contentType !== 'string'
    || !(encIv instanceof Uint8Array)
    || encIv.length !== 12
  ) {
    throw new Error('Missing delivery metadata in COSE_Encrypt header');
  }
  if (recipientDid !== input.recipientDid) {
    throw new Error(`Envelope recipient mismatch: expected ${input.recipientDid}, got ${recipientDid}`);
  }
  if (input.expectedSenderDid && senderDid !== input.expectedSenderDid) {
    throw new Error(`Unexpected sender DID: ${senderDid}`);
  }

  const recipientPrivKey = await crypto.subtle.importKey(
    'jwk',
    input.recipientPrivateJwk,
    { name: 'ECDH', namedCurve: 'P-256' },
    false,
    ['deriveBits'],
  );

  let cekRaw: Uint8Array | null = null;
  for (const recip of recipients) {
    if (!Array.isArray(recip) || recip.length !== 3) continue;
    const [recipProtected, recipUnprotected, wrappedCek] = recip;
    if (
      !(recipProtected instanceof Uint8Array)
      || !(recipUnprotected instanceof Map)
      || !(wrappedCek instanceof Uint8Array)
    ) {
      continue;
    }
    const epkCose = recipUnprotected.get(-1);
    const wrapIv = recipUnprotected.get(5);
    if (!(epkCose instanceof Map) || !(wrapIv instanceof Uint8Array) || wrapIv.length !== 12) {
      continue;
    }
    try {
      const ephPubKey = await crypto.subtle.importKey(
        'jwk',
        p256JwkFromCoseKey(epkCose),
        { name: 'ECDH', namedCurve: 'P-256' },
        false,
        [],
      );
      const kek = await deriveKek(recipientPrivKey, ephPubKey, recipProtected);
      const unwrapped = await crypto.subtle.decrypt(
        { name: 'AES-GCM', iv: toArrayBuffer(wrapIv), additionalData: toArrayBuffer(recipProtected) },
        kek,
        toArrayBuffer(wrappedCek),
      );
      cekRaw = new Uint8Array(unwrapped);
      break;
    } catch {
      // Try next COSE_recipient entry
    }
  }
  if (!cekRaw) {
    throw new Error('Unable to unwrap CEK with provided recipient private key');
  }

  const externalAad = buildDeliveryExternalAad({
    senderDid,
    recipientDid,
    docId,
    contentType,
    docSha256: input.docSha256,
  });
  const encAad = encodeCbor(['Encrypt', encProtectedBytes, externalAad]);
  const cekKey = await crypto.subtle.importKey(
    'raw',
    toArrayBuffer(cekRaw),
    { name: 'AES-GCM', length: 256 },
    false,
    ['decrypt'],
  );
  const decryptedCompressed = new Uint8Array(
    await crypto.subtle.decrypt(
      { name: 'AES-GCM', iv: toArrayBuffer(encIv), additionalData: toArrayBuffer(encAad) },
      cekKey,
      toArrayBuffer(ciphertext),
    ),
  );
  const sign1Bytes = await decompressPayload(decryptedCompressed);

  const senderPublicJwk = publicJwkFromDidJwk(senderDid);
  const verified = await verifyCoseSign1(sign1Bytes, senderPublicJwk, externalAad);
  const innerSenderDid = verified.unprotected.get('sender_did');
  const issuedAt = verified.unprotected.get('iat');
  if (innerSenderDid !== senderDid || typeof issuedAt !== 'number') {
    throw new Error('Inner COSE_Sign1 sender metadata mismatch');
  }

  return {
    envelopeId,
    senderDid,
    recipientDid,
    docId,
    contentType,
    issuedAt,
    payload: JSON.parse(new TextDecoder().decode(verified.payload)) as T,
  };
}

export interface DeliveryBlobRef {
  blob_id: string;
  plain_sha256: string;
  blob_key: string;
  blob_iv: string;
  filename: string;
  mime_type: string;
  size: number;
}

export async function encryptBlobBytes(
  plainBytes: Uint8Array,
  meta: { filename: string; mimeType: string },
): Promise<{ encryptedBytes: Uint8Array; ref: DeliveryBlobRef }> {
  const plainSha256 = await sha256Hex(plainBytes);
  const rawKey = crypto.getRandomValues(new Uint8Array(32));
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const key = await crypto.subtle.importKey(
    'raw',
    toArrayBuffer(rawKey),
    { name: 'AES-GCM', length: 256 },
    false,
    ['encrypt'],
  );
  const encryptedBytes = new Uint8Array(
    await crypto.subtle.encrypt(
      { name: 'AES-GCM', iv: toArrayBuffer(iv) },
      key,
      toArrayBuffer(plainBytes),
    ),
  );
  const blobId = await sha256Hex(encryptedBytes);
  return {
    encryptedBytes,
    ref: {
      blob_id: blobId,
      plain_sha256: plainSha256,
      blob_key: base64UrlEncode(rawKey),
      blob_iv: base64UrlEncode(iv),
      filename: meta.filename,
      mime_type: meta.mimeType,
      size: plainBytes.byteLength,
    },
  };
}

export async function decryptBlobBytes(
  encryptedBytes: Uint8Array,
  ref: DeliveryBlobRef,
): Promise<Uint8Array> {
  const actualBlobId = await sha256Hex(encryptedBytes);
  if (actualBlobId !== ref.blob_id) {
    throw new Error(`Encrypted blob hash mismatch: expected ${ref.blob_id}, got ${actualBlobId}`);
  }
  const rawKey = base64UrlDecode(ref.blob_key);
  const iv = base64UrlDecode(ref.blob_iv);
  const key = await crypto.subtle.importKey(
    'raw',
    toArrayBuffer(rawKey),
    { name: 'AES-GCM', length: 256 },
    false,
    ['decrypt'],
  );
  const plainBytes = new Uint8Array(
    await crypto.subtle.decrypt(
      { name: 'AES-GCM', iv: toArrayBuffer(iv) },
      key,
      toArrayBuffer(encryptedBytes),
    ),
  );
  const actualPlainSha256 = await sha256Hex(plainBytes);
  if (actualPlainSha256 !== ref.plain_sha256) {
    throw new Error(`Decrypted blob SHA-256 mismatch: expected ${ref.plain_sha256}, got ${actualPlainSha256}`);
  }
  return plainBytes;
}

export interface EmbeddedVerifiableCredential {
  format: 'sd-jwt' | 'mdoc' | 'jwt_vc';
  credential: string;
  issuer_did?: string;
}

export interface DeliveryDocumentPayload {
  markdown?: string;
  blob_ref?: DeliveryBlobRef;
  verifiable_credentials?: EmbeddedVerifiableCredential[];
}

export async function verifyEmbeddedSdJwtHolderBinding(
  sdJwtCompact: string,
  expectedSenderDid: string,
  issuerPublicJwk?: P256Jwk,
): Promise<{
  claims: Record<string, unknown>;
  holderDid: string | null;
  issuerVerified: boolean;
}> {
  const issuerJwt = sdJwtCompact.split('~')[0];
  const parts = issuerJwt.split('.');
  if (parts.length !== 3) {
    throw new Error('Malformed SD-JWT compact string');
  }
  const [headerPart, payloadPart, sigPart] = parts;
  const header = JSON.parse(new TextDecoder().decode(base64UrlDecode(headerPart))) as { alg?: string };
  const claims = JSON.parse(new TextDecoder().decode(base64UrlDecode(payloadPart))) as Record<string, unknown>;

  let issuerVerified = false;
  if (issuerPublicJwk) {
    if (header.alg !== 'ES256') {
      throw new Error(`Unsupported SD-JWT alg: ${String(header.alg)}`);
    }
    const key = await crypto.subtle.importKey(
      'jwk',
      canonicalPublicP256Jwk(issuerPublicJwk),
      { name: 'ECDSA', namedCurve: 'P-256' },
      false,
      ['verify'],
    );
    const ok = await crypto.subtle.verify(
      { name: 'ECDSA', hash: 'SHA-256' },
      key,
      toArrayBuffer(base64UrlDecode(sigPart)),
      toArrayBuffer(new TextEncoder().encode(`${headerPart}.${payloadPart}`)),
    );
    if (!ok) {
      throw new Error('SD-JWT issuer signature verification failed');
    }
    issuerVerified = true;
  }

  let holderDid: string | null = null;
  const cnf = claims.cnf as { jwk?: P256Jwk } | undefined;
  if (cnf?.jwk) {
    holderDid = didJwkFromPublicJwk(cnf.jwk);
    if (holderDid !== expectedSenderDid) {
      throw new Error(`VC holder-binding mismatch: credential bound to ${holderDid}, COSE sender is ${expectedSenderDid}`);
    }
  }

  return { claims, holderDid, issuerVerified };
}


