// SPDX-License-Identifier: AGPL-3.0-only

export function toArrayBuffer(bytes: Uint8Array): ArrayBuffer {
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  return copy.buffer;
}

export function base64UrlEncode(bytes: Uint8Array): string {
  let binary = '';
  for (let i = 0; i < bytes.length; i++) {
    binary += String.fromCharCode(bytes[i]);
  }
  return btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/g, '');
}

export function base64UrlDecode(text: string): Uint8Array {
  const padded = text.replace(/-/g, '+').replace(/_/g, '/') + '==='.slice((text.length + 3) % 4);
  const binary = atob(padded);
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) {
    out[i] = binary.charCodeAt(i);
  }
  return out;
}

/** Largest payload a compressed envelope may expand to. */
export const MAX_DECOMPRESSED_BYTES = 64 * 1024 * 1024;
/** Largest expansion ratio allowed once the output passes {@link DECOMPRESSION_RATIO_FLOOR_BYTES}. */
export const MAX_DECOMPRESSION_RATIO = 200;
/** Output below this size is always allowed, whatever the ratio (small JSON compresses well). */
export const DECOMPRESSION_RATIO_FLOOR_BYTES = 1024 * 1024;

export interface InflateLimits {
  maxBytes?: number;
  maxRatio?: number;
}

/**
 * Inflate raw-deflate bytes, stopping as soon as the output passes the cap so a small "deflate bomb" cannot
 * make the reader allocate gigabytes. The cap is `min(maxBytes, max(1 MiB, input × maxRatio))`.
 */
export async function inflateRawCapped(compressed: Uint8Array, limits: InflateLimits = {}): Promise<Uint8Array> {
  if (typeof DecompressionStream === 'undefined') {
    throw new Error('DecompressionStream unavailable for deflate-raw payload');
  }
  const maxBytes = limits.maxBytes ?? MAX_DECOMPRESSED_BYTES;
  const maxRatio = limits.maxRatio ?? MAX_DECOMPRESSION_RATIO;
  const cap = Math.min(maxBytes, Math.max(DECOMPRESSION_RATIO_FLOOR_BYTES, compressed.length * maxRatio));
  const reader = new Blob([toArrayBuffer(compressed)]).stream().pipeThrough(new DecompressionStream('deflate-raw')).getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.length;
    if (total > cap) {
      await reader.cancel().catch(() => {});
      throw new Error(`Decompressed payload exceeds ${cap} bytes`);
    }
    chunks.push(value);
  }
  const out = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    out.set(chunk, offset);
    offset += chunk.length;
  }
  return out;
}

export async function decompressPayload(encoded: Uint8Array, limits: InflateLimits = {}): Promise<Uint8Array> {
  if (encoded.length === 0) throw new Error('Empty payload');
  const flag = encoded[0];
  const body = encoded.slice(1);
  if (flag === 0x00) return body;
  if (flag !== 0x01) throw new Error(`Unknown compression flag: ${flag}`);
  return inflateRawCapped(body, limits);
}
