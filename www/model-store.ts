// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
// Chunked IndexedDB store for optional ML weights (NDLOCR-Lite v2 ONNX models, etc.)
// with streaming download progress, quota preflight, and WebCrypto SHA-256 verification.

export const MODEL_DB_NAME = 'ibisoffice-models';
export const MODEL_DB_VERSION = 1;
export const MODEL_META_STORE = 'meta';
export const MODEL_CHUNK_STORE = 'chunks';
export const MODEL_CHUNK_BYTES = 4 * 1024 * 1024; // 4 MiB chunks (safe on Safari/iOS IndexedDB)

import {
  ASR_PROXY_PREFIX,
  CORE_ASR_LICENSES,
  CORE_ASR_MODELS,
  CORE_OCR_LICENSES,
  CORE_OCR_MODELS,
  NDL_DIRECT_BASE_URL,
  OCR_PROXY_PREFIX,
  type MlLicenseAssetEntry,
  type MlModelManifestEntry,
} from './ml-models.js';

export {
  ASR_PROXY_PREFIX,
  CORE_ASR_LICENSES,
  CORE_ASR_MODELS,
  CORE_OCR_LICENSES,
  CORE_OCR_MODELS,
  NDL_DIRECT_BASE_URL,
  OCR_PROXY_PREFIX,
  type MlLicenseAssetEntry,
  type MlModelManifestEntry,
};

export type OcrModelSpec = MlModelManifestEntry;

export interface ModelRecordMeta {
  namespace: string;
  file: string;
  size: number;
  chunks: number;
  sha256: string;
  updatedMs: number;
}

interface ModelChunkRecord {
  namespace: string;
  file: string;
  index: number;
  bytes: Uint8Array;
}

export interface ModelStoreIdb {
  open: (name: string, version: number) => IDBOpenDBRequest;
}

export interface StorageEstimatorLike {
  estimate?: () => Promise<{ usage?: number; quota?: number }>;
}

function openModelDb(api: ModelStoreIdb = indexedDB): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const req = api.open(MODEL_DB_NAME, MODEL_DB_VERSION);
    req.onupgradeneeded = () => {
      const db = req.result;
      if (!db.objectStoreNames.contains(MODEL_META_STORE)) {
        db.createObjectStore(MODEL_META_STORE, { keyPath: ['namespace', 'file'] });
      }
      if (!db.objectStoreNames.contains(MODEL_CHUNK_STORE)) {
        db.createObjectStore(MODEL_CHUNK_STORE, { keyPath: ['namespace', 'file', 'index'] });
      }
    };
    req.onerror = () => reject(req.error ?? new Error('Failed to open model IndexedDB'));
    req.onsuccess = () => resolve(req.result);
  });
}

export async function computeDigestHex(
  bytes: Uint8Array,
  alg: 'SHA-256' | 'SHA-384' | 'SHA-512' = 'SHA-256',
  subtle: SubtleCrypto = globalThis.crypto.subtle,
): Promise<string> {
  const view =
    bytes.byteOffset === 0 && bytes.byteLength === bytes.buffer.byteLength
      ? (bytes.buffer as ArrayBuffer)
      : (bytes.slice().buffer as ArrayBuffer);
  const digest = new Uint8Array(await subtle.digest(alg, view));
  let hex = '';
  for (let i = 0; i < digest.length; i++) {
    hex += digest[i].toString(16).padStart(2, '0');
  }
  return hex;
}

export async function computeSha256Hex(
  bytes: Uint8Array,
  subtle: SubtleCrypto = globalThis.crypto.subtle,
): Promise<string> {
  return computeDigestHex(bytes, 'SHA-256', subtle);
}

export async function checkStorageQuota(
  requiredBytes: number,
  storage?: StorageEstimatorLike | null,
): Promise<void> {
  const est = storage ?? (typeof navigator !== 'undefined' ? navigator.storage : undefined);
  if (!est || typeof est.estimate !== 'function') return;
  try {
    const { usage, quota } = await est.estimate();
    if (typeof quota === 'number' && quota > 0 && typeof usage === 'number' && usage >= 0) {
      const available = quota - usage;
      if (available < requiredBytes) {
        const needMb = Math.ceil(requiredBytes / (1024 * 1024));
        const availMb = Math.max(0, Math.floor(available / (1024 * 1024)));
        throw new Error(`Insufficient browser storage quota (need ${needMb} MiB, available ${availMb} MiB)`);
      }
    }
  } catch (err) {
    if (err instanceof Error && err.message.startsWith('Insufficient browser storage quota')) {
      throw err;
    }
  }
}

export async function storeVerifiedModelBytes(
  namespace: string,
  file: string,
  bytes: Uint8Array,
  expectedSha256?: string,
  options: {
    api?: ModelStoreIdb;
    subtle?: SubtleCrypto;
    chunkBytes?: number;
  } = {},
): Promise<ModelRecordMeta> {
  const actualSha256 = await computeSha256Hex(bytes, options.subtle);
  if (expectedSha256) {
    const colon = expectedSha256.indexOf(':');
    const algRaw = colon > 0 ? expectedSha256.slice(0, colon).toLowerCase() : 'sha256';
    const expectedHex = (colon > 0 ? expectedSha256.slice(colon + 1) : expectedSha256).toLowerCase();
    const webCryptoAlg: 'SHA-256' | 'SHA-384' | 'SHA-512' =
      algRaw === 'sha384' ? 'SHA-384' : algRaw === 'sha512' ? 'SHA-512' : 'SHA-256';
    const actualDigest = webCryptoAlg === 'SHA-256'
      ? actualSha256
      : await computeDigestHex(bytes, webCryptoAlg, options.subtle);
    if (actualDigest.toLowerCase() !== expectedHex) {
      throw new Error(`${webCryptoAlg} mismatch for ${file}: expected ${expectedSha256}, got ${actualDigest}`);
    }
  }
  const chunkSize = options.chunkBytes ?? MODEL_CHUNK_BYTES;
  const chunkCount = bytes.byteLength === 0 ? 1 : Math.ceil(bytes.byteLength / chunkSize);
  const db = await openModelDb(options.api);

  // Read any prior meta so stale trailing chunks (if chunk count shrank) are removed cleanly.
  const prevMeta = await new Promise<ModelRecordMeta | undefined>((resolve) => {
    const req = db
      .transaction(MODEL_META_STORE, 'readonly')
      .objectStore(MODEL_META_STORE)
      .get([namespace, file]);
    req.onsuccess = () => resolve(req.result as ModelRecordMeta | undefined);
    req.onerror = () => resolve(undefined);
  });

  const meta: ModelRecordMeta = {
    namespace,
    file,
    size: bytes.byteLength,
    chunks: chunkCount,
    sha256: actualSha256,
    updatedMs: Date.now(),
  };

  await new Promise<void>((resolve, reject) => {
    const tx = db.transaction([MODEL_META_STORE, MODEL_CHUNK_STORE], 'readwrite');
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error ?? new Error(`Failed to persist model ${file} in IndexedDB`));
    const metaStore = tx.objectStore(MODEL_META_STORE);
    const chunkStore = tx.objectStore(MODEL_CHUNK_STORE);
    const prevChunks = prevMeta?.chunks ?? 0;
    for (let i = chunkCount; i < prevChunks; i++) {
      chunkStore.delete([namespace, file, i]);
    }
    for (let i = 0; i < chunkCount; i++) {
      const start = i * chunkSize;
      const end = Math.min(bytes.byteLength, start + chunkSize);
      const slice = new Uint8Array(end - start);
      slice.set(bytes.subarray(start, end));
      const chunkRecord: ModelChunkRecord = {
        namespace,
        file,
        index: i,
        bytes: slice,
      };
      chunkStore.put(chunkRecord);
    }
    metaStore.put(meta);
  });

  return meta;
}

export async function importLocalModel(
  namespace: string,
  specs: readonly MlModelManifestEntry[],
  label: string,
  rawName: string,
  bytes: Uint8Array,
  options: {
    api?: ModelStoreIdb;
    subtle?: SubtleCrypto;
  } = {},
): Promise<ModelRecordMeta> {
  const base = rawName.split(/[\\/]/).pop() ?? rawName;
  const byName = specs.find((spec) => spec.filename === base);
  if (byName) {
    return storeVerifiedModelBytes(namespace, byName.filename, bytes, byName.sha256, options);
  }
  const actualSha256 = await computeSha256Hex(bytes, options.subtle);
  const matched = specs.find(
    (spec) => spec.sha256.toLowerCase() === actualSha256.toLowerCase(),
  );
  if (!matched) {
    throw new Error(
      `Unrecognized ${label} model file or SHA-256 mismatch (${base}, sha256=${actualSha256.slice(0, 12)}…)`,
    );
  }
  return storeVerifiedModelBytes(namespace, matched.filename, bytes, matched.sha256, options);
}

export function importLocalOcrModel(
  rawName: string,
  bytes: Uint8Array,
  options: {
    api?: ModelStoreIdb;
    subtle?: SubtleCrypto;
  } = {},
): Promise<ModelRecordMeta> {
  return importLocalModel('ocr', CORE_OCR_MODELS, 'NDLOCR-Lite v2', rawName, bytes, options);
}

export async function listInstalledModels(
  namespace: string,
  api: ModelStoreIdb = indexedDB,
): Promise<ModelRecordMeta[]> {
  try {
    const db = await openModelDb(api);
    const all = await new Promise<ModelRecordMeta[]>((resolve, reject) => {
      const req = db.transaction(MODEL_META_STORE, 'readonly').objectStore(MODEL_META_STORE).getAll();
      req.onsuccess = () => resolve(Array.isArray(req.result) ? (req.result as ModelRecordMeta[]) : []);
      req.onerror = () => reject(req.error);
    });
    return all.filter((row) => row && row.namespace === namespace && typeof row.file === 'string');
  } catch {
    return [];
  }
}

export async function loadModelBytes(
  namespace: string,
  file: string,
  api: ModelStoreIdb = indexedDB,
): Promise<Uint8Array | null> {
  const db = await openModelDb(api);
  const meta = await new Promise<ModelRecordMeta | undefined>((resolve, reject) => {
    const req = db
      .transaction(MODEL_META_STORE, 'readonly')
      .objectStore(MODEL_META_STORE)
      .get([namespace, file]);
    req.onsuccess = () => resolve(req.result as ModelRecordMeta | undefined);
    req.onerror = () => reject(req.error);
  });
  if (!meta || typeof meta.chunks !== 'number' || meta.chunks <= 0) {
    return null;
  }
  const out = new Uint8Array(meta.size);
  let offset = 0;
  const tx = db.transaction(MODEL_CHUNK_STORE, 'readonly');
  const store = tx.objectStore(MODEL_CHUNK_STORE);
  for (let i = 0; i < meta.chunks; i++) {
    const rec = await new Promise<ModelChunkRecord | undefined>((resolve, reject) => {
      const req = store.get([namespace, file, i]);
      req.onsuccess = () => resolve(req.result as ModelChunkRecord | undefined);
      req.onerror = () => reject(req.error);
    });
    if (!rec || !(rec.bytes instanceof Uint8Array)) {
      return null;
    }
    if (offset + rec.bytes.byteLength > out.byteLength) {
      return null;
    }
    out.set(rec.bytes, offset);
    offset += rec.bytes.byteLength;
  }
  if (offset !== meta.size) {
    return null;
  }
  return out;
}

export async function clearModels(
  namespace: string,
  api: ModelStoreIdb = indexedDB,
): Promise<void> {
  const db = await openModelDb(api);
  const metas = await new Promise<ModelRecordMeta[]>((resolve, reject) => {
    const req = db.transaction(MODEL_META_STORE, 'readonly').objectStore(MODEL_META_STORE).getAll();
    req.onsuccess = () => resolve(Array.isArray(req.result) ? (req.result as ModelRecordMeta[]) : []);
    req.onerror = () => reject(req.error);
  });
  const matching = metas.filter((m) => m && m.namespace === namespace);
  if (matching.length === 0) return;

  await new Promise<void>((resolve, reject) => {
    const tx = db.transaction([MODEL_META_STORE, MODEL_CHUNK_STORE], 'readwrite');
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error ?? new Error('Failed to remove cached models'));
    const metaStore = tx.objectStore(MODEL_META_STORE);
    const chunkStore = tx.objectStore(MODEL_CHUNK_STORE);
    for (const meta of matching) {
      metaStore.delete([namespace, meta.file]);
      for (let i = 0; i < meta.chunks; i++) {
        chunkStore.delete([namespace, meta.file, i]);
      }
    }
  });
}

export interface DownloadModelOptions {
  readonly namespace: string;
  readonly file: string;
  readonly urls: readonly string[];
  readonly expectedSha256?: string;
  readonly approxSizeBytes?: number;
  readonly signal?: AbortSignal;
  readonly onProgress?: (receivedBytes: number, totalBytes: number) => void;
  readonly fetchSource?: typeof fetch;
  readonly api?: ModelStoreIdb;
  readonly subtle?: SubtleCrypto;
  readonly chunkBytes?: number;
}

async function readStreamWithProgress(
  response: Response,
  fallbackTotal: number,
  signal?: AbortSignal,
  onProgress?: (received: number, total: number) => void,
): Promise<Uint8Array> {
  const headerLen = Number(response.headers.get('content-length') ?? '');
  const total = Number.isFinite(headerLen) && headerLen > 0 ? headerLen : fallbackTotal;
  if (!response.body) {
    const buf = new Uint8Array(await response.arrayBuffer());
    onProgress?.(buf.byteLength, total || buf.byteLength);
    return buf;
  }
  const reader = response.body.getReader();
  const parts: Uint8Array[] = [];
  let received = 0;
  try {
    while (true) {
      if (signal?.aborted) {
        await reader.cancel();
        const abortErr = new Error('Model download cancelled');
        abortErr.name = 'AbortError';
        throw abortErr;
      }
      const { done, value } = await reader.read();
      if (done) break;
      if (value && value.byteLength > 0) {
        parts.push(value);
        received += value.byteLength;
        onProgress?.(received, Math.max(total, received));
      }
    }
  } finally {
    reader.releaseLock();
  }
  const merged = new Uint8Array(received);
  let offset = 0;
  for (const part of parts) {
    merged.set(part, offset);
    offset += part.byteLength;
  }
  return merged;
}

export async function downloadAndStoreModel(options: DownloadModelOptions): Promise<ModelRecordMeta> {
  const fetchFn = options.fetchSource ?? fetch;
  let lastError: Error | null = null;
  for (let i = 0; i < options.urls.length; i++) {
    const url = options.urls[i];
    if (options.signal?.aborted) {
      const abortErr = new Error('Model download cancelled');
      abortErr.name = 'AbortError';
      throw abortErr;
    }
    try {
      const response = await fetchFn(url, { signal: options.signal });
      if (!response.ok) {
        await response.body?.cancel();
        // Fall through to fallback URL (e.g. when running on a static dev server without /api/ocr-models/*).
        lastError = new Error(`HTTP ${response.status} from ${url}`);
        continue;
      }
      const bytes = await readStreamWithProgress(
        response,
        options.approxSizeBytes ?? 0,
        options.signal,
        options.onProgress,
      );
      return await storeVerifiedModelBytes(
        options.namespace,
        options.file,
        bytes,
        options.expectedSha256,
        {
          api: options.api,
          subtle: options.subtle,
          chunkBytes: options.chunkBytes,
        },
      );
    } catch (err) {
      if (options.signal?.aborted || (err instanceof Error && err.name === 'AbortError')) {
        throw err;
      }
      lastError = err instanceof Error ? err : new Error(String(err));
    }
  }
  throw lastError ?? new Error(`Failed to download model ${options.file}`);
}

export function buildModelUrls(
  proxyPrefix: string,
  models: readonly MlModelManifestEntry[],
  licenses: readonly MlLicenseAssetEntry[],
  filename: string,
  defaultModelBaseUrl?: string,
  customBaseUrl?: string,
): string[] {
  if (customBaseUrl && customBaseUrl.trim() !== '') {
    const base = customBaseUrl.trim().replace(/\/+$/, '');
    return [`${base}/${filename}`];
  }
  const lic = licenses.find((entry) => entry.filename === filename);
  if (lic) {
    return [`${proxyPrefix}${filename}`, lic.upstreamUrl];
  }
  const spec = models.find((entry) => entry.filename === filename);
  if (spec) {
    return [`${proxyPrefix}${filename}`, spec.directUrl];
  }
  return defaultModelBaseUrl
    ? [`${proxyPrefix}${filename}`, `${defaultModelBaseUrl}/${filename}`]
    : [`${proxyPrefix}${filename}`];
}

export function buildOcrModelUrls(filename: string, customBaseUrl?: string): string[] {
  return buildModelUrls(
    OCR_PROXY_PREFIX,
    CORE_OCR_MODELS,
    CORE_OCR_LICENSES,
    filename,
    NDL_DIRECT_BASE_URL,
    customBaseUrl,
  );
}

export function buildAsrModelUrls(filename: string, customBaseUrl?: string): string[] {
  return buildModelUrls(
    ASR_PROXY_PREFIX,
    CORE_ASR_MODELS,
    CORE_ASR_LICENSES,
    filename,
    undefined,
    customBaseUrl,
  );
}

export async function importLocalAsrModel(
  rawFilename: string,
  bytes: Uint8Array,
  options: { api?: ModelStoreIdb; subtle?: SubtleCrypto } = {},
): Promise<ModelRecordMeta> {
  return importLocalModel('asr', CORE_ASR_MODELS, 'Whisper-tiny', rawFilename, bytes, options);
}
