// SPDX-License-Identifier: AGPL-3.0-only
import catalog from '../data/public-pki-sources.json' with { type: 'json' };
import { readBody, BodyTooLargeError } from './request-body.js';

const sources = new Map(catalog.filter((source) => source.web)
  .map((source) => [`/api/public-pki/${source.id}/${source.name}`, source]));

export async function dispatchPublicPki(request: Request, fetchSource = fetch): Promise<Response | null> {
  const url = new URL(request.url);
  if (!url.pathname.startsWith('/api/public-pki/')) return null;
  if (request.method !== 'GET') {
    return new Response(null, { status: 405, headers: { Allow: 'GET' } });
  }
  const source = sources.get(url.pathname);
  if (!source || url.search) return new Response(null, { status: 404 });
  try {
    const upstream = await fetchSource(source.url, {
      redirect: 'manual',
      signal: AbortSignal.timeout(15_000),
    });
    if (upstream.status !== 200) {
      await upstream.body?.cancel();
      return new Response(null, { status: 502 });
    }
    const bytes = await readBody(upstream, source.limit);
    if (bytes.byteLength === 0) return new Response(null, { status: 502 });
    return new Response(bytes, {
      headers: {
        'Cache-Control': 'public, max-age=300',
        'Content-Type': 'application/octet-stream',
        'Content-Disposition': `attachment; filename="${source.name}"`,
        'X-Content-Type-Options': 'nosniff',
      },
    });
  } catch (error) {
    return new Response(null, { status: error instanceof BodyTooLargeError ? 413 : 502 });
  }
}
