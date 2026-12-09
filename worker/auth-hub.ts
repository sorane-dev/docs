// SPDX-License-Identifier: AGPL-3.0-only
// Unified authentication session hub for soraneDocs Web.
// Aggregates Google OIDC and GitHub App OAuth session state (and forwards any
// refreshed/cleared HttpOnly Set-Cookie headers) behind `/api/auth/session` and `/api/auth/logout`.

import { dispatchGitHubVault, type GitHubVaultEnv } from './github-vault.js';
import {
  dispatchGoogleVault,
  type GoogleVaultDispatchOptions,
  type GoogleVaultEnv,
} from './google-vault.js';

export type AuthHubEnv = GitHubVaultEnv & GoogleVaultEnv;

function forwardSetCookies(source: Response | null, target: Headers): void {
  if (!source) return;
  for (const [k, v] of source.headers.entries()) {
    if (k.toLowerCase() === 'set-cookie') {
      target.append('Set-Cookie', v);
    }
  }
}

export async function dispatchAuthHub(
  request: Request,
  env: AuthHubEnv = {},
  googleOptions: GoogleVaultDispatchOptions = {},
): Promise<Response | null> {
  const url = new URL(request.url);
  if (!url.pathname.startsWith('/api/auth/')) {
    return null;
  }

  const cookieHeader = request.headers.get('cookie');
  const forwardedHeaders = new Headers();
  if (cookieHeader) forwardedHeaders.set('Cookie', cookieHeader);

  if (url.pathname === '/api/auth/session' && request.method === 'GET') {
    const [googleRes, githubRes] = await Promise.all([
      dispatchGoogleVault(
        new Request(`${url.origin}/api/google/auth/session`, {
          method: 'GET',
          headers: forwardedHeaders,
        }),
        env,
        googleOptions,
      ),
      dispatchGitHubVault(
        new Request(`${url.origin}/api/github/session`, {
          method: 'GET',
          headers: forwardedHeaders,
        }),
        env,
      ),
    ]);

    const googleData = googleRes
      ? ((await googleRes.json().catch(() => ({}))) as Record<string, unknown>)
      : { authenticated: false, configured: false, include_gemini: false, has_refresh_token: false };
    const githubData = githubRes
      ? ((await githubRes.json().catch(() => ({}))) as Record<string, unknown>)
      : { configured: false, loggedIn: false, login: null, vault: null, installUrl: null };

    const headers = new Headers({
      'Content-Type': 'application/json; charset=utf-8',
      'Cache-Control': 'no-store',
    });
    forwardSetCookies(googleRes, headers);
    forwardSetCookies(githubRes, headers);

    return new Response(
      JSON.stringify({
        google: {
          configured: Boolean(googleData.configured),
          authenticated: Boolean(googleData.authenticated),
          email: typeof googleData.email === 'string' ? googleData.email : null,
          display_name: typeof googleData.display_name === 'string' ? googleData.display_name : null,
          org_domain: typeof googleData.org_domain === 'string' ? googleData.org_domain : null,
          vault_folder_id: typeof googleData.vault_folder_id === 'string' ? googleData.vault_folder_id : null,
          include_gemini: Boolean(googleData.include_gemini),
          has_refresh_token: Boolean(googleData.has_refresh_token),
        },
        github: {
          configured: Boolean(githubData.configured),
          authenticated: Boolean(githubData.loggedIn),
          login: typeof githubData.login === 'string' ? githubData.login : null,
          vault: githubData.vault ?? null,
          install_url: typeof githubData.installUrl === 'string' ? githubData.installUrl : null,
        },
      }),
      { status: 200, headers },
    );
  }

  if (url.pathname === '/api/auth/logout' && request.method === 'POST') {
    const [googleRes, githubRes] = await Promise.all([
      dispatchGoogleVault(
        new Request(`${url.origin}/api/google/auth/logout`, {
          method: 'POST',
          headers: forwardedHeaders,
        }),
        env,
        googleOptions,
      ),
      dispatchGitHubVault(
        new Request(`${url.origin}/auth/github/logout`, {
          method: 'POST',
          headers: forwardedHeaders,
        }),
        env,
      ),
    ]);

    const headers = new Headers({
      'Content-Type': 'application/json; charset=utf-8',
      'Cache-Control': 'no-store',
    });
    forwardSetCookies(googleRes, headers);
    forwardSetCookies(githubRes, headers);

    return new Response(JSON.stringify({ ok: true }), { status: 200, headers });
  }

  return new Response(JSON.stringify({ error: 'not_found' }), {
    status: 404,
    headers: { 'Content-Type': 'application/json; charset=utf-8', 'Cache-Control': 'no-store' },
  });
}
