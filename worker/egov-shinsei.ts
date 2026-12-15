// SPDX-License-Identifier: AGPL-3.0-only
import { BodyTooLargeError, readBody } from './request-body.js';

const DEFAULT_API_BASE = 'https://api.e-gov.go.jp';
const DEFAULT_TOKEN_URL = 'https://auth.e-gov.go.jp/oauth2/token';
const MAX_TOKEN_BODY_BYTES = 64 * 1024;
const ID_PATTERN = /^[A-Za-z0-9_-]{1,64}$/;

export interface EgovShinseiEnv {
  EGOV_CLIENT_ID?: string;
  EGOV_CLIENT_SECRET?: string;
  EGOV_SHINSEI_API_BASE?: string;
  EGOV_SHINSEI_TOKEN_URL?: string;
}

function isAllowedV2Route(method: string, v2Rest: string): boolean {
  if (method === 'GET') {
    if (v2Rest === 'procedures' || v2Rest === 'prefill' || v2Rest === 'deliveries') {
      return true;
    }
    const parts = v2Rest.split('/');
    if (parts.length === 3 && parts[0] === 'procedures' && parts[2] === 'skeleton') {
      return ID_PATTERN.test(parts[1]);
    }
    if (parts.length === 2 && parts[0] === 'applications') {
      return ID_PATTERN.test(parts[1]);
    }
    if (
      parts.length === 3 &&
      parts[0] === 'applications' &&
      (parts[2] === 'corrections' || parts[2] === 'official-documents')
    ) {
      return ID_PATTERN.test(parts[1]);
    }
    if (parts.length === 3 && parts[0] === 'deliveries' && parts[2] === 'download') {
      return ID_PATTERN.test(parts[1]);
    }
    return false;
  }
  if (method === 'POST' && v2Rest === 'applications') {
    return true;
  }
  return false;
}

// RFC 7636: code_verifier = 43*128 unreserved characters.
const PKCE_VERIFIER_PATTERN = /^[A-Za-z0-9\-._~]{43,128}$/;

const ALLOWED_TOKEN_PARAMS: Record<'authorization_code' | 'refresh_token', ReadonlySet<string>> = {
  authorization_code: new Set(['grant_type', 'code', 'redirect_uri', 'code_verifier', 'client_id', 'client_secret']),
  refresh_token: new Set(['grant_type', 'refresh_token', 'scope', 'client_id', 'client_secret']),
};

function tokenError(status: number, error: string, description?: string): Response {
  const body: Record<string, string> = { error };
  if (description) body.error_description = description;
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' },
  });
}

/** Returns a description of the problem, or null when the token request is acceptable. */
function validateTokenParams(
  grantType: 'authorization_code' | 'refresh_token',
  params: URLSearchParams,
): string | null {
  const allowed = ALLOWED_TOKEN_PARAMS[grantType];
  const seen = new Set<string>();
  for (const key of params.keys()) {
    if (!allowed.has(key)) return `unexpected parameter: ${key}`;
    if (seen.has(key)) return `duplicate parameter: ${key}`;
    seen.add(key);
  }
  if (grantType === 'authorization_code') {
    if (!params.get('code')) return 'code is required';
    if (!params.get('redirect_uri')) return 'redirect_uri is required';
    // PKCE is mandatory: an intercepted authorization code alone must not be
    // redeemable through this proxy with the server-held client secret.
    if (!PKCE_VERIFIER_PATTERN.test(params.get('code_verifier') ?? '')) {
      return 'a valid PKCE code_verifier is required';
    }
  } else if (!params.get('refresh_token')) {
    return 'refresh_token is required';
  }
  return null;
}

async function handleTokenExchange(
  request: Request,
  env: EgovShinseiEnv,
  fetchSource: typeof fetch,
): Promise<Response> {
  if (request.method !== 'POST') {
    return new Response(null, { status: 405, headers: { Allow: 'POST' } });
  }
  // The confidential client secret is attached server-side, so a web page on
  // another origin must not be able to drive this endpoint from a browser.
  // Native clients (the Rust desktop client) send no Origin header.
  const origin = request.headers.get('Origin');
  if (origin !== null && origin !== new URL(request.url).origin) {
    return tokenError(403, 'invalid_request', 'cross-origin token requests are not allowed');
  }
  let rawBytes: ArrayBuffer;
  try {
    rawBytes = await readBody(request, MAX_TOKEN_BODY_BYTES);
  } catch (error) {
    return new Response(null, { status: error instanceof BodyTooLargeError ? 413 : 400 });
  }

  const params = new URLSearchParams(new TextDecoder().decode(rawBytes));
  const grantType = params.get('grant_type');
  if (grantType !== 'authorization_code' && grantType !== 'refresh_token') {
    return tokenError(400, 'unsupported_grant_type');
  }
  const invalid = validateTokenParams(grantType, params);
  if (invalid) {
    return tokenError(400, 'invalid_request', invalid);
  }

  if (env.EGOV_CLIENT_ID) {
    params.set('client_id', env.EGOV_CLIENT_ID);
  }
  if (env.EGOV_CLIENT_SECRET) {
    params.set('client_secret', env.EGOV_CLIENT_SECRET);
  }

  const tokenUrl = env.EGOV_SHINSEI_TOKEN_URL || DEFAULT_TOKEN_URL;
  const upstream = await fetchSource(tokenUrl, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/x-www-form-urlencoded',
      Accept: 'application/json',
    },
    body: params.toString(),
    redirect: 'manual',
    signal: AbortSignal.timeout(15_000),
  });

  const respBytes = await upstream.arrayBuffer();
  return new Response(respBytes, {
    status: upstream.status,
    headers: {
      'Content-Type': upstream.headers.get('Content-Type') ?? 'application/json; charset=utf-8',
      'Cache-Control': 'no-store',
      'X-Content-Type-Options': 'nosniff',
    },
  });
}

export async function dispatchEgovShinsei(
  request: Request,
  env: EgovShinseiEnv,
  fetchSource: typeof fetch = fetch,
): Promise<Response | null> {
  const url = new URL(request.url);
  const prefix = '/api/egov-shinsei/';
  if (!url.pathname.startsWith(prefix)) return null;

  const rest = url.pathname.slice(prefix.length);
  if (rest === 'token') {
    return handleTokenExchange(request, env, fetchSource);
  }

  // Normalize both `/api/egov-shinsei/shinsei/v2/...` and `/api/egov-shinsei/v2/...`
  let v2Rest: string | null = null;
  if (rest.startsWith('shinsei/v2/')) {
    v2Rest = rest.slice('shinsei/v2/'.length);
  } else if (rest.startsWith('v2/')) {
    v2Rest = rest.slice('v2/'.length);
  }
  if (v2Rest === null || !isAllowedV2Route(request.method, v2Rest)) {
    return new Response(null, { status: 404 });
  }

  const authHeader = request.headers.get('Authorization');
  if (!authHeader || !authHeader.startsWith('Bearer ')) {
    return new Response(null, { status: 401 });
  }

  const apiBase = (env.EGOV_SHINSEI_API_BASE || DEFAULT_API_BASE).replace(/\/+$/, '');
  const upstreamUrl = `${apiBase}/shinsei/v2/${v2Rest}${url.search}`;

  const headers = new Headers();
  headers.set('Authorization', authHeader);
  const accept = request.headers.get('Accept');
  if (accept) headers.set('Accept', accept);
  const contentType = request.headers.get('Content-Type');
  if (contentType) headers.set('Content-Type', contentType);

  try {
    const upstream = await fetchSource(upstreamUrl, {
      method: request.method,
      headers,
      body: request.method === 'POST' ? request.body : undefined,
      redirect: 'manual',
      signal: AbortSignal.timeout(30_000),
    });

    const respHeaders = new Headers();
    const upstreamCt = upstream.headers.get('Content-Type');
    if (upstreamCt) respHeaders.set('Content-Type', upstreamCt);
    respHeaders.set('Cache-Control', 'no-store');
    respHeaders.set('X-Content-Type-Options', 'nosniff');

    return new Response(upstream.body, {
      status: upstream.status,
      headers: respHeaders,
    });
  } catch {
    return new Response(null, { status: 502 });
  }
}
