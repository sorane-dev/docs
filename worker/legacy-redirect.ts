// SPDX-License-Identifier: AGPL-3.0-only
// Redirect legacy ibis.sorane.dev requests permanently to docs.sorane.dev.

export function redirectLegacyHost(request: Request): Response | null {
  const url = new URL(request.url);
  if (url.hostname.toLowerCase() !== 'ibis.sorane.dev') {
    return null;
  }
  const target = new URL(request.url);
  target.protocol = 'https:';
  target.hostname = 'docs.sorane.dev';
  target.port = '';
  return new Response(null, {
    status: 301,
    headers: {
      Location: target.toString(),
      'Cache-Control': 'public, max-age=3600',
    },
  });
}
