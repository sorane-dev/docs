// SPDX-License-Identifier: AGPL-3.0-only
// Stateless Google OAuth (OIDC + PKCE) + Google Drive soraneDocs Vault + Gemini API proxy.
// Stores OAuth access_token and id_token inside an AES-256-GCM encrypted HttpOnly cookie
// so credentials are never exposed to browser JavaScript.

import {
  GOOGLE_OIDC_PRESET,
  buildOidcAuthorizeUrl,
  verifyOidcIdToken,
  type OidcJwks,
  type FetchLike,
} from './oidc-provider.js';
import {
  buildClearCookieHeader,
  buildSetCookieHeader,
  cookieFlags,
  exchangeOAuthCode,
  jsonResponse as json,
  parseCookies,
  pkceChallengeS256,
  randomBase64Url,
  refreshOAuthToken,
  sealCookiePayload,
  unsealCookiePayload,
} from './oauth-client.js';
import { base64UrlEncodeBytes } from './base64url.js';
import { BodyTooLargeError, readBody, readJsonObject } from './request-body.js';

export interface GoogleVaultEnv {
  GOOGLE_OAUTH_CLIENT_ID?: string;
  GOOGLE_OAUTH_CLIENT_SECRET?: string;
  GOOGLE_SESSION_SECRET?: string;
  GITHUB_SESSION_SECRET?: string;
}

export interface GoogleSessionPayload {
  accessToken: string;
  refreshToken?: string;
  accessTokenExpiresAt?: number;
  /** Legacy raw ID token from older cookies; new cookies store `idTokenVerified` to stay well under the 4KB cookie limit. */
  idToken?: string;
  idTokenVerified?: boolean;
  email: string;
  displayName: string;
  orgDomain?: string;
  vaultFolderId: string | null;
  hasGeminiScope?: boolean;
  iat: number;
  exp: number;
}

interface GoogleStatePayload {
  state: string;
  nonce: string;
  codeVerifier: string;
  redirectAfter: string;
  includeGemini?: boolean;
  iat: number;
  mobileChallenge?: string;
  loopbackPort?: number;
}

const SESSION_COOKIE = 'sorane_google_session';
const STATE_COOKIE = 'sorane_google_state';
const MOBILE_STATE_COOKIE = 'sorane_google_mobile_state';
const MOBILE_SESSION_HEADER = 'X-Sorane-Google-Session';
const MOBILE_PREFIX = '/api/google/mobile/';
const MOBILE_CALLBACK = 'dev.sorane.docs://google-oauth/callback';
const GEMINI_SCOPE = 'https://www.googleapis.com/auth/generative-language.retriever';
const PKCE_VALUE = /^[A-Za-z0-9_-]{43}$/;
const SESSION_MAX_AGE = 60 * 60 * 24; // 24 hours (SEC-DATA-04 / Appendix B.8)
const MAX_DRIVE_UPLOAD_BYTES = 8 * 1024 * 1024;
const MAX_GEMINI_REQ_BYTES = 1024 * 1024;
const DRIVE_API = 'https://www.googleapis.com/drive/v3';
const DRIVE_UPLOAD_API = 'https://www.googleapis.com/upload/drive/v3';
const GEMINI_API = 'https://generativelanguage.googleapis.com/v1beta';
const GEMINI_LIVE_WS_URL = 'https://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent';
const DEFAULT_GEMINI_MODEL = { key: 'gemini-3.5-flash-lite', label: 'Gemini 3.5 Flash Lite', fast: true };
const DEFAULT_GEMINI_LIVE_MODEL = {
  key: 'gemini-2.5-flash-native-audio-preview-12-2025',
  label: 'Gemini 2.5 Flash Native Audio',
  fast: true,
};
const LEGACY_GEMINI_CHAT_MODEL = /^gemini-(?:2\.0-|2\.5-(?:flash|pro)$)/;
const NON_TEXT_GEMINI_MODEL = /-(?:tts|image|native-audio)(?:-|$)/;
const SAFE_MODEL_RE = /^[a-zA-Z0-9._-]{1,80}$/;
const SAFE_FILE_ID_RE = /^[a-zA-Z0-9_-]{1,128}$/;

export interface WorkerWebSocket {
  accept(): void;
  send(data: string | ArrayBuffer | ArrayBufferView): void;
  close(code?: number, reason?: string): void;
  addEventListener(type: string, listener: (event: unknown) => void): void;
}

export interface GoogleVaultDispatchOptions {
  fetchImpl?: FetchLike;
  oidcJwks?: OidcJwks;
  nowSec?: () => number;
  webSocketPairFactory?: () => [WorkerWebSocket, WorkerWebSocket];
  webSocketResponseFactory?: (client: WorkerWebSocket, headers?: Headers) => Response;
}

function sanitizeCloseCode(code: unknown): number {
  if (typeof code !== 'number' || !Number.isInteger(code)) return 1000;
  if (code === 1000 || (code >= 3000 && code <= 4999)) return code;
  return 1000;
}

const GOOGLE_COOKIE_KDF_DOMAIN = 'sorane.google-vault.cookie.v1\u0000';

async function sealCookie(secret: string, payload: unknown): Promise<string> {
  return sealCookiePayload(GOOGLE_COOKIE_KDF_DOMAIN, secret, payload, 'dot');
}

async function unsealCookie<T>(secret: string, token: string | undefined): Promise<T | null> {
  return unsealCookiePayload<T>(GOOGLE_COOKIE_KDF_DOMAIN, secret, token, 'dot');
}

async function deriveGoogleCsrfToken(session: GoogleSessionPayload, secret: string): Promise<string> {
  const data = new TextEncoder().encode(`sorane-google-csrf:${secret}:${session.email}:${session.iat}`);
  const hash = new Uint8Array(await crypto.subtle.digest('SHA-256', data));
  return base64UrlEncodeBytes(hash.slice(0, 24));
}

function constantTimeStringEq(a: string, b: string): boolean {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++) {
    diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
  }
  return diff === 0;
}

function redactSecrets(text: string): string {
  return text
    .replace(/Bearer\s+[A-Za-z0-9._~+/=-]+/gi, 'Bearer [REDACTED]')
    .replace(/\bya29\.[A-Za-z0-9._-]+/g, '[REDACTED]')
    .replace(/\bAIza[0-9A-Za-z_-]{20,}/g, '[REDACTED]')
    .replace(/\b(?:ghp|gho|github_pat)_[A-Za-z0-9_]{12,}/g, '[REDACTED]')
    .replace(/\bsk-[A-Za-z0-9_-]{16,}/g, '[REDACTED]');
}

function isStateChangingMethod(method: string): boolean {
  return method === 'POST' || method === 'PUT' || method === 'DELETE' || method === 'PATCH';
}

function getSessionSecret(env: GoogleVaultEnv): string {
  return env.GOOGLE_SESSION_SECRET || env.GITHUB_SESSION_SECRET || '';
}

function isConfigured(env: GoogleVaultEnv): boolean {
  return Boolean(env.GOOGLE_OAUTH_CLIENT_ID && env.GOOGLE_OAUTH_CLIENT_SECRET && getSessionSecret(env));
}

function safeRedirectPath(raw: string | null): string {
  if (!raw || !raw.startsWith('/') || raw.startsWith('//')) return '/';
  return raw;
}

export async function dispatchGoogleVault(
  request: Request,
  env: GoogleVaultEnv = {},
  options: GoogleVaultDispatchOptions = {},
): Promise<Response | null> {
  const url = new URL(request.url);
  if (!url.pathname.startsWith('/api/google/')) {
    return null;
  }

  const fetchImpl = options.fetchImpl ?? fetch;
  const nowSec = options.nowSec ? options.nowSec() : Math.floor(Date.now() / 1000);
  const secret = getSessionSecret(env);

  const mobileLogin = url.pathname === `${MOBILE_PREFIX}login`;
  const mobileExchange = url.pathname === `${MOBILE_PREFIX}exchange`;
  const mobileModels = url.pathname === `${MOBILE_PREFIX}models`;
  const mobileChat = url.pathname === `${MOBILE_PREFIX}chat/completions`;
  const mobileApi = mobileModels || mobileChat;
  const mobileTicketKey = `mobile-handoff\0${secret}`;
  const mobileSessionKey = `mobile-session\0${secret}`;

  if ((url.pathname === '/api/google/auth/login' || mobileLogin) && request.method === 'GET') {
    if (!isConfigured(env)) {
      return json({ error: 'google_oauth_not_configured' }, 503);
    }
    const state = randomBase64Url(16);
    const nonce = randomBase64Url(16);
    const mobileChallenge = mobileLogin ? url.searchParams.get('code_challenge') ?? '' : undefined;
    if (mobileChallenge !== undefined && !PKCE_VALUE.test(mobileChallenge)) {
      return json({ error: 'invalid_code_challenge' }, 400);
    }
    let loopbackPort: number | undefined;
    if (mobileLogin && url.searchParams.has('loopback_port')) {
      const parsedPort = Number(url.searchParams.get('loopback_port'));
      if (!Number.isInteger(parsedPort) || parsedPort < 1024 || parsedPort > 65535) {
        return json({ error: 'invalid_loopback_port' }, 400);
      }
      loopbackPort = parsedPort;
    }
    const codeVerifier = mobileLogin ? '' : randomBase64Url(32);
    const codeChallenge = mobileChallenge ?? await pkceChallengeS256(codeVerifier);
    const includeGemini = mobileLogin || url.searchParams.get('include_gemini') === '1';
    const hostedDomain = url.searchParams.get('hd') ?? undefined;
    const redirectAfter = safeRedirectPath(url.searchParams.get('redirect'));

    const scopes = [
      'openid',
      'email',
      'profile',
    ];
    const includeDrive = !mobileLogin || loopbackPort !== undefined || url.searchParams.get('include_drive') === '1';
    if (includeDrive) scopes.push('https://www.googleapis.com/auth/drive.file');
    if (includeGemini) scopes.push(GEMINI_SCOPE);

    const redirectUri = `${url.origin}/api/google/auth/callback`;
    const authUrlObj = new URL(buildOidcAuthorizeUrl(GOOGLE_OIDC_PRESET, {
      clientId: env.GOOGLE_OAUTH_CLIENT_ID!,
      redirectUri,
      state,
      nonce,
      scope: scopes.join(' '),
      codeChallenge,
      hostedDomain,
    }));
    authUrlObj.searchParams.set('access_type', 'offline');
    if (mobileLogin) {
      authUrlObj.searchParams.set('prompt', 'select_account consent');
    } else {
      const loginCookies = parseCookies(request.headers.get('cookie'));
      const existingLoginSession = loginCookies[SESSION_COOKIE]
        ? await unsealCookie<GoogleSessionPayload>(secret, loginCookies[SESSION_COOKIE])
        : null;
      const requestedPrompt = url.searchParams.get('prompt');
      if (requestedPrompt === 'consent' || requestedPrompt === 'select_account' || requestedPrompt === 'select_account consent') {
        authUrlObj.searchParams.set('prompt', requestedPrompt);
      } else if (!existingLoginSession?.refreshToken) {
        // Google OAuth only issues refresh_token on re-auth when prompt=consent is specified.
        authUrlObj.searchParams.set('prompt', 'consent');
      }
    }
    const authUrl = authUrlObj.toString();

    const sealedState = await sealCookie(secret, {
      state,
      nonce,
      codeVerifier,
      redirectAfter,
      includeGemini,
      mobileChallenge,
      loopbackPort,
      iat: nowSec,
    } satisfies GoogleStatePayload);

    return new Response(null, {
      status: 302,
      headers: {
        Location: authUrl,
        'Set-Cookie': `${mobileLogin ? MOBILE_STATE_COOKIE : STATE_COOKIE}=${sealedState}; Max-Age=600; ${cookieFlags(request)}`,
        'Cache-Control': 'no-store',
      },
    });
  }

  const oauthCallback = url.pathname === '/api/google/auth/callback' && request.method === 'GET';
  const redeemMobile = mobileExchange && request.method === 'POST';
  if (oauthCallback || redeemMobile) {
    if (!isConfigured(env)) {
      return json({ error: 'google_oauth_not_configured' }, 503);
    }
    const cookies = parseCookies(request.headers.get('cookie'));
    let code: string;
    let codeVerifier: string;
    let savedState: GoogleStatePayload;
    if (redeemMobile) {
      const body = await readJsonObject(request, 8192).catch((error) => {
        if (error instanceof BodyTooLargeError) return null;
        throw error;
      });
      const ticket = typeof body?.ticket === 'string'
        ? await unsealCookie<{ code: string; state: GoogleStatePayload }>(mobileTicketKey, body.ticket)
        : null;
      codeVerifier = typeof body?.code_verifier === 'string' ? body.code_verifier : '';
      if (!ticket?.state.mobileChallenge || nowSec - ticket.state.iat > 600
        || !PKCE_VALUE.test(codeVerifier)
        || await pkceChallengeS256(codeVerifier) !== ticket.state.mobileChallenge) {
        return json({ error: 'invalid_mobile_handoff' }, 400);
      }
      ({ code, state: savedState } = ticket);
    } else {
      code = url.searchParams.get('code') ?? '';
      const state = url.searchParams.get('state') ?? '';
      const mobile = await unsealCookie<GoogleStatePayload>(secret, cookies[MOBILE_STATE_COOKIE]);
      const saved = mobile?.state === state
        ? mobile
        : await unsealCookie<GoogleStatePayload>(secret, cookies[STATE_COOKIE]);
      if (!saved || !state || saved.state !== state || nowSec - saved.iat > 600) {
        return json({ error: 'invalid_oauth_state' }, 400);
      }
      if (saved.mobileChallenge) {
        const query = code
          ? `challenge=${saved.mobileChallenge}&ticket=${await sealCookie(mobileTicketKey, { code, state: saved })}`
          : `challenge=${saved.mobileChallenge}&error=google_login_cancelled`;
        if (saved.loopbackPort) {
          return new Response(null, {
            status: 302,
            headers: {
              Location: `http://127.0.0.1:${saved.loopbackPort}/callback?${query}`,
              'Cache-Control': 'no-store',
              'Referrer-Policy': 'no-referrer',
              'Set-Cookie': `${MOBILE_STATE_COOKIE}=; Max-Age=0; ${cookieFlags(request)}`,
            },
          });
        }
        const htmlQuery = query.replace(/&/g, '&amp;');
        return new Response(
          `<!doctype html><html lang="ja"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>soraneDocs</title><p><a href="${MOBILE_CALLBACK}?${htmlQuery}">soraneDocs に戻る</a></p></html>`,
          { headers: {
            'Content-Type': 'text/html; charset=utf-8',
            'Cache-Control': 'no-store',
            'Content-Security-Policy': "default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
            'Referrer-Policy': 'no-referrer',
            'Set-Cookie': `${MOBILE_STATE_COOKIE}=; Max-Age=0; ${cookieFlags(request)}`,
          } },
        );
      }
      if (!code) return json({ error: 'invalid_oauth_state' }, 400);
      savedState = saved;
      codeVerifier = saved.codeVerifier;
    }

    const redirectUri = `${url.origin}/api/google/auth/callback`;
    const tokens = await exchangeOAuthCode({
      tokenEndpoint: GOOGLE_OIDC_PRESET.tokenEndpoint,
      clientId: env.GOOGLE_OAUTH_CLIENT_ID!,
      clientSecret: env.GOOGLE_OAUTH_CLIENT_SECRET!,
      code,
      codeVerifier,
      redirectUri,
      bodyFormat: 'form',
      fetchImpl,
    });
    if (!tokens) {
      return json({ error: 'google_token_exchange_failed' }, 401);
    }
    const accessToken = tokens.accessToken;
    const refreshToken = tokens.refreshToken;
    const expiresIn = tokens.expiresIn;
    const idToken = tokens.idToken ?? '';
    const grantedScope = tokens.scope ?? '';
    const hasGeminiScope = grantedScope
      ? grantedScope.split(/\s+/).includes(GEMINI_SCOPE)
      : !redeemMobile && Boolean(savedState.includeGemini);
    if (!accessToken || !idToken) {
      return json({ error: 'missing_google_tokens' }, 401);
    }

    let identity;
    try {
      identity = await verifyOidcIdToken(idToken, {
        provider: 'google',
        expectedAudience: env.GOOGLE_OAUTH_CLIENT_ID!,
        expectedNonce: savedState.nonce,
        jwks: options.oidcJwks,
        fetchImpl,
        nowSec,
      });
    } catch (err) {
      return json(
        { error: 'google_id_token_invalid', detail: err instanceof Error ? err.message : String(err) },
        401,
      );
    }

    if (redeemMobile && !hasGeminiScope) {
      return json({ error: 'gemini_scope_required' }, 403);
    }
    const existing = !redeemMobile && cookies[SESSION_COOKIE]
      ? await unsealCookie<GoogleSessionPayload>(secret, cookies[SESSION_COOKIE])
      : null;
    const email = identity.email ?? identity.username;
    const preservedRefresh = refreshToken ?? (existing?.email === email ? existing.refreshToken : undefined);
    const session: GoogleSessionPayload = {
      accessToken,
      ...(preservedRefresh ? { refreshToken: preservedRefresh } : {}),
      ...(expiresIn !== undefined ? { accessTokenExpiresAt: nowSec + expiresIn } : {}),
      ...(!redeemMobile ? { idTokenVerified: true } : {}),
      email,
      displayName: identity.displayName,
      orgDomain: identity.orgDomain,
      vaultFolderId: existing?.email === email ? existing.vaultFolderId : null,
      hasGeminiScope,
      iat: nowSec,
      exp: nowSec + SESSION_MAX_AGE,
    };
    if (redeemMobile) {
      return json({ token: await sealCookie(mobileSessionKey, session), email });
    }
    const sealedSession = await sealCookie(secret, session);
    const headers = new Headers({
      Location: savedState.redirectAfter,
      'Cache-Control': 'no-store',
    });
    headers.append('Set-Cookie', buildSetCookieHeader(SESSION_COOKIE, sealedSession, SESSION_MAX_AGE, request));
    headers.append('Set-Cookie', buildClearCookieHeader(STATE_COOKIE, request));
    return new Response(null, { status: 302, headers });
  }

  const cookies = parseCookies(request.headers.get('cookie'));
  if (url.pathname === '/api/google/auth/logout' && request.method === 'POST') {
    const origin = request.headers.get('Origin');
    if (origin && origin !== url.origin) {
      return json({ error: 'invalid_origin' }, 403);
    }
    if (request.headers.get('Sec-Fetch-Site') === 'cross-site') {
      return json({ error: 'cross_site_request_blocked' }, 403);
    }
    const logoutSession = secret
      ? await unsealCookie<GoogleSessionPayload>(secret, cookies[SESSION_COOKIE])
      : null;
    if (logoutSession && logoutSession.exp > nowSec) {
      const expectedCsrf = await deriveGoogleCsrfToken(logoutSession, secret);
      const suppliedCsrf = request.headers.get('X-Sorane-CSRF')?.trim() ?? '';
      if (!suppliedCsrf || !constantTimeStringEq(suppliedCsrf, expectedCsrf)) {
        return json({ error: 'invalid_csrf' }, 403);
      }
    }
    return json(
      { ok: true },
      200,
      { 'Set-Cookie': `${SESSION_COOKIE}=; Max-Age=0; ${cookieFlags(request)}` },
    );
  }
  if (url.pathname.startsWith(MOBILE_PREFIX) && !mobileApi) {
    return json({ error: 'not_found' }, 404);
  }
  const bearer = request.headers.get('Authorization')?.match(/^Bearer (v3\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+|(?:v2\.)?[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+)$/i)?.[1];
  const bearerSessionAuth = mobileApi || (Boolean(bearer) && (url.pathname.startsWith('/api/google/drive/') || url.pathname === '/api/google/gemini/live'));
  const session = secret
    ? bearerSessionAuth
      ? await unsealCookie<GoogleSessionPayload>(mobileSessionKey, bearer)
      : await unsealCookie<GoogleSessionPayload>(secret, cookies[SESSION_COOKIE])
    : null;
  let activeSession = session && session.exp > nowSec ? session : null;
  let refreshed = false;
  let clearExpiredCookie = false;

  if (
    activeSession
    && activeSession.refreshToken
    && activeSession.accessTokenExpiresAt !== undefined
    && nowSec >= activeSession.accessTokenExpiresAt - 60
  ) {
    const refreshResult = await refreshOAuthToken({
      tokenEndpoint: GOOGLE_OIDC_PRESET.tokenEndpoint,
      clientId: env.GOOGLE_OAUTH_CLIENT_ID!,
      clientSecret: env.GOOGLE_OAUTH_CLIENT_SECRET!,
      refreshToken: activeSession.refreshToken,
      bodyFormat: 'form',
      fetchImpl,
    });
    if (refreshResult.status === 'ok') {
      const { idToken: _legacyIdToken, ...restSession } = activeSession;
      activeSession = {
        ...restSession,
        accessToken: refreshResult.tokens.accessToken,
        refreshToken: refreshResult.tokens.refreshToken ?? activeSession.refreshToken,
        accessTokenExpiresAt: nowSec + (refreshResult.tokens.expiresIn ?? 3600),
        idTokenVerified: Boolean(activeSession.idTokenVerified || activeSession.idToken),
        exp: bearerSessionAuth ? activeSession.exp : nowSec + SESSION_MAX_AGE,
      };
      refreshed = true;
    } else if (refreshResult.status === 'invalid_grant') {
      activeSession = null;
      if (!bearerSessionAuth) clearExpiredCookie = true;
    }
  } else if (
    activeSession
    && !activeSession.refreshToken
    && activeSession.accessTokenExpiresAt !== undefined
    && activeSession.accessTokenExpiresAt <= nowSec
  ) {
    activeSession = null;
    if (!bearerSessionAuth) clearExpiredCookie = true;
  }

  if (bearerSessionAuth && activeSession?.accessTokenExpiresAt !== undefined
    && activeSession.accessTokenExpiresAt <= nowSec) {
    return json({ error: 'unauthorized' }, 401);
  }

  const withRefreshedCookie = async (res: Response): Promise<Response> => {
    if (clearExpiredCookie && !res.headers.has('set-cookie') && res.status !== 101) {
      const headers = new Headers(res.headers);
      headers.append('Set-Cookie', buildClearCookieHeader(SESSION_COOKIE, request));
      return new Response(res.body, { status: res.status, statusText: res.statusText, headers });
    }
    if (!refreshed || !activeSession || res.headers.has('set-cookie') || res.status === 101) return res;
    const sealed = await sealCookie(bearerSessionAuth ? mobileSessionKey : secret, activeSession);
    const headers = new Headers(res.headers);
    if (bearerSessionAuth) {
      headers.set(MOBILE_SESSION_HEADER, sealed);
    } else {
      headers.append('Set-Cookie', buildSetCookieHeader(SESSION_COOKIE, sealed, SESSION_MAX_AGE, request));
    }
    return new Response(res.body, { status: res.status, statusText: res.statusText, headers });
  };

  if (url.pathname === '/api/google/auth/session' && request.method === 'GET') {
    if (!activeSession) {
      return withRefreshedCookie(json({
        authenticated: false,
        configured: isConfigured(env),
        include_gemini: false,
        has_refresh_token: false,
      }));
    }
    const csrf = await deriveGoogleCsrfToken(activeSession, secret);
    return withRefreshedCookie(json({
      authenticated: true,
      configured: isConfigured(env),
      email: activeSession.email,
      display_name: activeSession.displayName,
      org_domain: activeSession.orgDomain ?? null,
      vault_folder_id: activeSession.vaultFolderId,
      has_id_token: Boolean(activeSession.idTokenVerified || activeSession.idToken),
      has_refresh_token: Boolean(activeSession.refreshToken),
      include_gemini: Boolean(activeSession.hasGeminiScope),
      csrf,
    }));
  }

  if (!activeSession) {
    if (url.pathname.startsWith('/api/google/gemini/')) {
      return withRefreshedCookie(
        json({ error: isConfigured(env) ? 'google_login_required' : 'google_oauth_not_configured' }, 401),
      );
    }
    return withRefreshedCookie(json({ error: 'unauthorized' }, 401));
  }

  if (!bearerSessionAuth && isStateChangingMethod(request.method)) {
    const origin = request.headers.get('Origin');
    if (origin && origin !== url.origin) {
      return withRefreshedCookie(json({ error: 'invalid_origin' }, 403));
    }
    if (request.headers.get('Sec-Fetch-Site') === 'cross-site') {
      return withRefreshedCookie(json({ error: 'cross_site_request_blocked' }, 403));
    }
    const expectedCsrf = await deriveGoogleCsrfToken(activeSession, secret);
    const suppliedCsrf = request.headers.get('X-Sorane-CSRF')?.trim() ?? '';
    if (!suppliedCsrf || !constantTimeStringEq(suppliedCsrf, expectedCsrf)) {
      return withRefreshedCookie(json({ error: 'invalid_csrf' }, 403));
    }
  }

  const response = await (async (): Promise<Response> => {

  if (url.pathname === '/api/google/drive/vault/init' && request.method === 'POST') {
    const body = await readJsonObject(request, 4 * 1024).catch((err) => {
      if (err instanceof BodyTooLargeError) return 'too_large' as const;
      throw err;
    });
    if (body === 'too_large') return json({ error: 'payload_too_large' }, 413);
    const folderName = typeof body?.folder_name === 'string' && body.folder_name.trim()
      ? body.folder_name.trim().slice(0, 64)
      : 'soraneDocs';

    const query = `name = '${folderName.replace(/'/g, "\\'")}' and mimeType = 'application/vnd.google-apps.folder' and trashed = false`;
    const searchUrl = `${DRIVE_API}/files?q=${encodeURIComponent(query)}&fields=files(id,name)&pageSize=1`;
    const searchRes = await fetchImpl(searchUrl, {
      headers: { authorization: `Bearer ${activeSession.accessToken}` },
    });
    if (!searchRes.ok) {
      return json({ error: 'drive_search_failed', status: searchRes.status }, 502);
    }
    const searchData = (await searchRes.json()) as { files?: Array<{ id: string; name: string }> };
    let folderId = searchData.files?.[0]?.id ?? '';

    if (!folderId) {
      const createRes = await fetchImpl(`${DRIVE_API}/files`, {
        method: 'POST',
        headers: {
          authorization: `Bearer ${activeSession.accessToken}`,
          'content-type': 'application/json',
        },
        body: JSON.stringify({
          name: folderName,
          mimeType: 'application/vnd.google-apps.folder',
        }),
      });
      if (!createRes.ok) {
        return json({ error: 'drive_create_folder_failed', status: createRes.status }, 502);
      }
      const created = (await createRes.json()) as { id?: string };
      folderId = created.id ?? '';
    }

    const updatedSession: GoogleSessionPayload = { ...activeSession, vaultFolderId: folderId };
    const sealed = await sealCookie(secret, updatedSession);
    return json(
      { ok: true, folder_id: folderId, folder_name: folderName },
      200,
      { 'Set-Cookie': `${SESSION_COOKIE}=${sealed}; Max-Age=${SESSION_MAX_AGE}; ${cookieFlags(request)}` },
    );
  }

  if (url.pathname === '/api/google/drive/files' && request.method === 'GET') {
    const folderId = url.searchParams.get('folder_id') ?? activeSession.vaultFolderId ?? '';
    if (!SAFE_FILE_ID_RE.test(folderId)) {
      return json({ error: 'vault_not_initialized' }, 400);
    }
    const q = `'${folderId}' in parents and trashed = false`;
    const listUrl = `${DRIVE_API}/files?q=${encodeURIComponent(q)}&fields=files(id,name,mimeType,modifiedTime,size)&orderBy=modifiedTime desc`;
    const res = await fetchImpl(listUrl, {
      headers: { authorization: `Bearer ${activeSession.accessToken}` },
    });
    if (!res.ok) return json({ error: 'drive_list_failed', status: res.status }, 502);
    return json(await res.json(), 200);
  }

  if (url.pathname === '/api/google/drive/file' && request.method === 'GET') {
    const fileId = url.searchParams.get('id') ?? '';
    if (!SAFE_FILE_ID_RE.test(fileId)) {
      return json({ error: 'invalid_file_id' }, 400);
    }
    const res = await fetchImpl(`${DRIVE_API}/files/${fileId}?alt=media`, {
      headers: { authorization: `Bearer ${activeSession.accessToken}` },
    });
    if (!res.ok) return json({ error: 'drive_read_failed', status: res.status }, res.status === 404 ? 404 : 502);
    const bytes = await readBody(res as unknown as Request, MAX_DRIVE_UPLOAD_BYTES)
      .catch((err) => (err instanceof BodyTooLargeError ? 'too_large' as const : null));
    if (bytes === 'too_large') return json({ error: 'file_too_large' }, 413);
    if (!bytes) return json({ error: 'drive_read_failed' }, 502);
    return new Response(bytes, {
      status: 200,
      headers: {
        'content-type': res.headers.get('content-type') ?? 'application/octet-stream',
        'x-content-type-options': 'nosniff',
        'content-disposition': 'attachment',
        'content-security-policy': "sandbox; default-src 'none'",
        'cache-control': 'no-store',
      },
    });
  }

  if (url.pathname === '/api/google/drive/file' && request.method === 'PUT') {
    const fileId = url.searchParams.get('id') ?? '';
    const fileName = url.searchParams.get('name') ?? '';
    const folderId = url.searchParams.get('folder_id') ?? activeSession.vaultFolderId ?? '';
    const mimeType = url.searchParams.get('mime_type') ?? 'application/octet-stream';

    const rawBytes = await readBody(request, MAX_DRIVE_UPLOAD_BYTES).catch((err) => {
      if (err instanceof BodyTooLargeError) return 'too_large' as const;
      throw err;
    });
    if (rawBytes === 'too_large') return json({ error: 'payload_too_large' }, 413);

    if (fileId) {
      if (!SAFE_FILE_ID_RE.test(fileId)) return json({ error: 'invalid_file_id' }, 400);
      const patchRes = await fetchImpl(`${DRIVE_UPLOAD_API}/files/${fileId}?uploadType=media`, {
        method: 'PATCH',
        headers: {
          authorization: `Bearer ${activeSession.accessToken}`,
          'content-type': mimeType,
        },
        body: rawBytes,
      });
      if (!patchRes.ok) return json({ error: 'drive_update_failed', status: patchRes.status }, 502);
      return json(await patchRes.json(), 200);
    }

    if (!fileName || !SAFE_FILE_ID_RE.test(folderId)) {
      return json({ error: 'missing_name_or_vault_folder' }, 400);
    }

    const boundary = `sorane_${randomBase64Url(12)}`;
    const metadataPart = JSON.stringify({ name: fileName, parents: [folderId], mimeType });
    const encoder = new TextEncoder();
    const head = encoder.encode(
      `--${boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n${metadataPart}\r\n--${boundary}\r\nContent-Type: ${mimeType}\r\n\r\n`,
    );
    const tail = encoder.encode(`\r\n--${boundary}--`);
    const bodyBytes = new Uint8Array(head.length + rawBytes.byteLength + tail.length);
    bodyBytes.set(head, 0);
    bodyBytes.set(new Uint8Array(rawBytes), head.length);
    bodyBytes.set(tail, head.length + rawBytes.byteLength);

    const createRes = await fetchImpl(`${DRIVE_UPLOAD_API}/files?uploadType=multipart`, {
      method: 'POST',
      headers: {
        authorization: `Bearer ${activeSession.accessToken}`,
        'content-type': `multipart/related; boundary=${boundary}`,
      },
      body: bodyBytes.buffer,
    });
    if (!createRes.ok) return json({ error: 'drive_upload_failed', status: createRes.status }, 502);
    return json(await createRes.json(), 201);
  }

  if ((url.pathname === '/api/google/gemini/models' || mobileModels) && request.method === 'GET') {
    if (activeSession.hasGeminiScope === false) {
      return json({ error: 'gemini_scope_required' }, 403);
    }
    try {
      type RawGeminiModel = { name?: string; displayName?: string; supportedGenerationMethods?: string[] };
      const allModels: RawGeminiModel[] = [];
      let pageToken = '';
      let firstOk = false;
      for (let page = 0; page < 3; page++) {
        const modelsUrl = pageToken
          ? `${GEMINI_API}/models?pageToken=${encodeURIComponent(pageToken)}`
          : `${GEMINI_API}/models`;
        const modelsRes = await fetchImpl(modelsUrl, {
          headers: { authorization: `Bearer ${activeSession.accessToken}` },
        });
        if (modelsRes.status === 401 || modelsRes.status === 403) {
          return json({ error: 'gemini_scope_required' }, 403);
        }
        if (!modelsRes.ok) break;
        firstOk = true;
        const data = (await modelsRes.json()) as {
          models?: RawGeminiModel[];
          nextPageToken?: string;
        };
        if (Array.isArray(data.models)) {
          allModels.push(...data.models);
        }
        if (typeof data.nextPageToken === 'string' && data.nextPageToken) {
          pageToken = data.nextPageToken;
        } else {
          break;
        }
      }

      if (firstOk) {
        const listed = allModels
          .filter((m) =>
            typeof m.name === 'string'
            && m.name.startsWith('models/gemini-')
            && (!Array.isArray(m.supportedGenerationMethods)
              || m.supportedGenerationMethods.includes('generateContent')),
          )
          .map((m) => {
            const key = m.name!.slice('models/'.length);
            return {
              key,
              label: typeof m.displayName === 'string' && m.displayName ? m.displayName : key,
              fast: key.includes('flash'),
            };
          })
          // Google can still list retired models and models that generate non-text output.
          .filter(({ key }) => !LEGACY_GEMINI_CHAT_MODEL.test(key) && !NON_TEXT_GEMINI_MODEL.test(key));

        const liveListed = allModels
          .filter((m) =>
            typeof m.name === 'string'
            && m.name.startsWith('models/gemini-')
            && Array.isArray(m.supportedGenerationMethods)
            && m.supportedGenerationMethods.some((method) => method.toLowerCase() === 'bidigeneratecontent'),
          )
          .map((m) => {
            const key = m.name!.slice('models/'.length);
            return {
              key,
              label: typeof m.displayName === 'string' && m.displayName ? m.displayName : key,
              fast: key.includes('flash') || key.includes('live'),
            };
          });

        const liveModelsOut = liveListed.length > 0 ? liveListed : [DEFAULT_GEMINI_LIVE_MODEL];
        const defaultLiveModel = liveModelsOut.find((m) => m.key === 'gemini-3.8-live')
          ?? liveModelsOut.find((m) => m.key.includes('live') && !m.key.includes('extended-thinking'))
          ?? liveModelsOut.find((m) => m.key.includes('native-audio'))
          ?? liveModelsOut[0];

        if (listed.length > 0) {
          const defaultModel = listed.find((m) => m.key === DEFAULT_GEMINI_MODEL.key)
            ?? listed.find((m) => m.fast)
            ?? listed[0];
          const csrf = await deriveGoogleCsrfToken(activeSession, secret);
          return json({
            models: listed,
            default_model: defaultModel.key,
            completion_model: defaultModel.key,
            live_models: liveModelsOut,
            default_live_model: defaultLiveModel.key,
            csrf,
          });
        }
      }
    } catch {
      // Fall back to curated Gemini models on transient catalog fetch errors.
    }
    const csrf = await deriveGoogleCsrfToken(activeSession, secret);
    return json({
      models: [DEFAULT_GEMINI_MODEL],
      default_model: DEFAULT_GEMINI_MODEL.key,
      completion_model: DEFAULT_GEMINI_MODEL.key,
      live_models: [DEFAULT_GEMINI_LIVE_MODEL],
      default_live_model: DEFAULT_GEMINI_LIVE_MODEL.key,
      csrf,
    });
  }

  if ((url.pathname === '/api/google/gemini/stream' || mobileChat) && request.method === 'POST') {
    if (activeSession.hasGeminiScope === false) {
      return json({ error: 'gemini_scope_required' }, 403);
    }
    const body = await readJsonObject(request, MAX_GEMINI_REQ_BYTES).catch((err) => {
      if (err instanceof BodyTooLargeError) return 'too_large' as const;
      throw err;
    });
    if (body === 'too_large') return json({ error: 'payload_too_large' }, 413);
    if (!body) return json({ error: 'invalid_json' }, 400);

    const model = typeof body.model === 'string' && body.model.trim() ? body.model.trim() : DEFAULT_GEMINI_MODEL.key;
    if (!SAFE_MODEL_RE.test(model)) {
      return json({ error: 'invalid_model' }, 400);
    }
    const sanitizeSchema = (schema: unknown): unknown => {
      if (!schema || typeof schema !== 'object' || Array.isArray(schema)) return schema;
      const obj = schema as Record<string, unknown>;
      const out: Record<string, unknown> = {};
      for (const [k, v] of Object.entries(obj)) {
        if (k === '$schema' || k === 'additionalProperties') continue;
        if (k === 'properties' && v && typeof v === 'object' && !Array.isArray(v)) {
          const props: Record<string, unknown> = {};
          for (const [pk, pv] of Object.entries(v as Record<string, unknown>)) {
            props[pk] = sanitizeSchema(pv);
          }
          out[k] = props;
        } else if (k === 'items') {
          out[k] = sanitizeSchema(v);
        } else {
          out[k] = v;
        }
      }
      return out;
    };

    const rawMessages = Array.isArray(body.messages) ? body.messages : [];
    const contents: Array<{ role: 'user' | 'model'; parts: Array<Record<string, unknown>> }> = [];
    const systemTexts: string[] = [];
    const toolCalls = new Map<string, { name: string; id?: string }>();
    let toolResponses: Array<Record<string, unknown>> | undefined;

    for (const item of rawMessages) {
      if (!item || typeof item !== 'object') continue;
      const msg = item as {
        role?: unknown;
        content?: unknown;
        tool_calls?: unknown;
        tool_call_id?: unknown;
        name?: unknown;
        gemini_parts?: unknown;
      };
      if (msg.role !== 'tool') toolResponses = undefined;
      const text = typeof msg.content === 'string' ? msg.content : '';
      if (msg.role === 'system') {
        if (text) systemTexts.push(text);
      } else if (msg.role === 'assistant') {
        const nativeParts = Array.isArray(msg.gemini_parts)
          ? msg.gemini_parts.filter((part) => part && typeof part === 'object' && !Array.isArray(part))
          : [];
        const nativeCalls = nativeParts.flatMap((part) => part.functionCall?.name ? [part.functionCall] : []);
        const parts: Array<Record<string, unknown>> = [...nativeParts];
        if (parts.length === 0 && text) parts.push({ text });
        toolCalls.clear();
        if (Array.isArray(msg.tool_calls)) {
          for (const tc of msg.tool_calls) {
            if (!tc || typeof tc !== 'object') continue;
            const call = tc as { id?: unknown; function?: { name?: unknown; arguments?: unknown } };
            const fnName = typeof call.function?.name === 'string' ? call.function.name : '';
            if (!fnName) continue;
            const nativeCall = nativeCalls.shift();
            if (typeof call.id === 'string' && call.id) {
              toolCalls.set(call.id, {
                name: fnName,
                id: typeof nativeCall?.id === 'string' ? nativeCall.id : undefined,
              });
            }
            if (nativeParts.length > 0) continue;
            let argsObj: Record<string, unknown> = {};
            if (typeof call.function?.arguments === 'string' && call.function.arguments.trim()) {
              try {
                const parsed = JSON.parse(call.function.arguments);
                if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
                  argsObj = parsed as Record<string, unknown>;
                }
              } catch {
                // Keep empty args on invalid JSON
              }
            }
            parts.push({ functionCall: { name: fnName, args: argsObj } });
          }
        }
        if (parts.length > 0) {
          contents.push({ role: 'model', parts });
        }
      } else if (msg.role === 'tool') {
        const callId = typeof msg.tool_call_id === 'string' ? msg.tool_call_id : '';
        const call = toolCalls.get(callId);
        const fnName = call?.name ?? (typeof msg.name === 'string' ? msg.name : 'tool');
        let responseObj: Record<string, unknown> = { result: text };
        if (text.trim().startsWith('{')) {
          try {
            const parsed = JSON.parse(text);
            if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
              responseObj = parsed as Record<string, unknown>;
            }
          } catch {
            // Keep string wrapper
          }
        }
        if (!toolResponses) {
          toolResponses = [];
          contents.push({ role: 'user', parts: toolResponses });
        }
        toolResponses.push({
          functionResponse: { name: fnName, response: responseObj, ...(call?.id && { id: call.id }) },
        });
      } else if (msg.role === 'user') {
        if (text) {
          contents.push({ role: 'user', parts: [{ text }] });
        }
      }
    }
    if (contents.length === 0) {
      return json({ error: 'invalid_message' }, 400);
    }

    const geminiPayload: Record<string, unknown> = { contents };
    if (systemTexts.length > 0) {
      geminiPayload.systemInstruction = { parts: [{ text: systemTexts.join('\n\n') }] };
    }
    if (Array.isArray(body.tools) && body.tools.length > 0) {
      const declarations: Array<Record<string, unknown>> = [];
      for (const tool of body.tools) {
        if (!tool || typeof tool !== 'object') continue;
        const fn = (tool as { function?: { name?: unknown; description?: unknown; parameters?: unknown } }).function;
        if (!fn || typeof fn.name !== 'string' || !fn.name) continue;
        const decl: Record<string, unknown> = {
          name: fn.name,
          description: typeof fn.description === 'string' ? fn.description : '',
        };
        if (fn.parameters && typeof fn.parameters === 'object') {
          decl.parameters = sanitizeSchema(fn.parameters);
        }
        declarations.push(decl);
      }
      if (declarations.length > 0) {
        geminiPayload.tools = [{ functionDeclarations: declarations }];
      }
    }

    const geminiRes = await fetchImpl(
      `${GEMINI_API}/models/${encodeURIComponent(model)}:streamGenerateContent?alt=sse`,
      {
        method: 'POST',
        headers: {
          authorization: `Bearer ${activeSession.accessToken}`,
          'content-type': 'application/json',
        },
        body: JSON.stringify(geminiPayload),
      },
    );
    if (!geminiRes.ok) {
      const detail = redactSecrets(await geminiRes.text().catch(() => '')).slice(0, 240);
      if (geminiRes.status === 401 || geminiRes.status === 403) {
        return json({ error: 'gemini_scope_required', detail }, 403);
      }
      if (geminiRes.status === 429) {
        return json({ error: 'rate_limited', detail }, 429);
      }
      return json({ error: 'ai_failed', detail: detail || `HTTP ${geminiRes.status}` }, 502);
    }
    if (!geminiRes.body) {
      return json({ error: 'ai_failed' }, 502);
    }

    const encoder = new TextEncoder();
    const decoder = new TextDecoder();
    let buffer = '';
    let nextToolIndex = 0;
    let finished = false;
    const emitGeminiData = (raw: string, controller: TransformStreamDefaultController<Uint8Array>) => {
      if (!raw || finished) return;
      if (raw === '[DONE]') return;
      try {
        const parsed = JSON.parse(raw) as {
          promptFeedback?: { blockReason?: string };
          error?: { message?: string };
          candidates?: Array<{
            finishReason?: string;
            content?: {
              parts?: Array<{
                text?: string;
                thought?: boolean;
                functionCall?: { name?: string; args?: unknown };
              }>;
            };
          }>;
        };
        if (parsed.error) {
          controller.enqueue(encoder.encode(`data: ${JSON.stringify({ error: { message: parsed.error.message || 'ai_failed' } })}\n\n`));
          finished = true;
          return;
        }
        const candidate = parsed.candidates?.[0];
        const parts = candidate?.content?.parts ?? [];
        for (const part of parts) {
          const delta: Record<string, unknown> = { gemini_parts: [part] };
          if (typeof part.text === 'string' && part.text && !part.thought) {
            delta.content = part.text;
          }
          const call = part.functionCall;
          if (typeof call?.name === 'string' && call.name) {
            const index = nextToolIndex++;
            delta.tool_calls = [{
              index,
              id: `call_${index}_${call.name}`,
              function: { name: call.name, arguments: JSON.stringify(call.args ?? {}) },
            }];
          }
          controller.enqueue(encoder.encode(`data: ${JSON.stringify({ choices: [{ delta }] })}\n\n`));
        }
        const reason = candidate?.finishReason ?? parsed.promptFeedback?.blockReason;
        if (reason && reason !== 'FINISH_REASON_UNSPECIFIED' && reason !== 'BLOCK_REASON_UNSPECIFIED') {
          const finishReason = reason === 'STOP' ? (nextToolIndex > 0 ? 'tool_calls' : 'stop')
            : reason === 'MAX_TOKENS' ? 'length'
            : ['SAFETY', 'RECITATION', 'BLOCKLIST', 'PROHIBITED_CONTENT', 'SPII', 'IMAGE_SAFETY'].includes(reason)
              ? 'content_filter'
              : reason.toLowerCase();
          controller.enqueue(encoder.encode(`data: ${JSON.stringify({ choices: [{ delta: {}, finish_reason: finishReason }] })}\n\n`));
          finished = true;
          controller.enqueue(encoder.encode('data: [DONE]\n\n'));
        }
      } catch {
        // Ignore malformed SSE JSON. A missing terminal event remains an incomplete stream.
      }
    };

    const transform = new TransformStream<Uint8Array, Uint8Array>({
      transform(chunk, controller) {
        buffer += decoder.decode(chunk, { stream: true });
        let nl = buffer.indexOf('\n');
        while (nl !== -1) {
          const line = buffer.slice(0, nl).replace(/\r$/, '');
          buffer = buffer.slice(nl + 1);
          if (line.startsWith('data:')) {
            emitGeminiData(line.slice(5).trim(), controller);
          }
          nl = buffer.indexOf('\n');
        }
      },
      flush(controller) {
        buffer += decoder.decode();
        if (buffer.trim().startsWith('data:')) {
          emitGeminiData(buffer.trim().slice(5).trim(), controller);
        }
      },
    });

    return new Response(geminiRes.body.pipeThrough(transform), {
      status: 200,
      headers: {
        'content-type': 'text/event-stream; charset=utf-8',
        'cache-control': 'no-store',
      },
    });
  }

  if (url.pathname === '/api/google/gemini/generate' && request.method === 'POST') {
    if (activeSession.hasGeminiScope === false) {
      return json({ error: 'gemini_scope_required' }, 403);
    }
    const body = await readJsonObject(request, MAX_GEMINI_REQ_BYTES).catch((err) => {
      if (err instanceof BodyTooLargeError) return 'too_large' as const;
      throw err;
    });
    if (body === 'too_large') return json({ error: 'payload_too_large' }, 413);
    if (!body) return json({ error: 'invalid_json' }, 400);

    const model = typeof body.model === 'string' ? body.model : DEFAULT_GEMINI_MODEL.key;
    if (!SAFE_MODEL_RE.test(model)) {
      return json({ error: 'invalid_model_name' }, 400);
    }
    const payload = body.request;
    if (!payload || typeof payload !== 'object') {
      return json({ error: 'missing_gemini_request' }, 400);
    }

    const geminiRes = await fetchImpl(`${GEMINI_API}/models/${encodeURIComponent(model)}:generateContent`, {
      method: 'POST',
      headers: {
        authorization: `Bearer ${activeSession.accessToken}`,
        'content-type': 'application/json',
      },
      body: JSON.stringify(payload),
    });
    if (!geminiRes.ok) {
      if (geminiRes.status === 401 || geminiRes.status === 403) {
        return json({ error: 'gemini_scope_required' }, 403);
      }
      if (geminiRes.status === 429) {
        return json({ error: 'rate_limited' }, 429);
      }
      return json({ error: 'ai_failed', status: geminiRes.status }, 502);
    }
    const text = await geminiRes.text();
    return new Response(text, {
      status: geminiRes.status,
      headers: { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store' },
    });
  }

  if (url.pathname === '/api/google/gemini/live' && request.method === 'GET') {
    const origin = request.headers.get('Origin');
    if (origin && origin !== url.origin) {
      return json({ error: 'invalid_origin' }, 403);
    }
    if (activeSession.hasGeminiScope === false) {
      return json({ error: 'gemini_scope_required' }, 403);
    }
    if (request.headers.get('Upgrade')?.toLowerCase() !== 'websocket') {
      return json({ error: 'upgrade_required' }, 426);
    }

    const upstreamRes = await fetchImpl(GEMINI_LIVE_WS_URL, {
      headers: {
        Upgrade: 'websocket',
        Authorization: `Bearer ${activeSession.accessToken}`,
      },
    });
    const upstreamWs = (upstreamRes as unknown as { webSocket?: WorkerWebSocket }).webSocket;
    if (upstreamRes.status !== 101 || !upstreamWs) {
      if (upstreamRes.status === 401 || upstreamRes.status === 403) {
        return json({ error: 'gemini_scope_required' }, 403);
      }
      return json({ error: 'gemini_live_upstream_failed', status: upstreamRes.status }, 502);
    }

    const [clientWs, serverWs] = options.webSocketPairFactory
      ? options.webSocketPairFactory()
      : (() => {
          const PairCtor = (globalThis as unknown as {
            WebSocketPair?: new () => { 0: WorkerWebSocket; 1: WorkerWebSocket };
          }).WebSocketPair;
          if (!PairCtor) {
            throw new Error('WebSocketPair is not available in this runtime.');
          }
          const pair = new PairCtor();
          return [pair[0], pair[1]] as [WorkerWebSocket, WorkerWebSocket];
        })();

    upstreamWs.accept();
    serverWs.accept();

    let closed = false;
    const closeBoth = (code?: unknown, reason?: unknown) => {
      if (closed) return;
      closed = true;
      const safeCode = sanitizeCloseCode(code);
      const safeReason = typeof reason === 'string' ? reason.slice(0, 120) : '';
      try {
        serverWs.close(safeCode, safeReason);
      } catch {
        // Ignore already-closed client socket
      }
      try {
        upstreamWs.close(safeCode, safeReason);
      } catch {
        // Ignore already-closed upstream socket
      }
    };

    serverWs.addEventListener('message', (event) => {
      if (closed) return;
      const data = (event as { data?: string | ArrayBuffer | ArrayBufferView })?.data;
      if (data === undefined) return;
      try {
        upstreamWs.send(data);
      } catch {
        closeBoth(1011, 'upstream_send_failed');
      }
    });
    upstreamWs.addEventListener('message', (event) => {
      if (closed) return;
      const data = (event as { data?: string | ArrayBuffer | ArrayBufferView })?.data;
      if (data === undefined) return;
      try {
        serverWs.send(data);
      } catch {
        closeBoth(1011, 'client_send_failed');
      }
    });
    serverWs.addEventListener('close', (event) => {
      const ev = event as { code?: unknown; reason?: unknown };
      closeBoth(ev?.code, ev?.reason);
    });
    upstreamWs.addEventListener('close', (event) => {
      const ev = event as { code?: unknown; reason?: unknown };
      closeBoth(ev?.code, ev?.reason);
    });
    serverWs.addEventListener('error', () => closeBoth(1011, 'client_socket_error'));
    upstreamWs.addEventListener('error', () => closeBoth(1011, 'upstream_socket_error'));

    let responseHeaders: Headers | undefined;
    if (refreshed && activeSession) {
      const sealed = await sealCookie(bearerSessionAuth ? mobileSessionKey : secret, activeSession);
      responseHeaders = new Headers();
      if (bearerSessionAuth) {
        responseHeaders.set(MOBILE_SESSION_HEADER, sealed);
      } else {
        responseHeaders.append('Set-Cookie', `${SESSION_COOKIE}=${sealed}; Max-Age=${SESSION_MAX_AGE}; ${cookieFlags(request)}`);
      }
    }

    if (options.webSocketResponseFactory) {
      return options.webSocketResponseFactory(clientWs, responseHeaders);
    }
    return new Response(null, {
      status: 101,
      webSocket: clientWs,
      ...(responseHeaders ? { headers: responseHeaders } : {}),
    } as ResponseInit);
  }

  return json({ error: 'not_found' }, 404);
  })();
  return withRefreshedCookie(response);
}
