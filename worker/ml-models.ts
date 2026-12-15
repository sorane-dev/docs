// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
// Shared Cloudflare Worker allowlist proxy dispatcher for on-demand ML weights & license notices.

import type { MlLicenseAssetEntry, MlModelManifestEntry } from '../www/ml-models.js';

export interface AllowedModelAsset {
  readonly upstreamUrl: string;
  readonly contentType: string;
  readonly immutable: boolean;
}

export function buildAllowedModelAssets(
  models: readonly MlModelManifestEntry[],
  licenses: readonly MlLicenseAssetEntry[],
): Readonly<Record<string, AllowedModelAsset>> {
  const assets: Record<string, AllowedModelAsset> = {};
  for (const model of models) {
    assets[model.filename] = {
      upstreamUrl: model.directUrl,
      contentType: model.contentType,
      immutable: true,
    };
  }
  for (const lic of licenses) {
    assets[lic.filename] = {
      upstreamUrl: lic.upstreamUrl,
      contentType: lic.contentType,
      immutable: false,
    };
  }
  return Object.freeze(assets);
}

export async function dispatchModelAssets(
  request: Request,
  prefix: string,
  allowedAssets: Readonly<Record<string, AllowedModelAsset>>,
  fetchFn: typeof fetch = fetch,
): Promise<Response | null> {
  const url = new URL(request.url);
  if (!url.pathname.startsWith(prefix)) {
    return null;
  }

  if (request.method !== 'GET' && request.method !== 'HEAD') {
    return new Response(null, {
      status: 405,
      headers: { Allow: 'GET, HEAD' },
    });
  }

  if (url.search !== '') {
    return new Response('Query parameters are not allowed', { status: 400 });
  }

  const filename = url.pathname.slice(prefix.length);
  if (!filename || filename.includes('/') || !Object.prototype.hasOwnProperty.call(allowedAssets, filename)) {
    return new Response('Not found', { status: 404 });
  }

  const asset = allowedAssets[filename];
  let upstream: Response;
  try {
    upstream = await fetchFn(asset.upstreamUrl, { method: request.method });
  } catch (err) {
    return new Response(
      `Upstream model fetch error: ${err instanceof Error ? err.message : String(err)}`,
      { status: 502 },
    );
  }

  if (!upstream.ok) {
    return new Response(`Upstream model fetch failed: ${upstream.status}`, { status: 502 });
  }

  const headers = new Headers();
  headers.set('Content-Type', asset.contentType);
  headers.set(
    'Cache-Control',
    asset.immutable ? 'public, max-age=31536000, immutable' : 'public, max-age=86400',
  );
  headers.set('X-Content-Type-Options', 'nosniff');
  const contentLength = upstream.headers.get('content-length');
  if (contentLength) {
    headers.set('Content-Length', contentLength);
  }

  return new Response(request.method === 'HEAD' ? null : upstream.body, {
    status: 200,
    headers,
  });
}
