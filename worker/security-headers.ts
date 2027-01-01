// SPDX-License-Identifier: AGPL-3.0-only
/** Apply Strict-CSP and baseline HTTP security headers across Worker and asset responses. */

export const DEFAULT_HSTS = 'max-age=63072000; includeSubDomains; preload';
export const DEFAULT_PERMISSIONS_POLICY = 'camera=(), geolocation=(), microphone=(self), payment=(), usb=()';
export const DEFAULT_CSP =
  "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' data: blob:; font-src 'self' data:; media-src 'self' blob:; worker-src 'self' blob:; connect-src 'self'; frame-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'";
export const MESH_PREVIEW_CSP =
  "default-src 'none'; script-src 'self' 'wasm-unsafe-eval' 'sha384-JSNd0Pw43/ywsDYyPj5crElfWxioPVU+d0fLzMhbTmzTxCWg1h8EQ6xHud0xjqRh'; style-src 'self'; img-src 'self' data: blob:; connect-src 'self'; worker-src 'self' blob:; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'self'";

export function applySecurityHeaders(request: Request, response: Response): Response {
  if (response.status === 101) return response;
  const pathname = new URL(request.url).pathname;
  const isMeshPreview = pathname.startsWith('/mesh-preview/');
  const headers = new Headers(response.headers);
  if (!headers.has('Strict-Transport-Security')) {
    headers.set('Strict-Transport-Security', DEFAULT_HSTS);
  }
  if (!headers.has('X-Content-Type-Options')) {
    headers.set('X-Content-Type-Options', 'nosniff');
  }
  if (!headers.has('Referrer-Policy')) {
    headers.set('Referrer-Policy', 'no-referrer');
  }
  if (!headers.has('Permissions-Policy')) {
    headers.set('Permissions-Policy', DEFAULT_PERMISSIONS_POLICY);
  }
  if (!headers.has('X-Frame-Options')) {
    headers.set('X-Frame-Options', isMeshPreview ? 'SAMEORIGIN' : 'DENY');
  }
  if (!headers.has('Content-Security-Policy')) {
    headers.set('Content-Security-Policy', isMeshPreview ? MESH_PREVIEW_CSP : DEFAULT_CSP);
  }
  return new Response(response.body, {
    status: response.status,
    statusText: response.statusText,
    headers,
  });
}
