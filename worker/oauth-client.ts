// SPDX-License-Identifier: AGPL-3.0-only
// Shared OAuth2 / OIDC client helpers and AES-256-GCM encrypted HttpOnly cookie utilities
// used across Google OIDC, GitHub App OAuth, and future OIDC providers (gBizID, Digital Auth).

import { base64UrlDecodeBytes, base64UrlEncodeBytes } from './base64url.js';
import type { FetchLike } from './oidc-provider.js';

export type CookieSealFormat = 'dot' | 'concat';

export function jsonResponse(
  data: unknown,
  status = 200,
  extraHeaders?: Record<string, string>,
): Response {
  return new Response(JSON.stringify(data), {
    status,
    headers: {
      'Content-Type': 'application/json; charset=utf-8',
      'Cache-Control': 'no-store',
      ...extraHeaders,
    },
  });
}

export function parseCookies(header: string | null): Record<string, string> {
  const out: Record<string, string> = {};
  if (!header) return out;
  for (const part of header.split(';')) {
    const idx = part.indexOf('=');
    if (idx <= 0) continue;
    const k = part.slice(0, idx).trim();
    const v = part.slice(idx + 1).trim();
    if (k) out[k] = v;
  }
  return out;
}

export function cookieFlags(request: Request): string {
  const isHttps = new URL(request.url).protocol === 'https:';
  return `Path=/; HttpOnly; SameSite=Lax${isHttps ? '; Secure' : ''}`;
}

export function buildSetCookieHeader(
  name: string,
  value: string,
  maxAgeSec: number,
  request: Request,
): string {
  return `${name}=${value}; Max-Age=${maxAgeSec}; ${cookieFlags(request)}`;
}

export function buildClearCookieHeader(name: string, request: Request): string {
  return `${name}=; Max-Age=0; ${cookieFlags(request)}`;
}

export function randomBase64Url(byteLen = 24): string {
  return base64UrlEncodeBytes(crypto.getRandomValues(new Uint8Array(byteLen)));
}

export async function pkceChallengeS256(verifier: string): Promise<string> {
  const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(verifier));
  return base64UrlEncodeBytes(new Uint8Array(digest));
}

const COOKIE_HKDF_SALT = new Uint8Array(32);

export async function deriveCookieKey(kdfDomain: string, secret: string): Promise<CryptoKey> {
  const raw = new TextEncoder().encode(`${kdfDomain}${secret}`);
  const digest = await crypto.subtle.digest('SHA-256', raw);
  return crypto.subtle.importKey('raw', digest, { name: 'AES-GCM' }, false, ['encrypt', 'decrypt']);
}

export async function deriveCookieKeyHkdf(kdfDomain: string, secret: string): Promise<CryptoKey> {
  const enc = new TextEncoder();
  const baseKey = await crypto.subtle.importKey(
    'raw',
    enc.encode(secret),
    'HKDF',
    false,
    ['deriveKey'],
  );
  return crypto.subtle.deriveKey(
    {
      name: 'HKDF',
      hash: 'SHA-256',
      salt: COOKIE_HKDF_SALT,
      info: enc.encode(`sorane.oauth.cookie.hkdf.v2\0${kdfDomain}`),
    },
    baseKey,
    { name: 'AES-GCM', length: 256 },
    false,
    ['encrypt', 'decrypt'],
  );
}

export async function deriveCookieKeyHkdfV3(
  kdfDomain: string,
  secret: string,
  salt: Uint8Array,
): Promise<CryptoKey> {
  if (salt.length < 32) {
    throw new Error('HKDF-SHA-384 cookie salt must be at least 32 bytes');
  }
  const enc = new TextEncoder();
  const baseKey = await crypto.subtle.importKey(
    'raw',
    enc.encode(secret),
    'HKDF',
    false,
    ['deriveKey'],
  );
  return crypto.subtle.deriveKey(
    {
      name: 'HKDF',
      hash: 'SHA-384',
      salt: toArrayBuffer(salt),
      info: enc.encode(`sorane.oauth.cookie.hkdf.v3\0${kdfDomain}`),
    },
    baseKey,
    { name: 'AES-GCM', length: 256 },
    false,
    ['encrypt', 'decrypt'],
  );
}

function toArrayBuffer(bytes: Uint8Array): ArrayBuffer {
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  return copy.buffer;
}

export async function sealCookiePayload(
  kdfDomain: string,
  secret: string,
  payload: unknown,
  format: CookieSealFormat = 'dot',
): Promise<string> {
  const enc = new TextEncoder();
  const salt = crypto.getRandomValues(new Uint8Array(32));
  const key = await deriveCookieKeyHkdfV3(kdfDomain, secret, salt);
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const pt = enc.encode(JSON.stringify(payload));
  const aad = enc.encode(`sorane.oauth.cookie.v3\0${kdfDomain}`);
  const ct = new Uint8Array(
    await crypto.subtle.encrypt({ name: 'AES-GCM', iv, additionalData: aad }, key, pt),
  );
  if (format === 'concat') {
    const combined = new Uint8Array(salt.length + iv.length + ct.length);
    combined.set(salt, 0);
    combined.set(iv, salt.length);
    combined.set(ct, salt.length + iv.length);
    return `v3.${base64UrlEncodeBytes(combined)}`;
  }
  return `v3.${base64UrlEncodeBytes(salt)}.${base64UrlEncodeBytes(iv)}.${base64UrlEncodeBytes(ct)}`;
}

export async function unsealCookiePayload<T>(
  kdfDomain: string,
  secret: string,
  token: string | undefined,
  format: CookieSealFormat = 'dot',
): Promise<T | null> {
  if (!token || !secret) return null;
  try {
    if (token.startsWith('v3.')) {
      const enc = new TextEncoder();
      const body = token.slice(3);
      let salt: Uint8Array;
      let iv: Uint8Array;
      let ct: Uint8Array;
      const firstDot = body.indexOf('.');
      if (format === 'dot' || firstDot > 0) {
        const parts = body.split('.');
        if (parts.length !== 3) return null;
        salt = base64UrlDecodeBytes(parts[0]);
        iv = base64UrlDecodeBytes(parts[1]);
        ct = base64UrlDecodeBytes(parts[2]);
      } else {
        const raw = base64UrlDecodeBytes(body);
        if (raw.length < 45) return null;
        salt = raw.slice(0, 32);
        iv = raw.slice(32, 44);
        ct = raw.slice(44);
      }
      if (salt.length !== 32 || iv.length !== 12) return null;
      const key = await deriveCookieKeyHkdfV3(kdfDomain, secret, salt);
      const aad = enc.encode(`sorane.oauth.cookie.v3\0${kdfDomain}`);
      const pt = await crypto.subtle.decrypt(
        { name: 'AES-GCM', iv: toArrayBuffer(iv), additionalData: toArrayBuffer(aad) },
        key,
        toArrayBuffer(ct),
      );
      return JSON.parse(new TextDecoder().decode(pt)) as T;
    }
    const isV2 = token.startsWith('v2.');
    const body = isV2 ? token.slice(3) : token;
    let iv: Uint8Array;
    let ct: Uint8Array;
    const dot = body.indexOf('.');
    if (format === 'dot' || dot > 0) {
      if (dot <= 0) return null;
      iv = base64UrlDecodeBytes(body.slice(0, dot));
      if (iv.length !== 12) return null;
      ct = base64UrlDecodeBytes(body.slice(dot + 1));
    } else {
      const raw = base64UrlDecodeBytes(body);
      if (raw.length < 13) return null;
      iv = raw.slice(0, 12);
      ct = raw.slice(12);
    }
    const key = isV2
      ? await deriveCookieKeyHkdf(kdfDomain, secret)
      : await deriveCookieKey(kdfDomain, secret);
    const pt = await crypto.subtle.decrypt(
      { name: 'AES-GCM', iv: toArrayBuffer(iv) },
      key,
      toArrayBuffer(ct),
    );
    return JSON.parse(new TextDecoder().decode(pt)) as T;
  } catch {
    return null;
  }
}

export interface OAuthTokenResponse {
  accessToken: string;
  refreshToken?: string;
  expiresIn?: number;
  idToken?: string;
  scope?: string;
  raw: Record<string, unknown>;
}

export type OAuthRefreshResult =
  | { status: 'ok'; tokens: OAuthTokenResponse }
  | { status: 'invalid_grant'; error: string }
  | { status: 'transient_error' };

function parseTokenResponse(data: Record<string, unknown>): OAuthTokenResponse {
  return {
    accessToken: typeof data.access_token === 'string' ? data.access_token : '',
    refreshToken: typeof data.refresh_token === 'string' && data.refresh_token ? data.refresh_token : undefined,
    expiresIn: typeof data.expires_in === 'number' ? data.expires_in : undefined,
    idToken: typeof data.id_token === 'string' && data.id_token ? data.id_token : undefined,
    scope: typeof data.scope === 'string' ? data.scope : undefined,
    raw: data,
  };
}

export async function exchangeOAuthCode(params: {
  tokenEndpoint: string;
  clientId: string;
  clientSecret: string;
  code: string;
  redirectUri?: string;
  codeVerifier?: string;
  bodyFormat?: 'form' | 'json';
  userAgent?: string;
  fetchImpl?: FetchLike;
}): Promise<OAuthTokenResponse | null> {
  const fetchImpl = params.fetchImpl ?? fetch;
  const bodyFormat = params.bodyFormat ?? 'form';
  const payload: Record<string, string> = {
    client_id: params.clientId,
    client_secret: params.clientSecret,
    code: params.code,
    grant_type: 'authorization_code',
  };
  if (params.redirectUri) payload.redirect_uri = params.redirectUri;
  if (params.codeVerifier) payload.code_verifier = params.codeVerifier;

  const headers: Record<string, string> = {
    Accept: 'application/json',
    'Content-Type': bodyFormat === 'json' ? 'application/json' : 'application/x-www-form-urlencoded',
  };
  if (params.userAgent) headers['User-Agent'] = params.userAgent;

  const res = await fetchImpl(params.tokenEndpoint, {
    method: 'POST',
    headers,
    body: bodyFormat === 'json' ? JSON.stringify(payload) : new URLSearchParams(payload).toString(),
  });
  if (!res.ok) return null;
  const data = (await res.json().catch(() => ({}))) as Record<string, unknown>;
  const parsed = parseTokenResponse(data);
  if (!parsed.accessToken) return null;
  return parsed;
}

export async function refreshOAuthToken(params: {
  tokenEndpoint: string;
  clientId: string;
  clientSecret: string;
  refreshToken: string;
  bodyFormat?: 'form' | 'json';
  userAgent?: string;
  fetchImpl?: FetchLike;
}): Promise<OAuthRefreshResult> {
  const fetchImpl = params.fetchImpl ?? fetch;
  const bodyFormat = params.bodyFormat ?? 'form';
  const payload: Record<string, string> = {
    client_id: params.clientId,
    client_secret: params.clientSecret,
    refresh_token: params.refreshToken,
    grant_type: 'refresh_token',
  };

  const headers: Record<string, string> = {
    Accept: 'application/json',
    'Content-Type': bodyFormat === 'json' ? 'application/json' : 'application/x-www-form-urlencoded',
  };
  if (params.userAgent) headers['User-Agent'] = params.userAgent;

  try {
    const res = await fetchImpl(params.tokenEndpoint, {
      method: 'POST',
      headers,
      body: bodyFormat === 'json' ? JSON.stringify(payload) : new URLSearchParams(payload).toString(),
    });
    const data = (await res.json().catch(() => ({}))) as Record<string, unknown>;
    const errCode = typeof data.error === 'string' ? data.error : '';
    if (!res.ok) {
      if (
        res.status === 400
        || res.status === 401
        || errCode === 'invalid_grant'
        || errCode === 'bad_refresh_token'
      ) {
        return { status: 'invalid_grant', error: errCode || `http_${res.status}` };
      }
      return { status: 'transient_error' };
    }
    if (errCode === 'invalid_grant' || errCode === 'bad_refresh_token' || errCode === 'incorrect_client_credentials') {
      return { status: 'invalid_grant', error: errCode };
    }
    const parsed = parseTokenResponse(data);
    if (!parsed.accessToken) {
      return errCode ? { status: 'invalid_grant', error: errCode } : { status: 'transient_error' };
    }
    return { status: 'ok', tokens: parsed };
  } catch {
    return { status: 'transient_error' };
  }
}
