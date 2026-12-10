/**
 * Sorane WebCrypto VC Keystore (Phase 4B)
 *
 * Manages non-extractable ES256 (ECDSA P-256) keypairs in browser IndexedDB
 * (`sorane-vc-keys`) via `SubtleCrypto` (`extractable: false`).
 *
 * Private keys never leave WebCrypto and are never serialized to GitHub Vault or Git.
 * Only public JWK + RFC 7638 thumbprint + 64-byte IEEE P1363 signatures are exposed.
 */

export interface EcPublicJwk {
  kty: string;
  crv: string;
  x?: string;
  y?: string;
  alg?: string;
}

export interface StoredKeyRecord {
  role: string;
  privateKey: CryptoKey;
  publicKey: CryptoKey;
  publicJwk: EcPublicJwk;
  thumbprint: string;
  createdAt: string;
}

export interface KeyInfo {
  role: string;
  publicJwk: EcPublicJwk;
  thumbprint: string;
  extractable: boolean;
  backend: string;
}

export interface CrossDeviceVcSession {
  sessionId: string;
  nonce: string;
  privateKey: CryptoKey;
  publicJwk: EcPublicJwk;
}

export interface CrossDeviceEnvelope {
  v?: number;
  alg: string;
  epk: EcPublicJwk;
  iv: string;
  ct: string;
}

export interface CrossDeviceRelayInfo {
  tenantId?: string;
  relayBase?: string;
}

export interface DigitalCredentialLike extends Credential {
  protocol?: string;
  data?: unknown;
}

declare global {
  interface Window {
    ibisOfficeHydrateWebVaultFile?: (name: string, content: string) => void;
    soraneDelivery?: {
      openReconcileDeliveryModal?: (opts: Record<string, unknown>) => void;
    };
    soraneVcKeystore?: Record<string, unknown>;
    ibisOfficeWebCryptoHolderInfo?: () => Promise<string>;
    ibisOfficeWebCryptoSignHolder?: (signingInput: string | Uint8Array) => Promise<string>;
    ibisOfficeOid4vpDirectPost?: (responseUri: string, formBody: string, allowRelay?: boolean) => Promise<string>;
    ibisOfficeRequestDigitalCredential?: (requestJson: string | Record<string, unknown>, protocol?: string) => Promise<string>;
    ibisOfficeOpenCrossDeviceVcModal?: () => Promise<string>;
    ibisOfficeCreatePasskeyBinding?: (optionsJson?: string) => Promise<string>;
  }
}

const DB_NAME = "sorane-vc-keys";
const DB_VERSION = 1;
const STORE_NAME = "keypairs";

const memoryStore = new Map<string, StoredKeyRecord>();

function getCrypto(): Crypto {
  const cryptoObj = globalThis.crypto;
  if (!cryptoObj || !cryptoObj.subtle) {
    throw new Error("WebCrypto SubtleCrypto is not available in this environment.");
  }
  return cryptoObj;
}

function bytesToBase64Url(bytes: Uint8Array): string {
  let binary = "";
  for (let i = 0; i < bytes.length; i += 1) {
    binary += String.fromCharCode(bytes[i]);
  }
  const b64 =
    typeof btoa === "function"
      ? btoa(binary)
      : (globalThis as unknown as { Buffer: { from(b: Uint8Array): { toString(enc: string): string } } }).Buffer.from(bytes).toString("base64");
  return b64.replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
}

function base64UrlToBytes(b64url: string): Uint8Array<ArrayBuffer> {
  const padded = b64url.replace(/-/g, "+").replace(/_/g, "/") +
    "=".repeat((4 - (b64url.length % 4)) % 4);
  if (typeof atob === "function") {
    const bin = atob(padded);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i += 1) {
      out[i] = bin.charCodeAt(i);
    }
    return out;
  }
  const buf = (globalThis as unknown as { Buffer: { from(s: string, enc: string): Uint8Array } }).Buffer.from(padded, "base64");
  return new Uint8Array(buf.buffer.slice(buf.byteOffset, buf.byteOffset + buf.byteLength)) as Uint8Array<ArrayBuffer>;
}

/**
 * RFC 7638 JWK thumbprint for EC P-256 public JWK, truncated to 12 chars
 * to match `Es256KeyPair::thumbprint_short` in `sorane-vc`.
 */
export async function computeJwkThumbprintShort(publicJwk: EcPublicJwk): Promise<string> {
  const cryptoObj = getCrypto();
  if (!publicJwk || publicJwk.kty !== "EC" || publicJwk.crv !== "P-256") {
    throw new Error("Expected an EC P-256 public JWK.");
  }
  const canonical = JSON.stringify({
    crv: "P-256",
    kty: "EC",
    x: publicJwk.x,
    y: publicJwk.y,
  });
  const digest = await cryptoObj.subtle.digest(
    "SHA-256",
    new TextEncoder().encode(canonical)
  );
  return bytesToBase64Url(new Uint8Array(digest)).slice(0, 12);
}

function openKeyDb(): Promise<IDBDatabase | null> {
  if (typeof indexedDB === "undefined") {
    return Promise.resolve(null);
  }
  return new Promise<IDBDatabase | null>((resolve, reject) => {
    const req = indexedDB.open(DB_NAME, DB_VERSION);
    req.onupgradeneeded = () => {
      const db = req.result;
      if (!db.objectStoreNames.contains(STORE_NAME)) {
        db.createObjectStore(STORE_NAME, { keyPath: "role" });
      }
    };
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error || new Error("IndexedDB open failed"));
  });
}

async function idbGet(role: string): Promise<StoredKeyRecord | null> {
  const db = await openKeyDb();
  if (!db) {
    return memoryStore.get(role) || null;
  }
  return new Promise<StoredKeyRecord | null>((resolve, reject) => {
    const tx = db.transaction(STORE_NAME, "readonly");
    const store = tx.objectStore(STORE_NAME);
    const req = store.get(role);
    req.onsuccess = () => {
      db.close();
      resolve((req.result as StoredKeyRecord | undefined) || null);
    };
    req.onerror = () => {
      db.close();
      reject(req.error || new Error("IndexedDB get failed"));
    };
  });
}

async function idbPut(record: StoredKeyRecord): Promise<void> {
  const db = await openKeyDb();
  if (!db) {
    memoryStore.set(record.role, record);
    return;
  }
  return new Promise<void>((resolve, reject) => {
    const tx = db.transaction(STORE_NAME, "readwrite");
    const store = tx.objectStore(STORE_NAME);
    const req = store.put(record);
    req.onsuccess = () => {
      db.close();
      resolve();
    };
    req.onerror = () => {
      db.close();
      reject(req.error || new Error("IndexedDB put failed"));
    };
  });
}

async function idbDelete(role: string): Promise<void> {
  const db = await openKeyDb();
  if (!db) {
    memoryStore.delete(role);
    return;
  }
  return new Promise<void>((resolve, reject) => {
    const tx = db.transaction(STORE_NAME, "readwrite");
    const store = tx.objectStore(STORE_NAME);
    const req = store.delete(role);
    req.onsuccess = () => {
      db.close();
      resolve();
    };
    req.onerror = () => {
      db.close();
      reject(req.error || new Error("IndexedDB delete failed"));
    };
  });
}

export async function generateNonExtractableEs256Key(role = "holder"): Promise<KeyInfo> {
  const cryptoObj = getCrypto();
  const keyPair = await cryptoObj.subtle.generateKey(
    { name: "ECDSA", namedCurve: "P-256" },
    false,
    ["sign", "verify"]
  );
  const publicJwk = await cryptoObj.subtle.exportKey("jwk", keyPair.publicKey);
  const cleanPublicJwk: EcPublicJwk = {
    kty: "EC",
    crv: "P-256",
    x: publicJwk.x,
    y: publicJwk.y,
    alg: "ES256",
  };
  const thumbprint = await computeJwkThumbprintShort(cleanPublicJwk);
  const record: StoredKeyRecord = {
    role,
    privateKey: keyPair.privateKey,
    publicKey: keyPair.publicKey,
    publicJwk: cleanPublicJwk,
    thumbprint,
    createdAt: new Date().toISOString(),
  };
  await idbPut(record);
  return {
    role,
    publicJwk: cleanPublicJwk,
    thumbprint,
    extractable: false,
    backend: "webcrypto_indexeddb",
  };
}

export async function getOrCreateKeyInfo(role = "holder"): Promise<KeyInfo> {
  const existing = await idbGet(role);
  if (existing && existing.privateKey && existing.publicJwk) {
    return {
      role,
      publicJwk: existing.publicJwk,
      thumbprint: existing.thumbprint,
      extractable: false,
      backend: "webcrypto_indexeddb",
    };
  }
  return generateNonExtractableEs256Key(role);
}

export async function getKeyInfo(role = "holder"): Promise<KeyInfo | null> {
  const existing = await idbGet(role);
  if (!existing || !existing.publicJwk) {
    return null;
  }
  return {
    role,
    publicJwk: existing.publicJwk,
    thumbprint: existing.thumbprint,
    extractable: false,
    backend: "webcrypto_indexeddb",
  };
}

export async function clearKey(role = "holder"): Promise<void> {
  await idbDelete(role);
}

/**
 * Signs `signingInput` (UTF-8 string or Uint8Array) with the stored non-extractable
 * P-256 private key and returns raw 64-byte IEEE P1363 `r || s` signature.
 */
export async function signEs256(role: string, signingInput: string | Uint8Array): Promise<Uint8Array<ArrayBuffer>> {
  const cryptoObj = getCrypto();
  let existing = await idbGet(role);
  if (!existing || !existing.privateKey) {
    await generateNonExtractableEs256Key(role);
    existing = await idbGet(role);
  }
  if (!existing?.privateKey) {
    throw new Error("Failed to initialize ES256 private key.");
  }
  const data =
    typeof signingInput === "string"
      ? new TextEncoder().encode(signingInput)
      : signingInput;
  const sigBuf = await cryptoObj.subtle.sign(
    { name: "ECDSA", hash: { name: "SHA-256" } },
    existing.privateKey,
    data as BufferSource
  );
  const sigBytes = new Uint8Array(sigBuf);
  if (sigBytes.length !== 64) {
    throw new Error(`Expected 64-byte IEEE P1363 signature, got ${sigBytes.length}`);
  }
  return sigBytes;
}

export async function verifyEs256(
  publicJwk: EcPublicJwk,
  signingInput: string | Uint8Array,
  sigBytes: Uint8Array
): Promise<boolean> {
  const cryptoObj = getCrypto();
  const key = await cryptoObj.subtle.importKey(
    "jwk",
    { kty: "EC", crv: "P-256", x: publicJwk.x, y: publicJwk.y },
    { name: "ECDSA", namedCurve: "P-256" },
    false,
    ["verify"]
  );
  const data =
    typeof signingInput === "string"
      ? new TextEncoder().encode(signingInput)
      : signingInput;
  return cryptoObj.subtle.verify(
    { name: "ECDSA", hash: { name: "SHA-256" } },
    key,
    sigBytes as BufferSource,
    data as BufferSource
  );
}

export function generateRandomNonceBase64Url(byteLength = 12): string {
  const cryptoObj = getCrypto();
  const bytes = new Uint8Array(byteLength);
  cryptoObj.getRandomValues(bytes);
  return `n-${bytesToBase64Url(bytes)}`;
}

/**
 * Phase 4C: Submits an OID4VP `response_mode=direct_post` form body.
 * Tries direct browser `fetch(responseUri)` first; if blocked by CORS/network error
 * and `allowRelay === true`, relays through `/api/vc/direct-post`.
 */
export async function submitOid4vpDirectPost(
  responseUri: string,
  formBody: string,
  { allowRelay = false, relayEndpoint = "/api/vc/direct-post" }: { allowRelay?: boolean; relayEndpoint?: string } = {}
): Promise<Record<string, unknown>> {
  if (typeof globalThis.fetch !== "function") {
    throw new Error("fetch is not available in this environment.");
  }
  try {
    const directRes = await globalThis.fetch(responseUri, {
      method: "POST",
      headers: {
        "content-type": "application/x-www-form-urlencoded",
      },
      body: formBody,
    });
    const text = await directRes.text();
    let redirectUri: string | null = null;
    if (text.trim().startsWith("{")) {
      try {
        const parsed = JSON.parse(text) as { redirect_uri?: unknown };
        if (typeof parsed.redirect_uri === "string") {
          redirectUri = parsed.redirect_uri;
        }
      } catch {
        // ignore
      }
    }
    return {
      status: directRes.status,
      response_uri: responseUri,
      body: text,
      redirect_uri: redirectUri,
      relayed: false,
    };
  } catch (directErr) {
    if (!allowRelay) {
      throw directErr;
    }
    const relayRes = await globalThis.fetch(relayEndpoint, {
      method: "POST",
      headers: {
        "content-type": "application/json",
      },
      body: JSON.stringify({
        response_uri: responseUri,
        form_body: formBody,
      }),
    });
    const relayJson = (await relayRes.json()) as Record<string, unknown>;
    if (!relayRes.ok) {
      throw new Error(
        (typeof relayJson?.error === "string" && relayJson.error) || `OID4VP relay failed (${relayRes.status})`
      );
    }
    return relayJson;
  }
}

/**
 * Phase 4C: W3C Digital Credentials API detection and request helper.
 */
export function isDigitalCredentialsSupported(): boolean {
  return (
    typeof globalThis.navigator !== "undefined" &&
    Boolean(globalThis.navigator.credentials) &&
    typeof globalThis.navigator.credentials.get === "function" &&
    typeof (globalThis as unknown as { DigitalCredential?: unknown }).DigitalCredential !== "undefined"
  );
}

export async function requestDigitalCredential(
  requestObj: unknown,
  protocol = "openid4vp"
): Promise<DigitalCredentialLike> {
  if (
    typeof globalThis.navigator === "undefined" ||
    !globalThis.navigator.credentials ||
    typeof globalThis.navigator.credentials.get !== "function"
  ) {
    throw new Error("W3C Digital Credentials API is not supported in this browser.");
  }
  const cred = (await globalThis.navigator.credentials.get({
    digital: {
      providers: [
        {
          protocol,
          request: requestObj,
        },
      ],
    },
  } as CredentialRequestOptions)) as DigitalCredentialLike | null;
  if (!cred) {
    throw new Error("DigitalCredential request returned null.");
  }
  return cred;
}

/**
 * Phase 4C: Ephemeral ECDH P-256 + AES-256-GCM cross-device QR session helpers.
 * Used when a PC/Web form displays a QR code for a smartphone Wallet/PWA to return
 * an encrypted `.sd-jwt` or `.mdoc` payload over `spot-relay`.
 */
export async function createCrossDeviceVcSession(): Promise<CrossDeviceVcSession> {
  const cryptoObj = getCrypto();
  const keyPair = await cryptoObj.subtle.generateKey(
    { name: "ECDH", namedCurve: "P-256" },
    false,
    ["deriveBits"]
  );
  const publicJwk = await cryptoObj.subtle.exportKey("jwk", keyPair.publicKey);
  return {
    sessionId: generateRandomNonceBase64Url(12),
    nonce: generateRandomNonceBase64Url(16),
    privateKey: keyPair.privateKey,
    publicJwk: {
      kty: "EC",
      crv: "P-256",
      x: publicJwk.x,
      y: publicJwk.y,
    },
  };
}

const CROSS_DEVICE_HKDF_INFO_V2 = new TextEncoder().encode("sorane.vc.cross_device.hkdf.v2");

async function deriveCrossDeviceAesKey(
  cryptoObj: Crypto,
  sharedBits: ArrayBuffer,
  version: number | undefined,
  usage: "encrypt" | "decrypt"
): Promise<CryptoKey> {
  if (version !== undefined && version >= 2) {
    const hkdfKey = await cryptoObj.subtle.importKey(
      "raw",
      sharedBits,
      "HKDF",
      false,
      ["deriveKey"]
    );
    return cryptoObj.subtle.deriveKey(
      {
        name: "HKDF",
        hash: "SHA-256",
        salt: new Uint8Array(32),
        info: CROSS_DEVICE_HKDF_INFO_V2,
      },
      hkdfKey,
      { name: "AES-GCM", length: 256 },
      false,
      [usage]
    );
  }
  return cryptoObj.subtle.importKey(
    "raw",
    sharedBits,
    { name: "AES-GCM" },
    false,
    [usage]
  );
}

export async function encryptCrossDevicePayload(
  recipientPublicJwk: EcPublicJwk,
  plaintext: string | Uint8Array
): Promise<CrossDeviceEnvelope> {
  const cryptoObj = getCrypto();
  const ephemeral = await cryptoObj.subtle.generateKey(
    { name: "ECDH", namedCurve: "P-256" },
    false,
    ["deriveBits"]
  );
  const epkJwk = await cryptoObj.subtle.exportKey("jwk", ephemeral.publicKey);
  const recipientKey = await cryptoObj.subtle.importKey(
    "jwk",
    { kty: "EC", crv: "P-256", x: recipientPublicJwk.x, y: recipientPublicJwk.y },
    { name: "ECDH", namedCurve: "P-256" },
    false,
    []
  );
  const sharedBits = await cryptoObj.subtle.deriveBits(
    { name: "ECDH", public: recipientKey },
    ephemeral.privateKey,
    256
  );
  const aesKey = await deriveCrossDeviceAesKey(cryptoObj, sharedBits, 2, "encrypt");
  const iv = new Uint8Array(12);
  cryptoObj.getRandomValues(iv);
  const ptBytes =
    typeof plaintext === "string" ? new TextEncoder().encode(plaintext) : plaintext;
  const ctBuf = await cryptoObj.subtle.encrypt(
    { name: "AES-GCM", iv },
    aesKey,
    ptBytes as BufferSource
  );
  return {
    v: 2,
    alg: "ECDH-ES+A256GCM",
    epk: { kty: "EC", crv: "P-256", x: epkJwk.x, y: epkJwk.y },
    iv: bytesToBase64Url(iv),
    ct: bytesToBase64Url(new Uint8Array(ctBuf)),
  };
}

export async function decryptCrossDevicePayload(
  recipientPrivateKey: CryptoKey,
  envelope: CrossDeviceEnvelope
): Promise<string> {
  const cryptoObj = getCrypto();
  if (!envelope || envelope.alg !== "ECDH-ES+A256GCM" || !envelope.epk) {
    throw new Error("Unsupported cross-device VC envelope format.");
  }
  const senderKey = await cryptoObj.subtle.importKey(
    "jwk",
    { kty: "EC", crv: "P-256", x: envelope.epk.x, y: envelope.epk.y },
    { name: "ECDH", namedCurve: "P-256" },
    false,
    []
  );
  const sharedBits = await cryptoObj.subtle.deriveBits(
    { name: "ECDH", public: senderKey },
    recipientPrivateKey,
    256
  );
  const aesKey = await deriveCrossDeviceAesKey(cryptoObj, sharedBits, envelope.v, "decrypt");
  const ptBuf = await cryptoObj.subtle.decrypt(
    { name: "AES-GCM", iv: base64UrlToBytes(envelope.iv) },
    aesKey,
    base64UrlToBytes(envelope.ct)
  );
  return new TextDecoder().decode(ptBuf);
}

/**
 * Builds a Spot/OID4VP cross-device QR session URI containing the ephemeral
 * ECDH P-256 public JWK (`epk`) and one-time `nonce`, plus optional `tenant_id`
 * and `relay` for `spot-relay` cross-device polling.
 */
export function buildCrossDeviceQrUri(
  session: Pick<CrossDeviceVcSession, "sessionId" | "nonce" | "publicJwk">,
  origin = "https://docs.sorane.dev",
  relayInfo: CrossDeviceRelayInfo | null = null
): string {
  const base = origin.replace(/\/+$/g, "");
  const epkParam = encodeURIComponent(JSON.stringify(session.publicJwk));
  let uri = `${base}/spot/?vc_session=${encodeURIComponent(session.sessionId)}&nonce=${encodeURIComponent(session.nonce)}&epk=${epkParam}`;
  if (relayInfo && relayInfo.tenantId) {
    uri += `&tenant_id=${encodeURIComponent(relayInfo.tenantId)}`;
  }
  if (relayInfo && relayInfo.relayBase) {
    uri += `&relay=${encodeURIComponent(relayInfo.relayBase)}`;
  }
  return uri;
}

/**
 * Polls `/api/relay/v1/inbox` once using Spot signature auth and attempts to
 * decrypt any incoming `ECDH-ES+A256GCM` envelope for `session`.
 */
export async function pollCrossDeviceRelayOnce({
  relayBase,
  tenantId,
  signingKey,
  session,
  since = 0,
  fetchImpl = globalThis.fetch,
}: {
  relayBase: string;
  tenantId: string;
  signingKey: Parameters<typeof import("./spot/relay-auth.js").signSpotRequest>[0];
  session: CrossDeviceVcSession;
  since?: number;
  fetchImpl?: typeof fetch;
}): Promise<{ found: true; credentialText: string; nextSince: number } | { found: false; nextSince: number }> {
  if (typeof fetchImpl !== "function") {
    throw new Error("fetch is not available.");
  }
  const { signSpotRequest } = await import("./spot/relay-auth.js");
  const base = relayBase.replace(/\/+$/g, "");
  const pathAndQuery = `/api/relay/v1/inbox?tenant_id=${encodeURIComponent(tenantId)}&since=${encodeURIComponent(String(since))}`;
  const headers = await signSpotRequest(signingKey, "GET", pathAndQuery, null);
  const res = await fetchImpl(`${base}${pathAndQuery}`, { method: "GET", headers });
  if (!res.ok) {
    throw new Error(`Spot relay inbox returned HTTP ${res.status}`);
  }
  const data = (await res.json()) as { items?: Array<{ received_at?: unknown; envelope?: unknown }> };
  const items = Array.isArray(data?.items) ? data.items : [];
  let nextSince = since;
  for (const item of items) {
    if (typeof item?.received_at === "number" && item.received_at >= nextSince) {
      nextSince = item.received_at + 1;
    }
    const rawEnv = typeof item?.envelope === "string" ? item.envelope.trim() : "";
    if (!rawEnv) continue;
    const jsonText = rawEnv.startsWith("spot1:") ? rawEnv.slice("spot1:".length).trim() : rawEnv;
    if (!jsonText.startsWith("{")) continue;
    try {
      const parsed = JSON.parse(jsonText) as { payload?: CrossDeviceEnvelope } & Partial<CrossDeviceEnvelope>;
      const envelope = (parsed?.payload && parsed.payload.alg === "ECDH-ES+A256GCM" ? parsed.payload : parsed) as CrossDeviceEnvelope;
      if (envelope?.alg === "ECDH-ES+A256GCM") {
        const credentialText = await decryptCrossDevicePayload(session.privateKey, envelope);
        return { found: true, credentialText, nextSince };
      }
    } catch {
      // Ignore envelopes not encrypted for this ephemeral session key.
    }
  }
  return { found: false, nextSince };
}

/**
 * Opens a lightweight browser modal for importing a VC (`.sd-jwt` / `.mdoc`)
 * from a smartphone Wallet/PWA (via QR code + `spot-relay` polling, ECDH+AES-GCM
 * encrypted envelope, or Digital Credentials API) and hydrating it into the Web Vault.
 */
export async function openCrossDeviceVcModal({
  onImportCredential,
  relayBase,
  pollIntervalMs = 2000,
}: {
  onImportCredential?: (relPath: string, credentialText: string) => Promise<void> | void;
  relayBase?: string;
  pollIntervalMs?: number;
} = {}): Promise<{ sessionId: string; tenantId: string; qrUri: string }> {
  if (typeof document === "undefined") {
    throw new Error("DOM document is not available.");
  }
  const existing = document.getElementById("sorane-vc-import-modal");
  if (existing) existing.remove();

  const session = await createCrossDeviceVcSession();
  const origin =
    typeof window !== "undefined" && window.location ? window.location.origin : "https://docs.sorane.dev";
  const effectiveRelayBase = (relayBase || origin).replace(/\/+$/g, "");

  let signingKey: Parameters<typeof import("./spot/relay-auth.js").signSpotRequest>[0] | null = null;
  let tenantId = "";
  try {
    const { generateSpotSigningKey, spotTenantIdForKey } = await import("./spot/relay-auth.js");
    signingKey = await generateSpotSigningKey("ES256");
    tenantId = await spotTenantIdForKey(signingKey);
  } catch {
    // Fallback to manual paste / DC API if relay-auth cannot initialize.
  }

  const qrUri = buildCrossDeviceQrUri(
    session,
    origin,
    tenantId ? { tenantId, relayBase: effectiveRelayBase } : null
  );

  const overlay = document.createElement("div");
  overlay.id = "sorane-vc-import-modal";
  overlay.style.cssText =
    "position:fixed;inset:0;z-index:20000;background:rgba(15,23,42,.55);display:flex;align-items:center;justify-content:center;font:13px/1.5 system-ui,sans-serif;";

  const card = document.createElement("div");
  card.style.cssText =
    "background:#fff;color:#0f172a;border-radius:10px;padding:18px;width:min(480px,92vw);max-height:92vh;overflow:auto;box-shadow:0 16px 40px rgba(15,23,42,.28);display:flex;flex-direction:column;gap:10px;";

  card.innerHTML = `
    <div style="display:flex;justify-content:space-between;align-items:center;">
      <strong style="font-size:14px;">📱 スマホ / Wallet から VC を取り込む</strong>
      <button type="button" data-close style="border:0;background:transparent;font-size:16px;cursor:pointer;">✕</button>
    </div>
    <div style="font-size:12px;color:#475569;">
      1) QR コードをスマホで読み取る（<code>spot-relay</code> 自動ポーリング）、2) W3C Digital Credentials API、3) 暗号化封筒の手動貼り付けに対応しています。
    </div>
    <div data-qr-box style="display:flex;justify-content:center;padding:8px;background:#f8fafc;border:1px solid #e2e8f0;border-radius:8px;min-height:140px;align-items:center;color:#64748b;font-size:12px;">
      QR コードを生成中…
    </div>
    <div style="display:flex;gap:8px;flex-wrap:wrap;">
      <button type="button" data-dcapi style="padding:6px 10px;border-radius:6px;border:1px solid #cbd5e1;background:#f8fafc;cursor:pointer;">
        W3C Digital Credentials API で取得
      </button>
      <button type="button" data-copy-uri style="padding:6px 10px;border-radius:6px;border:1px solid #cbd5e1;background:#f8fafc;cursor:pointer;">
        セッション URI をコピー
      </button>
      <button type="button" data-toggle-poll style="padding:6px 10px;border-radius:6px;border:1px solid #cbd5e1;background:#f8fafc;cursor:pointer;">
        ポーリング停止
      </button>
    </div>
    <input type="text" readonly value="${qrUri.replace(/"/g, "&quot;")}" style="width:100%;padding:6px;border:1px solid #cbd5e1;border-radius:6px;font:11px monospace;color:#334155;" />
    <label style="font-size:12px;font-weight:600;">暗号化封筒 JSON（ECDH-ES+A256GCM）または .sd-jwt を貼り付け:</label>
    <textarea data-payload rows="4" placeholder='{"v":1,"alg":"ECDH-ES+A256GCM",...} または eyJ...~.sd-jwt' style="width:100%;padding:6px;border:1px solid #cbd5e1;border-radius:6px;font:11px monospace;"></textarea>
    <div data-status style="font-size:12px;color:#0f766e;min-height:18px;"></div>
    <label style="display:flex;align-items:center;gap:6px;font-size:12px;color:#334155;">
      <input type="checkbox" data-bind-alias />
      取り込み後に暗号化配送の DID エイリアス確認モーダルを開く
    </label>
    <div style="display:flex;justify-content:flex-end;gap:8px;">
      <button type="button" data-close style="padding:6px 12px;border-radius:6px;border:1px solid #cbd5e1;background:#fff;cursor:pointer;">閉じる</button>
      <button type="button" data-import style="padding:6px 12px;border-radius:6px;border:0;background:#1a5fd6;color:#fff;cursor:pointer;">復号して Vault に取込</button>
    </div>
  `;

  overlay.appendChild(card);
  document.body.appendChild(overlay);

  const qrBoxEl = card.querySelector<HTMLDivElement>("[data-qr-box]")!;
  const statusEl = card.querySelector<HTMLDivElement>("[data-status]")!;
  const payloadEl = card.querySelector<HTMLTextAreaElement>("[data-payload]")!;
  const bindAliasEl = card.querySelector<HTMLInputElement>("[data-bind-alias]");
  const togglePollBtn = card.querySelector<HTMLButtonElement>("[data-toggle-poll]")!;

  import("./spot/qr.js")
    .then(({ renderQrSvg }) => {
      const svg = renderQrSvg(qrUri, 2);
      qrBoxEl.innerHTML = svg;
      const svgEl = qrBoxEl.querySelector("svg");
      if (svgEl) {
        svgEl.style.width = "180px";
        svgEl.style.height = "180px";
      }
    })
    .catch(() => {
      qrBoxEl.textContent = "QR コード描画モジュールを読み込めませんでした。下のセッション URI をご使用ください。";
    });

  let closed = false;
  let polling = Boolean(signingKey && tenantId);
  let pollTimer: ReturnType<typeof setTimeout> | null = null;
  let since = 0;

  const stopPolling = () => {
    polling = false;
    if (pollTimer) {
      clearTimeout(pollTimer);
      pollTimer = null;
    }
    if (togglePollBtn) {
      togglePollBtn.textContent = "ポーリング再開";
    }
  };

  const closeAll = () => {
    closed = true;
    stopPolling();
    overlay.remove();
  };
  card.querySelectorAll("[data-close]").forEach((btn) => btn.addEventListener("click", closeAll));

  const importCredentialText = async (credentialText: string) => {
    const stamp = new Date().toISOString().replace(/[:.]/g, "-");
    const relPath = `credentials/mobile-${stamp}.sd-jwt`;
    if (typeof onImportCredential === "function") {
      await onImportCredential(relPath, credentialText);
    } else if (typeof window !== "undefined") {
      if (typeof window.ibisOfficeHydrateWebVaultFile === "function") {
        window.ibisOfficeHydrateWebVaultFile(relPath, credentialText);
      }
      if (typeof (window as unknown as { soranePersistWebVaultFile?: (p: string, b: Uint8Array) => void }).soranePersistWebVaultFile === "function") {
        (window as unknown as { soranePersistWebVaultFile: (p: string, b: Uint8Array) => void }).soranePersistWebVaultFile(
          relPath,
          new TextEncoder().encode(credentialText),
        );
      }
    }
    if (typeof window !== "undefined") {
      window.dispatchEvent(new CustomEvent("sorane:vc-imported", {
        detail: { relPath, credentialText },
      }));
    }
    statusEl.style.color = "#0f766e";
    statusEl.textContent = `取り込み完了: ${relPath}`;
    const shouldOpenAlias = Boolean(bindAliasEl && bindAliasEl.checked);
    setTimeout(() => {
      closeAll();
      if (shouldOpenAlias && typeof window !== "undefined" && window.soraneDelivery?.openReconcileDeliveryModal) {
        window.soraneDelivery.openReconcileDeliveryModal({});
      }
    }, 700);
  };

  const runPoll = async () => {
    if (closed || !polling || !signingKey || !tenantId) return;
    try {
      const outcome = await pollCrossDeviceRelayOnce({
        relayBase: effectiveRelayBase,
        tenantId,
        signingKey,
        session,
        since,
      });
      if (closed || !polling) return;
      since = outcome.nextSince;
      if (outcome.found) {
        stopPolling();
        payloadEl.value = outcome.credentialText;
        statusEl.style.color = "#0f766e";
        statusEl.textContent = "スマホからの暗号化 VC を受信・復号しました。";
        await importCredentialText(outcome.credentialText);
        return;
      }
      statusEl.style.color = "#475569";
      statusEl.textContent = `spot-relay 待機中 (${tenantId.slice(0, 14)}…)`;
    } catch {
      // Keep polling on transient network errors.
    }
    if (!closed && polling) {
      pollTimer = setTimeout(runPoll, pollIntervalMs);
    }
  };

  if (polling) {
    pollTimer = setTimeout(runPoll, 500);
  } else {
    togglePollBtn.disabled = true;
    togglePollBtn.textContent = "ポーリング不可";
  }

  togglePollBtn.addEventListener("click", () => {
    if (polling) {
      stopPolling();
      statusEl.style.color = "#475569";
      statusEl.textContent = "ポーリングを停止しました。";
    } else if (signingKey && tenantId) {
      polling = true;
      togglePollBtn.textContent = "ポーリング停止";
      void runPoll();
    }
  });

  const dcBtn = card.querySelector<HTMLButtonElement>("[data-dcapi]")!;
  if (!isDigitalCredentialsSupported()) {
    dcBtn.disabled = true;
    dcBtn.title = "このブラウザは W3C Digital Credentials API に未対応です";
  } else {
    dcBtn.addEventListener("click", async () => {
      try {
        statusEl.style.color = "#0f766e";
        statusEl.textContent = "Wallet からの応答を待機中…";
        const cred = await requestDigitalCredential({ nonce: session.nonce });
        const raw = typeof cred.data === "string" ? cred.data : JSON.stringify(cred.data ?? cred);
        payloadEl.value = raw;
        statusEl.textContent = "Digital Credentials API から取得しました。";
      } catch (err) {
        statusEl.style.color = "#b91c1c";
        statusEl.textContent = err instanceof Error ? err.message : String(err);
      }
    });
  }

  card.querySelector<HTMLButtonElement>("[data-copy-uri]")?.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(qrUri);
      statusEl.style.color = "#0f766e";
      statusEl.textContent = "セッション URI をコピーしました。";
    } catch {
      statusEl.style.color = "#b91c1c";
      statusEl.textContent = "クリップボードへのコピーに失敗しました。";
    }
  });

  card.querySelector<HTMLButtonElement>("[data-import]")?.addEventListener("click", async () => {
    try {
      const rawInput = payloadEl.value.trim();
      if (!rawInput) {
        throw new Error("封筒 JSON または .sd-jwt を入力してください。");
      }
      let credentialText = rawInput;
      if (rawInput.startsWith("{")) {
        const envelope = JSON.parse(rawInput) as CrossDeviceEnvelope;
        credentialText = await decryptCrossDevicePayload(session.privateKey, envelope);
      }
      await importCredentialText(credentialText);
    } catch (err) {
      statusEl.style.color = "#b91c1c";
      statusEl.textContent = err instanceof Error ? err.message : String(err);
    }
  });

  return { sessionId: session.sessionId, tenantId, qrUri };
}

// Install browser global bridges for WASM (`ibis-office-shell::vc_transport::wasm`).
const SHA256_DIGEST_INFO_PREFIX = new Uint8Array([
  0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04,
  0x02, 0x01, 0x05, 0x00, 0x04, 0x20,
]);

export async function computeP256JwkThumbprintFull(publicJwk: EcPublicJwk): Promise<string> {
  const cryptoObj = getCrypto();
  if (!publicJwk || publicJwk.kty !== "EC" || publicJwk.crv !== "P-256") {
    throw new Error("Expected an EC P-256 public JWK.");
  }
  const canonical = JSON.stringify({
    crv: "P-256",
    kty: "EC",
    x: publicJwk.x,
    y: publicJwk.y,
  });
  const digest = await cryptoObj.subtle.digest(
    "SHA-256",
    new TextEncoder().encode(canonical)
  );
  return bytesToBase64Url(new Uint8Array(digest));
}

export async function buildHolderPasskeyBindingPayload({
  holderPublicJwk,
  passkeyRpId,
  passkeyCredentialId,
  passkeyPublicJwk,
  issuedAt = Math.floor(Date.now() / 1000),
  nonce = generateRandomNonceBase64Url(16),
}: {
  holderPublicJwk: EcPublicJwk;
  passkeyRpId: string;
  passkeyCredentialId: string;
  passkeyPublicJwk: EcPublicJwk;
  issuedAt?: number;
  nonce?: string;
}) {
  const holderJwkThumbprint = await computeP256JwkThumbprintFull(holderPublicJwk);
  const canonicalPayload = {
    holder_jwk_thumbprint: holderJwkThumbprint,
    issued_at: issuedAt,
    nonce,
    passkey: {
      credential_id: passkeyCredentialId,
      public_jwk: {
        crv: passkeyPublicJwk.crv,
        kty: passkeyPublicJwk.kty,
        x: passkeyPublicJwk.x,
        y: passkeyPublicJwk.y,
      },
      rp_id: passkeyRpId,
    },
    purpose: "jpki-holder-passkey-binding",
  };
  const canonicalJson = JSON.stringify(canonicalPayload);
  const hash = new Uint8Array(
    await getCrypto().subtle.digest("SHA-256", new TextEncoder().encode(canonicalJson))
  );
  const digestInfo = new Uint8Array(SHA256_DIGEST_INFO_PREFIX.length + hash.length);
  digestInfo.set(SHA256_DIGEST_INFO_PREFIX, 0);
  digestInfo.set(hash, SHA256_DIGEST_INFO_PREFIX.length);
  return {
    payload: canonicalPayload,
    canonicalJson,
    digestInfoBase64Url: bytesToBase64Url(digestInfo),
  };
}

export async function createPasskeyForHolderBinding({
  rpId = typeof window !== "undefined" ? window.location.hostname : "localhost",
  rpName = "ibisOffice",
  userName = "mynumber-holder",
  userDisplayName = "My Number Card Holder",
}: {
  rpId?: string;
  rpName?: string;
  userName?: string;
  userDisplayName?: string;
} = {}) {
  if (
    typeof globalThis.navigator === "undefined" ||
    !globalThis.navigator.credentials ||
    typeof globalThis.navigator.credentials.create !== "function"
  ) {
    throw new Error("WebAuthn Passkey creation is not supported in this environment.");
  }
  const cryptoObj = getCrypto();
  const challenge = cryptoObj.getRandomValues(new Uint8Array(32));
  const userId = cryptoObj.getRandomValues(new Uint8Array(16));
  const cred = (await globalThis.navigator.credentials.create({
    publicKey: {
      challenge,
      rp: { id: rpId, name: rpName },
      user: { id: userId, name: userName, displayName: userDisplayName },
      pubKeyCredParams: [{ type: "public-key", alg: -7 }],
      authenticatorSelection: {
        residentKey: "preferred",
        userVerification: "required",
      },
      timeout: 60000,
    },
  })) as PublicKeyCredential | null;
  const response = cred?.response as (AuthenticatorAttestationResponse & { getPublicKey?: () => ArrayBuffer | null }) | undefined;
  if (!cred || !response || typeof response.getPublicKey !== "function") {
    throw new Error("Passkey credential did not return a SPKI public key.");
  }
  const spki = response.getPublicKey();
  if (!spki) {
    throw new Error("Passkey credential returned an empty SPKI public key.");
  }
  const imported = await cryptoObj.subtle.importKey(
    "spki",
    spki,
    { name: "ECDSA", namedCurve: "P-256" },
    true,
    ["verify"]
  );
  const exported = await cryptoObj.subtle.exportKey("jwk", imported);
  const passkeyPublicJwk: EcPublicJwk = {
    crv: exported.crv ?? "P-256",
    kty: exported.kty ?? "EC",
    x: exported.x,
    y: exported.y,
  };
  const passkeyCredentialId = bytesToBase64Url(new Uint8Array(cred.rawId));
  const holderInfo = await getOrCreateKeyInfo("holder");
  const binding = await buildHolderPasskeyBindingPayload({
    holderPublicJwk: holderInfo.publicJwk,
    passkeyRpId: rpId,
    passkeyCredentialId,
    passkeyPublicJwk,
  });
  return {
    rpId,
    credentialId: passkeyCredentialId,
    publicJwk: passkeyPublicJwk,
    holderPublicJwk: holderInfo.publicJwk,
    ...binding,
  };
}

export async function assertPasskeyPossession({
  rpId = typeof window !== "undefined" ? window.location.hostname : "localhost",
  credentialIdB64u,
}: {
  rpId?: string;
  credentialIdB64u?: string;
} = {}) {
  if (
    typeof globalThis.navigator === "undefined" ||
    !globalThis.navigator.credentials ||
    typeof globalThis.navigator.credentials.get !== "function"
  ) {
    throw new Error("WebAuthn Passkey assertion is not supported in this environment.");
  }
  const challenge = getCrypto().getRandomValues(new Uint8Array(32));
  const allowCredentials: PublicKeyCredentialDescriptor[] | undefined = credentialIdB64u
    ? [{ type: "public-key", id: base64UrlToBytes(credentialIdB64u) }]
    : undefined;
  const assertion = (await globalThis.navigator.credentials.get({
    publicKey: {
      challenge,
      rpId,
      allowCredentials,
      userVerification: "required",
      timeout: 60000,
    },
  })) as PublicKeyCredential | null;
  if (!assertion) {
    throw new Error("Passkey assertion returned null.");
  }
  const assertionResponse = assertion.response as AuthenticatorAssertionResponse;
  return {
    credentialId: bytesToBase64Url(new Uint8Array(assertion.rawId)),
    authenticatorData: bytesToBase64Url(new Uint8Array(assertionResponse.authenticatorData)),
    clientDataJSON: bytesToBase64Url(new Uint8Array(assertionResponse.clientDataJSON)),
    signature: bytesToBase64Url(new Uint8Array(assertionResponse.signature)),
  };
}

if (typeof window !== "undefined") {
  window.soraneVcKeystore = {
    computeJwkThumbprintShort,
    computeP256JwkThumbprintFull,
    buildHolderPasskeyBindingPayload,
    createPasskeyForHolderBinding,
    assertPasskeyPossession,
    generateNonExtractableEs256Key,
    getOrCreateKeyInfo,
    getKeyInfo,
    clearKey,
    signEs256,
    verifyEs256,
    generateRandomNonceBase64Url,
    bytesToBase64Url,
    base64UrlToBytes,
    submitOid4vpDirectPost,
    isDigitalCredentialsSupported,
    requestDigitalCredential,
    createCrossDeviceVcSession,
    encryptCrossDevicePayload,
    decryptCrossDevicePayload,
    buildCrossDeviceQrUri,
    openCrossDeviceVcModal,
  };

  window.ibisOfficeWebCryptoHolderInfo = async () => {
    const info = await getOrCreateKeyInfo("holder");
    return JSON.stringify(info);
  };

  window.ibisOfficeWebCryptoSignHolder = async (signingInput: string | Uint8Array) => {
    const sig = await signEs256("holder", signingInput);
    return bytesToBase64Url(sig);
  };

  window.ibisOfficeOid4vpDirectPost = async (responseUri: string, formBody: string, allowRelay = true) => {
    const outcome = await submitOid4vpDirectPost(responseUri, formBody, { allowRelay });
    return JSON.stringify(outcome);
  };

  window.ibisOfficeRequestDigitalCredential = async (requestJson: string | Record<string, unknown>, protocol = "openid4vp") => {
    const parsed = typeof requestJson === "string" ? JSON.parse(requestJson) : requestJson;
    const cred = await requestDigitalCredential(parsed, protocol);
    return JSON.stringify({ protocol: cred.protocol || protocol, data: cred.data ?? cred });
  };

  window.ibisOfficeOpenCrossDeviceVcModal = async () => {
    const res = await openCrossDeviceVcModal();
    return JSON.stringify(res);
  };

  window.ibisOfficeCreatePasskeyBinding = async (optionsJson?: string) => {
    const opts = optionsJson ? JSON.parse(optionsJson) : {};
    const res = await createPasskeyForHolderBinding(opts);
    return JSON.stringify(res);
  };
}
