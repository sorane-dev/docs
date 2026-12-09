// SPDX-License-Identifier: AGPL-3.0-only
// Streaming allowlist proxy for optional Whisper-tiny ONNX models and license.
// Model weights are streamed directly via ReadableStream without buffering in Worker memory,
// and the browser verifies every model's SHA-256 digest before storing it in IndexedDB.

interface AllowedAsset {
  readonly upstreamUrl: string;
  readonly contentType: string;
  readonly cacheControl: string;
}

const IMMUTABLE_CACHE = 'public, max-age=31536000, immutable';
const LICENSE_CACHE = 'public, max-age=86400';

export const ALLOWED_ASR_ASSETS: Readonly<Record<string, AllowedAsset>> = Object.freeze({
  'whisper_tiny_encoder.onnx': {
    upstreamUrl: 'https://huggingface.co/onnx-community/whisper-tiny/resolve/main/onnx/encoder_model.onnx',
    contentType: 'application/octet-stream',
    cacheControl: IMMUTABLE_CACHE,
  },
  'whisper_tiny_decoder.onnx': {
    upstreamUrl: 'https://huggingface.co/onnx-community/whisper-tiny/resolve/main/onnx/decoder_model.onnx',
    contentType: 'application/octet-stream',
    cacheControl: IMMUTABLE_CACHE,
  },
  'tokenizer.json': {
    upstreamUrl: 'https://huggingface.co/onnx-community/whisper-tiny/resolve/main/tokenizer.json',
    contentType: 'application/json; charset=utf-8',
    cacheControl: IMMUTABLE_CACHE,
  },
  'LICENCE-WHISPER.txt': {
    upstreamUrl: 'https://huggingface.co/openai/whisper-tiny/raw/main/LICENSE',
    contentType: 'text/plain; charset=utf-8',
    cacheControl: LICENSE_CACHE,
  },
});

const PREFIX = '/api/asr-models/';

export async function dispatchAsrModels(
  request: Request,
  fetchSource: typeof fetch = fetch,
): Promise<Response | null> {
  const url = new URL(request.url);
  if (!url.pathname.startsWith(PREFIX)) return null;
  if (request.method !== 'GET' && request.method !== 'HEAD') {
    return new Response(null, { status: 405, headers: { Allow: 'GET, HEAD' } });
  }
  if (url.search !== '') {
    return new Response(null, { status: 400 });
  }
  const filename = url.pathname.slice(PREFIX.length);
  if (!filename || filename.includes('/') || !Object.prototype.hasOwnProperty.call(ALLOWED_ASR_ASSETS, filename)) {
    return new Response(null, { status: 404 });
  }
  const asset = ALLOWED_ASR_ASSETS[filename];
  try {
    const upstream = await fetchSource(asset.upstreamUrl, {
      method: request.method,
      redirect: 'follow',
      signal: AbortSignal.timeout(120_000),
    });
    if (upstream.status !== 200) {
      await upstream.body?.cancel();
      return new Response(null, { status: upstream.status === 404 ? 404 : 502 });
    }
    const headers = new Headers({
      'Cache-Control': asset.cacheControl,
      'Content-Type': asset.contentType,
      'X-Content-Type-Options': 'nosniff',
    });
    const contentLength = upstream.headers.get('content-length');
    if (contentLength && /^\d+$/.test(contentLength)) {
      headers.set('Content-Length', contentLength);
    }
    return new Response(request.method === 'HEAD' ? null : upstream.body, {
      status: 200,
      headers,
    });
  } catch {
    return new Response(null, { status: 502 });
  }
}
