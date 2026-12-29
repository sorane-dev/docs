// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
// The wasm in pieces (GitHub issue #152): a CDN with a limit on the size of a file serves the wasm as parts that `scripts/web-loader-setup.mjs` made, and
// `loader-manifest.json` lists them. The parts are fetched in parallel (4 at a time), each one is checked (size, and SHA-256 of the bytes as stored when there are two or more) before
// it is used, and they are handed over in order as a stream, so that the browser compiles the wasm while it is still arriving. Without a manifest the
// wasm is the one file it always was (`loadChunkedWasm` answers null and the caller fetches it). Tested in node (www/test/chunked-fetch.test.ts).

import { readWasmBytes } from './wasm-loader.js';

/** One part of a file, as the manifest lists it. */
export interface ManifestChunk {
  name: string;
  /** The size of the stored bytes (after gzip, when the manifest says gzip). */
  size: number;
  /** SHA-256 (hex) of the stored bytes. */
  sha256: string;
}

export interface ManifestFile {
  path: string;
  role: string;
  contentType?: string;
  /** The size and SHA-256 of the whole file, after it is joined and expanded. */
  size: number;
  sha256: string;
  chunks: ManifestChunk[];
}

export interface Manifest {
  schema: number;
  /** The version of the app this manifest was made for. */
  app: string;
  chunkSize: number;
  encoding: 'gzip' | 'none';
  files: ManifestFile[];
  /** The blocks of fonts (stage 2 of GitHub issue #157): see subset-fetch.ts. */
  subsets?: unknown;
}

/** What the loader needs from the browser (replaced in the tests). */
export interface ChunkedEnv {
  fetch: typeof fetch;
  /** `crypto.subtle`: absent where the page is not a secure context (then the parts are checked by size only, with a warning). */
  subtle?: Pick<SubtleCrypto, 'digest'>;
  /** The version of this loader (the build writes it); a manifest of another version is not used. */
  appVersion: string;
  /** Where the manifest and the parts are looked for (the folder of main.js). */
  base: URL;
  /** `?chunk=<MiB>` or `ibisOfficeOptions.chunk`: what the person who serves the page says. The manifest is the truth. */
  chunkArg?: number;
  /** Warnings to the console. */
  warn: (message: string) => void;
  /** Bytes of the stored parts that arrived and were checked, of the total. */
  onProgress?: (loaded: number, total: number) => void;
  /** Parts fetched at once (default 4). */
  concurrency?: number;
  /** Retries of one part after a failure (default 3). */
  retries?: number;
  /** The wait before the first retry, doubled each time (default 500 ms). */
  backoffMs?: number;
  /** `DecompressionStream` (absent in the tests of other kinds). */
  decompress?: (source: ReadableStream<Uint8Array>) => ReadableStream<Uint8Array>;
  /** Optional callback receiving the verified manifest SHA-384 SRI and listed WASM SHA-256 hex digest. */
  onManifestVerified?: (info: { manifestSha384?: string; wasmSha256?: string }) => void;
}

export const MANIFEST_NAME = 'loader-manifest.json';

/** The failure of one part (which one and why), as the status line shows it. */
export class ChunkError extends Error {
  constructor(
    readonly chunk: string,
    reason: string,
  ) {
    super(`${chunk}: ${reason}`);
    this.name = 'ChunkError';
  }
}

function hex(buffer: ArrayBuffer): string {
  return [...new Uint8Array(buffer)].map((b) => b.toString(16).padStart(2, '0')).join('');
}

function base64(buffer: ArrayBuffer): string {
  const bytes = new Uint8Array(buffer);
  let bin = '';
  for (let i = 0; i < bytes.length; i += 0x8000) {
    bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(bin);
}

/** The optional manifest, or null when the host does not return JSON. A parsed manifest must still validate. */
export async function readManifest(env: ChunkedEnv): Promise<Manifest | null> {
  const url = new URL(MANIFEST_NAME, env.base);
  let response: Response;
  try {
    response = await env.fetch(url, { cache: 'no-cache' });
  } catch {
    // Offline: the manifest of the last visit (the HTTP cache), else the one file as before.
    try {
      response = await env.fetch(url, { cache: 'force-cache' });
    } catch {
      return null;
    }
  }
  if (response.status === 404) {
    return null;
  }
  if (!response.ok) {
    env.warn(`${MANIFEST_NAME}: HTTP ${response.status}; the wasm is fetched as one file`);
    return null;
  }
  let manifest: Manifest;
  let rawBytes: Uint8Array | undefined;
  try {
    if (typeof response.arrayBuffer === 'function') {
      rawBytes = new Uint8Array(await response.arrayBuffer());
      manifest = JSON.parse(new TextDecoder().decode(rawBytes)) as Manifest;
    } else {
      manifest = (await response.json()) as Manifest;
    }
  } catch {
    // SPA hosts can serve their HTML entry point with status 200 for missing files.
    env.warn(`${MANIFEST_NAME}: response is not JSON; the wasm is fetched as one file`);
    return null;
  }
  if (manifest?.schema !== 1 || !Array.isArray(manifest.files)) {
    throw new Error(`${MANIFEST_NAME}: not a manifest this loader understands (schema ${String(manifest?.schema)})`);
  }
  if (manifest.app !== env.appVersion) {
    throw new Error(`${MANIFEST_NAME} is of version ${String(manifest.app)}, this page is ${env.appVersion}: the files are of two builds`);
  }
  if (env.onManifestVerified) {
    const wasmFile = manifest.files.find((f) => f.role === 'wasm');
    const manifestSha384 = rawBytes && env.subtle
      ? `sha384-${base64(await env.subtle.digest('SHA-384', rawBytes as Uint8Array<ArrayBuffer>))}`
      : undefined;
    env.onManifestVerified({
      manifestSha384,
      wasmSha256: typeof wasmFile?.sha256 === 'string' && /^[a-f0-9]{64}$/i.test(wasmFile.sha256) ? wasmFile.sha256.toLowerCase() : undefined,
    });
  }
  return manifest;
}

/** The table of the design (2.3): the argument against the manifest. */
function compareArgument(env: ChunkedEnv, manifest: Manifest | null): void {
  const arg = env.chunkArg;
  if (arg === undefined || !Number.isFinite(arg)) {
    return;
  }
  if (manifest === null) {
    if (arg > 0) {
      env.warn(`chunk=${arg} MiB was given but there is no ${MANIFEST_NAME}: the wasm is fetched as one file`);
    }
    return;
  }
  const manifestMiB = manifest.chunkSize / (1024 * 1024);
  if (arg === 0) {
    env.warn(`chunk=0 (no parts) was given but ${MANIFEST_NAME} lists parts: the manifest is used`);
  } else if (Math.abs(arg - manifestMiB) > 1e-9) {
    env.warn(`chunk=${arg} MiB was given, the manifest says ${manifestMiB} MiB: the manifest is used`);
  }
}

/**
 * The wasm as a Response made of the parts of the manifest, or null when there is no manifest (the caller fetches the one file).
 * A part that fails its size or hash is fetched again (3 times); one that keeps failing stops the start with the part named. Nothing that failed
 * is handed to the compiler.
 */
export async function loadChunkedWasm(env: ChunkedEnv, read?: { manifest: Manifest | null }): Promise<Response | null> {
  const manifest = read ? read.manifest : await readManifest(env);
  compareArgument(env, manifest);
  if (manifest === null) {
    return null;
  }
  const file = manifest.files.find((f) => f.role === 'wasm');
  if (!file && manifest.files.length === 0 && manifest.subsets) {
    return null; // a manifest of fonts only: the wasm is the one file
  }
  if (!file || !Array.isArray(file.chunks) || file.chunks.length === 0) {
    throw new Error(`${MANIFEST_NAME}: the wasm is not listed`);
  }
  const chunks = file.chunks;
  if (chunks.some(chunk => !chunk || !Number.isSafeInteger(chunk.size) || chunk.size <= 0)) {
    throw new Error(`${MANIFEST_NAME}: invalid Wasm part size`);
  }
  const total = chunks.reduce((sum, c) => sum + c.size, 0);
  const concurrency = Math.max(1, env.concurrency ?? 4);
  const retries = env.retries ?? 3;
  const backoff = env.backoffMs ?? 500;
  // A wasm in one part is not hashed (the user, 2026-11-17): nothing can be mixed from two builds, and a damaged download fails in the compiler.
  // Its size is still checked. Two parts or more are hashed one by one.
  const hashParts = chunks.length > 1;
  if (hashParts && !env.subtle) {
    env.warn('crypto.subtle is not available on this page (not a secure context): the parts are checked by size only');
  }
  let loaded = 0;

  const fetchOnce = async (chunk: ManifestChunk): Promise<Uint8Array> => {
    let response: Response;
    try {
      response = await env.fetch(new URL(chunk.name, env.base));
    } catch (error) {
      throw new ChunkError(chunk.name, `could not be fetched (${String(error)})`);
    }
    if (!response.ok) {
      throw new ChunkError(chunk.name, `HTTP ${response.status}`);
    }
    const bytes = await readWasmBytes(response, new Uint8Array(chunk.size)).catch(error => {
      throw new ChunkError(chunk.name, String(error));
    });
    if (hashParts && env.subtle) {
      const colon = chunk.sha256.indexOf(':');
      const algRaw = colon > 0 ? chunk.sha256.slice(0, colon).toLowerCase() : 'sha256';
      const expectedHex = (colon > 0 ? chunk.sha256.slice(colon + 1) : chunk.sha256).toLowerCase();
      const webCryptoAlg = algRaw === 'sha384' ? 'SHA-384' : algRaw === 'sha512' ? 'SHA-512' : 'SHA-256';
      const digest = hex(await env.subtle.digest(webCryptoAlg, bytes));
      if (digest !== expectedHex) {
        throw new ChunkError(chunk.name, `its ${webCryptoAlg} differs from the manifest (a damaged part, or a part of another build)`);
      }
    }
    return bytes;
  };

  const fetchChunk = async (chunk: ManifestChunk): Promise<Uint8Array> => {
    for (let attempt = 0; ; attempt++) {
      try {
        const bytes = await fetchOnce(chunk);
        loaded += bytes.length;
        env.onProgress?.(loaded, total);
        return bytes;
      } catch (error) {
        if (attempt >= retries) {
          throw error;
        }
        await new Promise((resolve) => setTimeout(resolve, backoff * 2 ** attempt));
      }
    }
  };

  // The parts start in order, at most `concurrency` ahead of the one the stream is waiting for (the memory stays at a few parts).
  const results = new Map<number, Promise<Uint8Array>>();
  let scheduled = 0;
  let consumed = 0;
  const start = (): void => {
    while (scheduled < chunks.length && results.size < concurrency) {
      const promise = fetchChunk(chunks[scheduled]);
      promise.catch(() => undefined); // The failure is raised where the stream reaches the part.
      results.set(scheduled++, promise);
    }
  };
  start();
  const source = new ReadableStream<Uint8Array>(
    {
      async pull(controller) {
        if (consumed >= chunks.length) {
          controller.close();
          return;
        }
        start();
        const index = consumed++;
        const bytes = await results.get(index)!;
        results.delete(index);
        controller.enqueue(bytes);
        start();
      },
    },
    { highWaterMark: 0 },
  );
  let body = source;
  if (manifest.encoding === 'gzip') {
    if (!env.decompress) {
      throw new Error('this browser cannot expand the wasm (DecompressionStream is missing)');
    }
    body = env.decompress(source);
  }
  return new Response(body, { headers: { 'Content-Type': file.contentType ?? 'application/wasm' } });
}
