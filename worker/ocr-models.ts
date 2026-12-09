// SPDX-License-Identifier: AGPL-3.0-only
// Streaming allowlist proxy for optional NDLOCR-Lite v2 ONNX models and licenses.
// Model weights are streamed directly via ReadableStream without buffering in Worker memory,
// and the browser verifies every model's SHA-256 digest before storing it in IndexedDB.

const NDL_MODEL_BASE = 'https://lab.ndl.go.jp/dataset/ndlocr-lite/onnx/v2';

interface AllowedAsset {
  readonly upstreamUrl: string;
  readonly contentType: string;
  readonly cacheControl: string;
}

const IMMUTABLE_CACHE = 'public, max-age=31536000, immutable';
const LICENSE_CACHE = 'public, max-age=86400';

export const ALLOWED_OCR_ASSETS: Readonly<Record<string, AllowedAsset>> = Object.freeze({
  'deim-s-1024x1024-261124.onnx': {
    upstreamUrl: `${NDL_MODEL_BASE}/deim-s-1024x1024-261124.onnx`,
    contentType: 'application/octet-stream',
    cacheControl: IMMUTABLE_CACHE,
  },
  'parseq-ndl-24x256-30-tiny-499epoch-261124.onnx': {
    upstreamUrl: `${NDL_MODEL_BASE}/parseq-ndl-24x256-30-tiny-499epoch-261124.onnx`,
    contentType: 'application/octet-stream',
    cacheControl: IMMUTABLE_CACHE,
  },
  'parseq-ndl-24x384-50-tiny-278epoch-261124.onnx': {
    upstreamUrl: `${NDL_MODEL_BASE}/parseq-ndl-24x384-50-tiny-278epoch-261124.onnx`,
    contentType: 'application/octet-stream',
    cacheControl: IMMUTABLE_CACHE,
  },
  'parseq-ndl-24x768-100-tiny-153epoch-261124.onnx': {
    upstreamUrl: `${NDL_MODEL_BASE}/parseq-ndl-24x768-100-tiny-153epoch-261124.onnx`,
    contentType: 'application/octet-stream',
    cacheControl: IMMUTABLE_CACHE,
  },
  'LICENCE-NDLOCR.txt': {
    upstreamUrl: 'https://raw.githubusercontent.com/ndl-lab/ndlocr-lite/master/LICENCE',
    contentType: 'text/plain; charset=utf-8',
    cacheControl: LICENSE_CACHE,
  },
  'LICENCE-DINOV3.md': {
    upstreamUrl: 'https://raw.githubusercontent.com/facebookresearch/dinov3/main/LICENSE.md',
    contentType: 'text/plain; charset=utf-8',
    cacheControl: LICENSE_CACHE,
  },
});

const PREFIX = '/api/ocr-models/';

export async function dispatchOcrModels(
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
  if (!filename || filename.includes('/') || !Object.prototype.hasOwnProperty.call(ALLOWED_OCR_ASSETS, filename)) {
    return new Response(null, { status: 404 });
  }
  const asset = ALLOWED_OCR_ASSETS[filename];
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
