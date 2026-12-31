// SPDX-License-Identifier: AGPL-3.0-only
// Prefer a verified single Brotli asset; retain the split path as a fallback.
interface BrAsset { size: number; sha256: string; sha384?: string }
interface Chunk { file: string; size: number; sha256: string; sha384?: string; br?: BrAsset }
interface Manifest { size: number; sha256: string; sha384?: string; chunks: Chunk[]; single?: BrAsset }

export type ManifestSignatureAlgorithm = 'Ed25519' | 'ML-DSA-65' | 'ML-DSA-87';

export interface TrustedManifestPublicKey {
  readonly keyId?: string;
  readonly alg: ManifestSignatureAlgorithm;
  /** Base64-encoded SPKI DER public key. */
  readonly publicKeySpkiB64: string;
}

export interface ManifestSignatureEntry {
  readonly alg: ManifestSignatureAlgorithm;
  readonly key_id: string;
  readonly public_key_spki_b64: string;
  readonly signature_b64: string;
}

export interface ManifestSignatureEnvelope {
  readonly schema: 'sorane-viewer-signature/1';
  readonly manifest_schema: 'sorane-viewer-manifest/1';
  readonly manifest_sha384: string;
  readonly signed_at: string;
  readonly signatures: readonly ManifestSignatureEntry[];
}

export interface LoadWasmOptions {
  readonly expectedManifestSha384?: string;
  readonly trustedPublicKeys?: readonly TrustedManifestPublicKey[];
  readonly signatureUrl?: URL;
  readonly requireSha384?: boolean;
  readonly customVerify?: (
    alg: string,
    payload: Uint8Array,
    signature: Uint8Array,
    publicKeySpkiDer: Uint8Array,
  ) => boolean | Promise<boolean>;
}

const SHA384_SRI_RE = /^sha384-[A-Za-z0-9+/]{64}$/;
const VIEWER_SIGNATURE_SCHEMA = 'sorane-viewer-signature/1';
const VIEWER_MANIFEST_SCHEMA = 'sorane-viewer-manifest/1';
const SUPPORTED_SIG_ALGS = new Set<string>(['Ed25519', 'ML-DSA-65', 'ML-DSA-87']);

function bytesToBase64(bytes: Uint8Array): string {
  let binary = '';
  const step = 0x8000;
  for (let i = 0; i < bytes.length; i += step) {
    binary += String.fromCharCode(...bytes.subarray(i, i + step));
  }
  return btoa(binary);
}

function base64ToBytes(b64: string): Uint8Array<ArrayBuffer> {
  const binary = atob(b64.replace(/\s+/g, ''));
  const out = new Uint8Array(new ArrayBuffer(binary.length));
  for (let i = 0; i < binary.length; i += 1) {
    out[i] = binary.charCodeAt(i);
  }
  return out;
}

function constantTimeBytesEqual(a: Uint8Array, b: Uint8Array): boolean {
  if (a.byteLength !== b.byteLength) return false;
  let diff = 0;
  for (let i = 0; i < a.byteLength; i += 1) {
    diff |= a[i]! ^ b[i]!;
  }
  return diff === 0;
}

export interface WasmLoadAttestation {
  manifestSha384?: string;
  wasmSha256: string;
  wasmSha384?: string;
}

async function sha256(bytes: Uint8Array): Promise<string> {
  const digest = await crypto.subtle.digest('SHA-256', bytes as Uint8Array<ArrayBuffer>);
  return Array.from(new Uint8Array(digest), byte => byte.toString(16).padStart(2, '0')).join('');
}

async function sha384Sri(bytes: Uint8Array): Promise<string | undefined> {
  if (!globalThis.crypto?.subtle) return undefined;
  return computeSha384Sri(bytes);
}

export async function computeSha384Sri(bytes: Uint8Array): Promise<string> {
  const digest = await crypto.subtle.digest('SHA-384', bytes as Uint8Array<ArrayBuffer>);
  return `sha384-${bytesToBase64(new Uint8Array(digest))}`;
}

export async function verifyManifestSignature(
  manifestBytes: Uint8Array,
  rawEnvelope: unknown,
  trustedPublicKeys: readonly TrustedManifestPublicKey[],
  customVerify?: LoadWasmOptions['customVerify'],
): Promise<ReadonlyArray<{ alg: ManifestSignatureAlgorithm; keyId: string }>> {
  if (!trustedPublicKeys.length) {
    throw new Error('No trusted public keys provided for Wasm manifest signature verification');
  }
  if (!rawEnvelope || typeof rawEnvelope !== 'object') {
    throw new Error('Invalid Wasm manifest signature envelope');
  }
  const env = rawEnvelope as Partial<ManifestSignatureEnvelope>;
  const actualSri = await computeSha384Sri(manifestBytes);
  if (env.schema !== VIEWER_SIGNATURE_SCHEMA || env.manifest_schema !== VIEWER_MANIFEST_SCHEMA) {
    throw new Error('Unsupported Wasm manifest signature schema');
  }
  if (typeof env.manifest_sha384 !== 'string' || !SHA384_SRI_RE.test(env.manifest_sha384) || env.manifest_sha384 !== actualSri) {
    throw new Error('Wasm manifest signature SHA-384 mismatch');
  }
  if (!Array.isArray(env.signatures) || env.signatures.length === 0) {
    throw new Error('Wasm manifest signature envelope contains no signatures');
  }
  const prefix = new TextEncoder().encode(`${VIEWER_SIGNATURE_SCHEMA}\n${actualSri}\n`);
  const payload = new Uint8Array(new ArrayBuffer(prefix.byteLength + manifestBytes.byteLength));
  payload.set(prefix, 0);
  payload.set(manifestBytes, prefix.byteLength);

  const verified: Array<{ alg: ManifestSignatureAlgorithm; keyId: string }> = [];
  for (const entry of env.signatures) {
    if (!entry || typeof entry !== 'object' || !SUPPORTED_SIG_ALGS.has(entry.alg)) continue;
    if (typeof entry.key_id !== 'string' || typeof entry.public_key_spki_b64 !== 'string' || typeof entry.signature_b64 !== 'string') continue;
    const envSpki = base64ToBytes(entry.public_key_spki_b64);
    const matched = trustedPublicKeys.find((tk) => {
      if (tk.alg !== entry.alg) return false;
      if (tk.keyId !== undefined && tk.keyId !== entry.key_id) return false;
      return constantTimeBytesEqual(base64ToBytes(tk.publicKeySpkiB64), envSpki);
    });
    if (!matched) continue;
    const sigBytes = base64ToBytes(entry.signature_b64);
    let ok = false;
    if (customVerify && entry.alg !== 'Ed25519') {
      ok = await customVerify(entry.alg, payload, sigBytes, envSpki);
    } else if (entry.alg === 'Ed25519') {
      const cryptoKey = await crypto.subtle.importKey('spki', envSpki, { name: 'Ed25519' }, false, ['verify']);
      ok = await crypto.subtle.verify({ name: 'Ed25519' }, cryptoKey, sigBytes, payload);
    } else if (customVerify) {
      ok = await customVerify(entry.alg, payload, sigBytes, envSpki);
    } else {
      throw new Error(`No verifier available for manifest signature algorithm ${entry.alg}`);
    }
    if (!ok) {
      throw new Error(`Invalid Wasm manifest signature for key "${entry.key_id}" (${entry.alg})`);
    }
    verified.push({ alg: entry.alg, keyId: entry.key_id });
  }
  if (!verified.length) {
    throw new Error('No Wasm manifest signature matched any pinned trusted public key');
  }
  return verified;
}

/** Read the browser-decoded body into its final buffer and report progress. */
export async function readWasmBytes(response: Response, bytes: Uint8Array<ArrayBuffer>, progress?: (loaded: number, total: number) => void): Promise<Uint8Array<ArrayBuffer>> {
  const size = bytes.byteLength;
  if (!response.body) throw new Error('Empty Wasm response');
  const reader = response.body.getReader();
  let length = 0;
  let finished = false;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) { finished = true; break; }
      if (value.length > size - length) throw new Error(`more than ${size} bytes, the manifest says ${size}`);
      bytes.set(value, length);
      length += value.length;
      progress?.(length, size);
    }
  } finally {
    if (!finished) await reader.cancel().catch(() => undefined);
    reader.releaseLock();
  }
  if (length !== size) throw new Error(`${length} bytes, the manifest says ${size}`);
  return bytes;
}

export async function loadWasm(
  manifestUrl: URL,
  progress: (loaded: number, total: number) => void,
  onVerified?: (attestation: WasmLoadAttestation) => void,
  options?: LoadWasmOptions,
): Promise<Response | WebAssembly.Module> {
  const response = await fetch(manifestUrl);
  if (!response.ok) throw new Error(`Wasm manifest: HTTP ${response.status}`);
  const manifestBytes = new Uint8Array(await response.arrayBuffer());
  const manifestSha384 = await sha384Sri(manifestBytes).catch(() => undefined);
  if (options?.expectedManifestSha384 !== undefined) {
    if (!SHA384_SRI_RE.test(options.expectedManifestSha384)) {
      throw new Error('Invalid expectedManifestSha384 digest');
    }
    const actualManifestSri = await computeSha384Sri(manifestBytes);
    if (actualManifestSri !== options.expectedManifestSha384) {
      throw new Error(`Wasm manifest SHA-384 mismatch (expected ${options.expectedManifestSha384}, got ${actualManifestSri})`);
    }
  }
  if (options?.trustedPublicKeys) {
    const sigUrl = options.signatureUrl ?? new URL(`${manifestUrl.pathname}.sig.json`, manifestUrl);
    const sigRes = await fetch(sigUrl);
    if (!sigRes.ok) throw new Error(`Wasm manifest signature: HTTP ${sigRes.status}`);
    const sigEnv: unknown = await sigRes.json();
    await verifyManifestSignature(manifestBytes, sigEnv, options.trustedPublicKeys, options.customVerify);
  }
  const manifest: Manifest = JSON.parse(new TextDecoder().decode(manifestBytes));
  if (options?.requireSha384 && (typeof manifest.sha384 !== 'string' || !SHA384_SRI_RE.test(manifest.sha384))) {
    throw new Error('Wasm manifest is missing required SHA-384 SRI digest');
  }
  if (!Number.isSafeInteger(manifest.size) || manifest.size <= 0 ||
      !/^[a-f0-9]{64}$/.test(manifest.sha256) ||
      (manifest.sha384 !== undefined && !SHA384_SRI_RE.test(manifest.sha384)) ||
      !Array.isArray(manifest.chunks) || !manifest.chunks.length ||
      manifest.chunks.some(c => !c || !Number.isSafeInteger(c.size) || c.size <= 0 || c.size > 20 * 1024 * 1024 ||
        !/^[a-f0-9]{64}$/.test(c.sha256) ||
        (options?.requireSha384 && (typeof c.sha384 !== 'string' || !SHA384_SRI_RE.test(c.sha384))) ||
        (c.sha384 !== undefined && !SHA384_SRI_RE.test(c.sha384)) ||
        c.file !== `ibis_office_app_bg.${c.sha256}.chunk`) ||
      manifest.chunks.reduce((sum, c) => sum + c.size, 0) !== manifest.size) {
    throw new Error('Invalid Wasm manifest');
  }
  const manifestSha384 = await sha384Sri(manifestBytes).catch(() => undefined);
  const single = manifest.single;
  if (single && Number.isSafeInteger(single.size) && single.size > 0 && single.size <= 25 * 1024 * 1024 && /^[a-f0-9]{64}$/.test(single.sha256)) {
    try {
      const result = await fetch(new URL(`br/${single.sha256}.wasm`, manifestUrl));
      if (!result.ok) throw new Error(`Brotli Wasm: HTTP ${result.status}`);
      if (!result.body) throw new Error('Empty Brotli Wasm response');
      // Compile while the decoded bytes download. Hash them before the module
      // is returned, so a mismatch still falls back to the chunks.
      const hashed = result.clone();
      const source = new Response(result.body, { headers: { 'Content-Type': 'application/wasm' } });
      const compiled = WebAssembly.compileStreaming(source).then(
        (module) => ({ module }),
        (error: unknown) => ({ error }),
      );
      let accepted = false;
      try {
        const bytes = await readWasmBytes(hashed, new Uint8Array(manifest.size), progress);
        if (await sha256(bytes) !== manifest.sha256) throw new Error('Invalid Brotli Wasm digest');
        if (manifest.sha384 && await computeSha384Sri(bytes) !== manifest.sha384) {
          throw new Error('Invalid Brotli Wasm SHA-384 digest');
        }
        const outcome = await compiled;
        accepted = true;
        onVerified?.({
          manifestSha384,
          wasmSha256: manifest.sha256,
          wasmSha384: await sha384Sri(bytes).catch(() => undefined),
        });
        if ('module' in outcome) return outcome.module;
        try {
          return await WebAssembly.compile(bytes as Uint8Array<ArrayBuffer>);
        } catch {
          throw outcome.error;
        }
      } finally {
        if (!accepted) await source.body?.cancel().catch(() => undefined);
      }
    } catch (error) {
      console.warn('Single Wasm unavailable; falling back to split assets', error);
      progress(0, manifest.size);
    }
  }
  let loaded = 0;
  const combined = new Uint8Array(manifest.size);
  let offset = 0;
  const parts = manifest.chunks.map(chunk => {
    const bytes = combined.subarray(offset, offset + chunk.size);
    offset += chunk.size;
    return { chunk, bytes };
  });
  let nextPart = 0;
  let failed = false;
  async function loadParts(): Promise<void> {
    try {
      while (!failed && nextPart < parts.length) {
        const { chunk, bytes } = parts[nextPart++];
        const verify = async (url: URL) => {
          const result = await fetch(url);
          if (!result.ok) throw new Error(`${chunk.file}: HTTP ${result.status}`);
          await readWasmBytes(result, bytes);
          if (await sha256(bytes) !== chunk.sha256) throw new Error(`Invalid Wasm chunk: ${chunk.file}`);
          if (chunk.sha384 && await computeSha384Sri(bytes) !== chunk.sha384) {
            throw new Error(`Invalid Wasm chunk SHA-384: ${chunk.file}`);
          }
        };
        let compressed = false;
        if (chunk.br && Number.isSafeInteger(chunk.br.size) && chunk.br.size > 0 &&
            chunk.br.size <= 25 * 1024 * 1024 && /^[a-f0-9]{64}$/.test(chunk.br.sha256)) {
          try {
            await verify(new URL(`br/${chunk.br.sha256}.wasm`, manifestUrl));
            compressed = true;
          } catch (error) {
            console.warn(`Compressed chunk unavailable for ${chunk.file}; falling back to raw chunk`, error);
          }
        }
        if (!compressed) await verify(new URL(chunk.file, manifestUrl));
        loaded += bytes.byteLength;
        progress(loaded, manifest.size);
      }
    } catch (error) {
      failed = true;
      throw error;
    }
  }
  await Promise.all(Array.from({ length: Math.min(parts.length, 4) }, loadParts));
  if (await sha256(combined) !== manifest.sha256) throw new Error('Invalid reconstructed Wasm');
  const wasmSha384 = await sha384Sri(combined).catch(() => undefined);
  if (manifest.sha384 && await computeSha384Sri(combined) !== manifest.sha384) {
    throw new Error('Invalid reconstructed Wasm SHA-384');
  }
  onVerified?.({
    manifestSha384,
    wasmSha256: manifest.sha256,
    wasmSha384,
  });
  const body = new ReadableStream<Uint8Array>({
    start(controller) {
      controller.enqueue(combined);
      controller.close();
    },
  });
  return new Response(body, { headers: { 'Content-Type': 'application/wasm' } });
}
