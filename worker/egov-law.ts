// SPDX-License-Identifier: AGPL-3.0-only
import { readBody, BodyTooLargeError } from './request-body.js';

const EGOV_UPSTREAM = 'https://laws.e-gov.go.jp/api/2';
const MAX_EGOV_BYTES = 4 * 1024 * 1024;
const LAW_ID_PATTERN = /^[A-Za-z0-9_]{3,64}$/;
const DATE_PATTERN = /^\d{4}-\d{2}-\d{2}$/;

function buildUpstreamUrl(url: URL): string | null | 'bad_request' {
  const rest = url.pathname.slice('/api/egov-law/'.length);
  if (rest === 'keyword') {
    const allowed = new Set(['keyword', 'asof', 'limit', 'offset', 'response_format']);
    for (const key of url.searchParams.keys()) {
      if (!allowed.has(key)) return 'bad_request';
    }
    const keyword = url.searchParams.get('keyword')?.trim() ?? '';
    const asof = url.searchParams.get('asof')?.trim() ?? '';
    if (!keyword || keyword.length > 200 || !DATE_PATTERN.test(asof)) {
      return 'bad_request';
    }
    const params = new URLSearchParams();
    params.set('keyword', keyword);
    params.set('asof', asof);
    params.set('limit', url.searchParams.get('limit') ?? '8');
    params.set('offset', url.searchParams.get('offset') ?? '0');
    params.set('response_format', 'json');
    return `${EGOV_UPSTREAM}/keyword?${params.toString()}`;
  }
  if (rest === 'laws') {
    const allowed = new Set(['law_title', 'law_num', 'limit']);
    for (const key of url.searchParams.keys()) {
      if (!allowed.has(key)) return 'bad_request';
    }
    const title = url.searchParams.get('law_title')?.trim() ?? '';
    const num = url.searchParams.get('law_num')?.trim() ?? '';
    if ((!title && !num) || title.length > 200 || num.length > 200) {
      return 'bad_request';
    }
    const params = new URLSearchParams();
    if (title) params.set('law_title', title);
    if (num) params.set('law_num', num);
    params.set('limit', url.searchParams.get('limit') ?? '5');
    return `${EGOV_UPSTREAM}/laws?${params.toString()}`;
  }
  if (rest.startsWith('law_data/')) {
    const id = rest.slice('law_data/'.length);
    if (!LAW_ID_PATTERN.test(id)) return null;
    const allowed = new Set(['response_format', 'law_full_text_format']);
    for (const key of url.searchParams.keys()) {
      if (!allowed.has(key)) return 'bad_request';
    }
    const params = new URLSearchParams();
    params.set('response_format', 'json');
    params.set('law_full_text_format', url.searchParams.get('law_full_text_format') ?? 'xml');
    return `${EGOV_UPSTREAM}/law_data/${encodeURIComponent(id)}?${params.toString()}`;
  }
  return null;
}

export async function dispatchEgovLaw(request: Request, fetchSource = fetch): Promise<Response | null> {
  const url = new URL(request.url);
  if (!url.pathname.startsWith('/api/egov-law/')) return null;
  if (request.method !== 'GET') {
    return new Response(null, { status: 405, headers: { Allow: 'GET' } });
  }
  const upstreamUrl = buildUpstreamUrl(url);
  if (upstreamUrl === null) return new Response(null, { status: 404 });
  if (upstreamUrl === 'bad_request') return new Response(null, { status: 400 });
  try {
    const upstream = await fetchSource(upstreamUrl, {
      redirect: 'manual',
      signal: AbortSignal.timeout(15_000),
    });
    if (upstream.status !== 200) {
      await upstream.body?.cancel();
      return new Response(null, { status: upstream.status === 404 ? 404 : 502 });
    }
    const bytes = await readBody(upstream, MAX_EGOV_BYTES);
    if (bytes.byteLength === 0) return new Response(null, { status: 502 });
    return new Response(bytes, {
      headers: {
        'Cache-Control': 'public, max-age=300',
        'Content-Type': 'application/json; charset=utf-8',
        'X-Content-Type-Options': 'nosniff',
      },
    });
  } catch (error) {
    return new Response(null, { status: error instanceof BodyTooLargeError ? 413 : 502 });
  }
}
