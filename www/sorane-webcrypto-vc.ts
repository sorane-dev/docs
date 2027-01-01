/**
 * Sorane Browser VC Helpers (Cross-Device QR/ECDH, Digital Credentials API, Passkey Binding, PQC JWS verify)
 *
 * Non-extractable ES256 key storage (`ibisoffice-verifiable-credentials`) and direct-to-verifier
 * OID4VP `direct_post` live solely in `www/verifiable-credentials.ts` (`window.ibisOfficeVc*`).
 */

export interface EcPublicJwk {
  kty: string;
  crv: string;
  x?: string;
  y?: string;
  alg?: string;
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
  epk?: EcPublicJwk;
  salt?: string;
  kemCt?: string;
  iv: string;
  ct: string;
}

export interface CrossDevicePqcKemProvider {
  alg: string;
  encapsulate: (recipientPublicKey: Uint8Array) => Promise<{ cipherText: Uint8Array; sharedSecret: Uint8Array }> | { cipherText: Uint8Array; sharedSecret: Uint8Array };
  decapsulate: (cipherText: Uint8Array, recipientPrivateKey: Uint8Array) => Promise<Uint8Array> | Uint8Array;
}

let registeredCrossDevicePqcKem: CrossDevicePqcKemProvider | null = null;

/**
 * Registers an algorithm-agile hybrid PQC KEM provider (e.g. `X-Wing+A256GCM` backed
 * by Rust-WASM or `@noble/post-quantum`) for cross-device VC transport envelopes.
 */
export function registerCrossDevicePqcKemProvider(provider: CrossDevicePqcKemProvider | null): void {
  registeredCrossDevicePqcKem = provider;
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
    ibisOfficeRequestDigitalCredential?: (requestJson: string | Record<string, unknown>, protocol?: string) => Promise<string>;
    ibisOfficeOpenCrossDeviceVcModal?: () => Promise<string>;
    ibisOfficeCreatePasskeyBinding?: (optionsJson?: string) => Promise<string>;
  }
}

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

export type PqcJwsVerifierFn = (
  alg: string,
  pkB64u: string,
  signingInput: string,
  sigB64u: string
) => Promise<boolean> | boolean;

let registeredPqcVerifier: PqcJwsVerifierFn | null = null;

/**
 * Registers a Rust-WASM (e.g. `sorane_verify_pqc_jws`) or custom PQC JWS verifier
 * for `kty: "AKP"` (`ML-DSA-65`, `SLH-DSA-SHA2-128f`, `FN-DSA-512`) keys.
 */
export function registerPqcJwsVerifier(verifier: PqcJwsVerifierFn | null): void {
  registeredPqcVerifier = verifier;
}

export interface AkpPublicJwk {
  kty: "AKP";
  alg: string;
  pub: string;
  kid?: string;
}

/**
 * Algorithm-agile JWS signature verification supporting WebCrypto `EC` (`P-256` / `ES256`)
 * and `AKP` PQC keys delegated to the registered Rust-WASM verifier.
 */
export async function verifyJwsWithPublicJwk(
  publicJwk: EcPublicJwk | AkpPublicJwk | Record<string, unknown>,
  signingInput: string,
  sigBytes: Uint8Array
): Promise<boolean> {
  if (publicJwk && publicJwk.kty === "EC" && publicJwk.crv === "P-256") {
    return verifyEs256(publicJwk as EcPublicJwk, signingInput, sigBytes);
  }
  const akp = publicJwk as Partial<AkpPublicJwk>;
  if (
    akp &&
    akp.kty === "AKP" &&
    typeof akp.alg === "string" &&
    typeof akp.pub === "string"
  ) {
    const wasmFallback =
      registeredPqcVerifier ??
      (typeof globalThis !== "undefined"
        ? (globalThis as unknown as { ibisOffice?: { sorane_verify_pqc_jws?: PqcJwsVerifierFn } }).ibisOffice
            ?.sorane_verify_pqc_jws ?? null
        : null);
    if (!wasmFallback) {
      throw new Error(`No PQC WASM verifier registered for AKP algorithm ${akp.alg}`);
    }
    return Boolean(await wasmFallback(akp.alg, akp.pub, signingInput, bytesToBase64Url(sigBytes)));
  }
  throw new Error(`Unsupported JWK kty/crv: ${String((publicJwk as { kty?: unknown })?.kty)}`);
}

export function generateRandomNonceBase64Url(byteLength = 12): string {
  const cryptoObj = getCrypto();
  const bytes = new Uint8Array(byteLength);
  cryptoObj.getRandomValues(bytes);
  return `n-${bytesToBase64Url(bytes)}`;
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

function crossDeviceAadV3(alg: string, epk: EcPublicJwk | undefined, kemCt: string | undefined): Uint8Array<ArrayBuffer> {
  return new TextEncoder().encode(JSON.stringify({ v: 3, alg, epk: epk ?? null, kemCt: kemCt ?? null })) as Uint8Array<ArrayBuffer>;
}

async function deriveCrossDeviceAesKey(
  cryptoObj: Crypto,
  sharedBits: ArrayBuffer | Uint8Array,
  version: number | undefined,
  usage: "encrypt" | "decrypt",
  salt?: Uint8Array<ArrayBuffer>,
  alg = "ECDH-ES+A256GCM"
): Promise<CryptoKey> {
  const ikm: BufferSource =
    sharedBits instanceof Uint8Array
      ? (new Uint8Array(sharedBits) as Uint8Array<ArrayBuffer>)
      : sharedBits;
  if (version !== undefined && version >= 3) {
    if (!salt || salt.length < 32) {
      throw new Error("Cross-device v3 envelope requires a random salt >= 32 bytes.");
    }
    const hkdfKey = await cryptoObj.subtle.importKey(
      "raw",
      ikm,
      "HKDF",
      false,
      ["deriveKey"]
    );
    return cryptoObj.subtle.deriveKey(
      {
        name: "HKDF",
        hash: "SHA-384",
        salt,
        info: new TextEncoder().encode(`sorane.vc.cross_device.hkdf.v3\0${alg}`),
      },
      hkdfKey,
      { name: "AES-GCM", length: 256 },
      false,
      [usage]
    );
  }
  if (version !== undefined && version >= 2) {
    const hkdfKey = await cryptoObj.subtle.importKey(
      "raw",
      ikm,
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
    ikm,
    { name: "AES-GCM" },
    false,
    [usage]
  );
}

export async function encryptCrossDeviceHybridPayload(
  recipientPublicKey: Uint8Array,
  plaintext: string | Uint8Array,
  alg = "X-Wing+A256GCM"
): Promise<CrossDeviceEnvelope> {
  if (!registeredCrossDevicePqcKem || registeredCrossDevicePqcKem.alg !== alg) {
    throw new Error(`No hybrid PQC KEM provider registered for ${alg}.`);
  }
  const cryptoObj = getCrypto();
  const { cipherText, sharedSecret } = await registeredCrossDevicePqcKem.encapsulate(recipientPublicKey);
  const salt = new Uint8Array(32);
  cryptoObj.getRandomValues(salt);
  const aesKey = await deriveCrossDeviceAesKey(cryptoObj, sharedSecret, 3, "encrypt", salt, alg);
  const iv = new Uint8Array(12);
  cryptoObj.getRandomValues(iv);
  const kemCt = bytesToBase64Url(cipherText);
  const aad = crossDeviceAadV3(alg, undefined, kemCt);
  const ptBytes =
    typeof plaintext === "string" ? new TextEncoder().encode(plaintext) : plaintext;
  const ctBuf = await cryptoObj.subtle.encrypt(
    { name: "AES-GCM", iv, additionalData: aad },
    aesKey,
    ptBytes as BufferSource
  );
  return {
    v: 3,
    alg,
    salt: bytesToBase64Url(salt),
    kemCt,
    iv: bytesToBase64Url(iv),
    ct: bytesToBase64Url(new Uint8Array(ctBuf)),
  };
}

export async function decryptCrossDeviceHybridPayload(
  recipientPrivateKey: Uint8Array,
  envelope: CrossDeviceEnvelope
): Promise<string> {
  if (!envelope || envelope.v !== 3 || !envelope.salt || !envelope.kemCt) {
    throw new Error("Invalid hybrid PQC cross-device VC envelope.");
  }
  if (!registeredCrossDevicePqcKem || registeredCrossDevicePqcKem.alg !== envelope.alg) {
    throw new Error(`No hybrid PQC KEM provider registered for ${envelope.alg}.`);
  }
  const cryptoObj = getCrypto();
  const salt = base64UrlToBytes(envelope.salt);
  const sharedSecret = await registeredCrossDevicePqcKem.decapsulate(
    base64UrlToBytes(envelope.kemCt),
    recipientPrivateKey
  );
  const aesKey = await deriveCrossDeviceAesKey(cryptoObj, sharedSecret, 3, "decrypt", salt, envelope.alg);
  const aad = crossDeviceAadV3(envelope.alg, undefined, envelope.kemCt);
  const ptBuf = await cryptoObj.subtle.decrypt(
    { name: "AES-GCM", iv: base64UrlToBytes(envelope.iv), additionalData: aad },
    aesKey,
    base64UrlToBytes(envelope.ct)
  );
  return new TextDecoder().decode(ptBuf);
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
  const epk: EcPublicJwk = { kty: "EC", crv: "P-256", x: epkJwk.x, y: epkJwk.y };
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
  const salt = new Uint8Array(32);
  cryptoObj.getRandomValues(salt);
  const alg = "ECDH-ES+A256GCM";
  const aesKey = await deriveCrossDeviceAesKey(cryptoObj, sharedBits, 3, "encrypt", salt, alg);
  const iv = new Uint8Array(12);
  cryptoObj.getRandomValues(iv);
  const aad = crossDeviceAadV3(alg, epk, undefined);
  const ptBytes =
    typeof plaintext === "string" ? new TextEncoder().encode(plaintext) : plaintext;
  const ctBuf = await cryptoObj.subtle.encrypt(
    { name: "AES-GCM", iv, additionalData: aad },
    aesKey,
    ptBytes as BufferSource
  );
  return {
    v: 3,
    alg,
    epk,
    salt: bytesToBase64Url(salt),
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
  const salt = envelope.salt ? base64UrlToBytes(envelope.salt) : undefined;
  const aesKey = await deriveCrossDeviceAesKey(cryptoObj, sharedBits, envelope.v, "decrypt", salt, envelope.alg);
  const params: AesGcmParams =
    envelope.v !== undefined && envelope.v >= 3
      ? {
          name: "AES-GCM",
          iv: base64UrlToBytes(envelope.iv),
          additionalData: crossDeviceAadV3(envelope.alg, envelope.epk, undefined),
        }
      : { name: "AES-GCM", iv: base64UrlToBytes(envelope.iv) };
  const ptBuf = await cryptoObj.subtle.decrypt(
    params,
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
  let uri = `${base}/?vc_session=${encodeURIComponent(session.sessionId)}&nonce=${encodeURIComponent(session.nonce)}&epk=${epkParam}`;
  if (relayInfo && relayInfo.tenantId) {
    uri += `&tenant_id=${encodeURIComponent(relayInfo.tenantId)}`;
  }
  if (relayInfo && relayInfo.relayBase) {
    uri += `&relay=${encodeURIComponent(relayInfo.relayBase)}`;
  }
  return uri;
}

/**
 * Opens a lightweight browser modal for importing a VC (`.sd-jwt` / `.mdoc`)
 * from a smartphone Wallet/PWA (via QR code, ECDH+AES-GCM
 * encrypted envelope, or Digital Credentials API) and hydrating it into the Web Vault.
 */
export async function openCrossDeviceVcModal({
  onImportCredential,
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
  const tenantId = "";

  const qrUri = buildCrossDeviceQrUri(session, origin, null);

  const overlay = document.createElement("div");
  overlay.id = "sorane-vc-import-modal";
  overlay.style.cssText =
    "position:fixed;inset:0;z-index:20000;background:rgba(15,23,42,.55);display:flex;align-items:center;justify-content:center;font:13px/1.5 system-ui,sans-serif;";

  const card = document.createElement("div");
  card.style.cssText =
    "background:#fff;color:#0f172a;border-radius:10px;padding:18px;width:min(480px,92vw);max-height:92vh;overflow:auto;box-shadow:0 16px 40px rgba(15,23,42,.28);display:flex;flex-direction:column;gap:10px;";

  const headerRow = document.createElement("div");
  headerRow.style.cssText = "display:flex;justify-content:space-between;align-items:center;";
  const heading = document.createElement("strong");
  heading.style.fontSize = "14px";
  heading.textContent = "📱 スマホ / Wallet から VC を取り込む";
  const closeIconBtn = document.createElement("button");
  closeIconBtn.type = "button";
  closeIconBtn.dataset.close = "";
  closeIconBtn.style.cssText = "border:0;background:transparent;font-size:16px;cursor:pointer;";
  closeIconBtn.textContent = "✕";
  headerRow.append(heading, closeIconBtn);

  const intro = document.createElement("div");
  intro.style.cssText = "font-size:12px;color:#475569;";
  intro.textContent =
    "1) QR コードをスマホで読み取る、2) W3C Digital Credentials API、3) 暗号化封筒の手動貼り付けに対応しています。";

  const qrBoxEl = document.createElement("div");
  qrBoxEl.dataset.qrBox = "";
  qrBoxEl.style.cssText =
    "display:flex;justify-content:center;padding:8px;background:#f8fafc;border:1px solid #e2e8f0;border-radius:8px;min-height:140px;align-items:center;color:#64748b;font-size:12px;";
  qrBoxEl.textContent = "QR コードを生成中…";

  const actionRow = document.createElement("div");
  actionRow.style.cssText = "display:flex;gap:8px;flex-wrap:wrap;";
  const dcapiBtn = document.createElement("button");
  dcapiBtn.type = "button";
  dcapiBtn.dataset.dcapi = "";
  dcapiBtn.style.cssText = "padding:6px 10px;border-radius:6px;border:1px solid #cbd5e1;background:#f8fafc;cursor:pointer;";
  dcapiBtn.textContent = "W3C Digital Credentials API で取得";
  const copyUriBtn = document.createElement("button");
  copyUriBtn.type = "button";
  copyUriBtn.dataset.copyUri = "";
  copyUriBtn.style.cssText = "padding:6px 10px;border-radius:6px;border:1px solid #cbd5e1;background:#f8fafc;cursor:pointer;";
  copyUriBtn.textContent = "セッション URI をコピー";
  actionRow.append(dcapiBtn, copyUriBtn);

  const uriInput = document.createElement("input");
  uriInput.type = "text";
  uriInput.readOnly = true;
  uriInput.value = qrUri;
  uriInput.style.cssText =
    "width:100%;padding:6px;border:1px solid #cbd5e1;border-radius:6px;font:11px monospace;color:#334155;";

  const payloadLabel = document.createElement("label");
  payloadLabel.style.cssText = "font-size:12px;font-weight:600;";
  payloadLabel.textContent = "暗号化封筒 JSON（ECDH-ES+A256GCM）または .sd-jwt を貼り付け:";

  const payloadEl = document.createElement("textarea");
  payloadEl.dataset.payload = "";
  payloadEl.rows = 4;
  payloadEl.placeholder = '{"v":1,"alg":"ECDH-ES+A256GCM",...} または eyJ...~.sd-jwt';
  payloadEl.style.cssText =
    "width:100%;padding:6px;border:1px solid #cbd5e1;border-radius:6px;font:11px monospace;";

  const statusEl = document.createElement("div");
  statusEl.dataset.status = "";
  statusEl.style.cssText = "font-size:12px;color:#0f766e;min-height:18px;";

  const bindAliasLabel = document.createElement("label");
  bindAliasLabel.style.cssText = "display:flex;align-items:center;gap:6px;font-size:12px;color:#334155;";
  const bindAliasEl = document.createElement("input");
  bindAliasEl.type = "checkbox";
  bindAliasEl.dataset.bindAlias = "";
  const bindAliasText = document.createElement("span");
  bindAliasText.textContent = "取り込み後に暗号化配送の DID エイリアス確認モーダルを開く";
  bindAliasLabel.append(bindAliasEl, bindAliasText);

  const footerRow = document.createElement("div");
  footerRow.style.cssText = "display:flex;justify-content:flex-end;gap:8px;";
  const closeFooterBtn = document.createElement("button");
  closeFooterBtn.type = "button";
  closeFooterBtn.dataset.close = "";
  closeFooterBtn.style.cssText = "padding:6px 12px;border-radius:6px;border:1px solid #cbd5e1;background:#fff;cursor:pointer;";
  closeFooterBtn.textContent = "閉じる";
  const importBtn = document.createElement("button");
  importBtn.type = "button";
  importBtn.dataset.import = "";
  importBtn.style.cssText = "padding:6px 12px;border-radius:6px;border:0;background:#1a5fd6;color:#fff;cursor:pointer;";
  importBtn.textContent = "復号して Vault に取込";
  footerRow.append(closeFooterBtn, importBtn);

  card.append(
    headerRow,
    intro,
    qrBoxEl,
    actionRow,
    uriInput,
    payloadLabel,
    payloadEl,
    statusEl,
    bindAliasLabel,
    footerRow,
  );

  overlay.appendChild(card);
  document.body.appendChild(overlay);

  import("./sorane-qr.js")
    .then(({ encodeQrMatrix }) => {
      const quietZone = 2;
      const { size, modules } = encodeQrMatrix(qrUri);
      const total = size + quietZone * 2;
      const svgNs = "http://www.w3.org/2000/svg";
      const svgEl = document.createElementNS(svgNs, "svg");
      svgEl.setAttribute("viewBox", `0 0 ${total} ${total}`);
      svgEl.setAttribute("shape-rendering", "crispEdges");
      svgEl.setAttribute("role", "img");
      svgEl.setAttribute("aria-label", "QR Code");
      svgEl.style.width = "180px";
      svgEl.style.height = "180px";
      const bgRect = document.createElementNS(svgNs, "rect");
      bgRect.setAttribute("width", String(total));
      bgRect.setAttribute("height", String(total));
      bgRect.setAttribute("fill", "#fff");
      const rects: string[] = [];
      for (let r = 0; r < size; r++) {
        for (let c = 0; c < size; c++) {
          if (modules[r * size + c]) {
            rects.push(`M${c + quietZone},${r + quietZone}h1v1h-1z`);
          }
        }
      }
      const pathEl = document.createElementNS(svgNs, "path");
      pathEl.setAttribute("d", rects.join(""));
      pathEl.setAttribute("fill", "#000");
      svgEl.append(bgRect, pathEl);
      qrBoxEl.replaceChildren(svgEl);
    })
    .catch(() => {
      qrBoxEl.textContent = "QR コード描画モジュールを読み込めませんでした。下のセッション URI をご使用ください。";
    });

  const closeAll = () => {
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
  holderPublicJwk,
}: {
  rpId?: string;
  rpName?: string;
  userName?: string;
  userDisplayName?: string;
  holderPublicJwk?: EcPublicJwk;
} = {}) {
  if (
    typeof globalThis.navigator === "undefined" ||
    !globalThis.navigator.credentials ||
    typeof globalThis.navigator.credentials.create !== "function"
  ) {
    throw new Error("WebAuthn Passkey creation is not supported in this environment.");
  }
  let resolvedHolderJwk = holderPublicJwk;
  if (!resolvedHolderJwk) {
    const getInfo = (globalThis as unknown as {
      ibisOfficeVcKeyInfo?: (role: string) => Promise<{ thumbprint: string; publicJwk: string } | null>;
    }).ibisOfficeVcKeyInfo;
    const info = typeof getInfo === "function" ? await getInfo("holder") : null;
    if (!info) {
      throw new Error("Holder key is not configured. Create a holder key first.");
    }
    resolvedHolderJwk = JSON.parse(info.publicJwk) as EcPublicJwk;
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
  const binding = await buildHolderPasskeyBindingPayload({
    holderPublicJwk: resolvedHolderJwk,
    passkeyRpId: rpId,
    passkeyCredentialId,
    passkeyPublicJwk,
  });
  return {
    rpId,
    credentialId: passkeyCredentialId,
    publicJwk: passkeyPublicJwk,
    holderPublicJwk: resolvedHolderJwk,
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
    computeP256JwkThumbprintFull,
    buildHolderPasskeyBindingPayload,
    createPasskeyForHolderBinding,
    assertPasskeyPossession,
    verifyEs256,
    generateRandomNonceBase64Url,
    bytesToBase64Url,
    base64UrlToBytes,
    isDigitalCredentialsSupported,
    requestDigitalCredential,
    createCrossDeviceVcSession,
    encryptCrossDevicePayload,
    decryptCrossDevicePayload,
    buildCrossDeviceQrUri,
    openCrossDeviceVcModal,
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
