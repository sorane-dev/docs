// SPDX-License-Identifier: AGPL-3.0-only
// Prefer a verified single Brotli asset; retain the split path as a fallback.
interface BrAsset { size: number; sha256: string }
interface Chunk { file: string; size: number; sha256: string; br?: BrAsset }
interface Manifest { size: number; sha256: string; chunks: Chunk[]; single?: BrAsset }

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
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-384', bytes as Uint8Array<ArrayBuffer>));
  let bin = '';
  for (let i = 0; i < digest.length; i += 0x8000) {
    bin += String.fromCharCode(...digest.subarray(i, i + 0x8000));
  }
  return `sha384-${btoa(bin)}`;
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
): Promise<Response | WebAssembly.Module> {
  const response = await fetch(manifestUrl);
  if (!response.ok) throw new Error(`Wasm manifest: HTTP ${response.status}`);
  const manifestBytes = new Uint8Array(await response.arrayBuffer());
  const manifest: Manifest = JSON.parse(new TextDecoder().decode(manifestBytes));
  if (!Number.isSafeInteger(manifest.size) || manifest.size <= 0 ||
      !/^[a-f0-9]{64}$/.test(manifest.sha256) || !Array.isArray(manifest.chunks) || !manifest.chunks.length ||
      manifest.chunks.some(c => !c || !Number.isSafeInteger(c.size) || c.size <= 0 || c.size > 20 * 1024 * 1024 ||
        !/^[a-f0-9]{64}$/.test(c.sha256) || c.file !== `ibis_office_app_bg.${c.sha256}.chunk`) ||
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
  onVerified?.({
    manifestSha384,
    wasmSha256: manifest.sha256,
    wasmSha384: await sha384Sri(combined).catch(() => undefined),
  });
  const body = new ReadableStream<Uint8Array>({
    start(controller) {
      controller.enqueue(combined);
      controller.close();
    },
  });
  return new Response(body, { headers: { 'Content-Type': 'application/wasm' } });
}
