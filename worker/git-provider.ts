// SPDX-License-Identifier: AGPL-3.0-only
// Unified GitHub and GitLab (SaaS + self-hosted) provider adapter for
// Distributed Document Delivery account binding and mirror storage.

export type GitProviderKind = 'github' | 'gitlab';

export interface GitProviderConfig {
  kind: GitProviderKind;
  /** Hostname such as 'github.com', 'gitlab.com', or 'gitlab.example.lg.jp' */
  host: string;
  clientId: string;
  clientSecret: string;
  redirectUri: string;
}

export interface GitAccountProfile {
  provider: GitProviderKind;
  host: string;
  accountId: string;
  username: string;
  displayName: string;
  /** Canonical account subject string, e.g. 'github:masanork' or 'gitlab:gitlab.com:masanork' */
  subject: string;
}

export interface GitMirrorTarget {
  provider: GitProviderKind;
  host: string;
  /** GitHub: 'owner/repo', GitLab: numeric project ID or URL-encoded 'group/project' */
  repository: string;
  branch: string;
  path: string;
}

export type FetchLike = (input: string, init?: RequestInit) => Promise<Response>;

const SAFE_HOST_RE = /^[a-z0-9.-]{1,120}$/i;

export function normalizeGitHost(kind: GitProviderKind, host?: string): string {
  const fallback = kind === 'github' ? 'github.com' : 'gitlab.com';
  const trimmed = (host ?? fallback).trim().toLowerCase();
  if (!SAFE_HOST_RE.test(trimmed)) {
    throw new Error(`Invalid git provider host: ${trimmed}`);
  }
  return trimmed;
}

export function formatAccountSubject(kind: GitProviderKind, host: string, username: string): string {
  const normHost = normalizeGitHost(kind, host);
  const cleanUser = username.trim();
  if (!cleanUser) throw new Error('Empty username');
  if (kind === 'github' && normHost === 'github.com') {
    return `github:${cleanUser}`;
  }
  return `${kind}:${normHost}:${cleanUser}`;
}

export function apiBaseForHost(kind: GitProviderKind, host: string): string {
  const normHost = normalizeGitHost(kind, host);
  if (kind === 'github') {
    return normHost === 'github.com' ? 'https://api.github.com' : `https://${normHost}/api/v3`;
  }
  return `https://${normHost}/api/v4`;
}

export function buildGitAuthorizeUrl(config: GitProviderConfig, state: string): string {
  const normHost = normalizeGitHost(config.kind, config.host);
  const url = new URL(
    config.kind === 'github'
      ? `https://${normHost}/login/oauth/authorize`
      : `https://${normHost}/oauth/authorize`,
  );
  url.searchParams.set('client_id', config.clientId);
  url.searchParams.set('redirect_uri', config.redirectUri);
  url.searchParams.set('state', state);
  if (config.kind === 'github') {
    url.searchParams.set('scope', 'read:user repo gist');
  } else {
    url.searchParams.set('response_type', 'code');
    url.searchParams.set('scope', 'read_user api');
  }
  return url.toString();
}

export async function exchangeGitOAuthCode(
  config: GitProviderConfig,
  code: string,
  fetchImpl: FetchLike = fetch,
): Promise<{ accessToken: string; tokenType: string }> {
  const normHost = normalizeGitHost(config.kind, config.host);
  const tokenUrl = config.kind === 'github'
    ? `https://${normHost}/login/oauth/access_token`
    : `https://${normHost}/oauth/token`;

  const params = new URLSearchParams({
    client_id: config.clientId,
    client_secret: config.clientSecret,
    code,
    redirect_uri: config.redirectUri,
  });
  if (config.kind === 'gitlab') {
    params.set('grant_type', 'authorization_code');
  }

  const res = await fetchImpl(tokenUrl, {
    method: 'POST',
    headers: {
      accept: 'application/json',
      'content-type': 'application/x-www-form-urlencoded',
    },
    body: params.toString(),
  });
  if (!res.ok) {
    throw new Error(`OAuth token exchange failed (${config.kind}): ${res.status}`);
  }
  const data = (await res.json()) as Record<string, unknown>;
  const accessToken = typeof data.access_token === 'string' ? data.access_token : '';
  if (!accessToken) {
    throw new Error(`Missing access_token in ${config.kind} OAuth response`);
  }
  return {
    accessToken,
    tokenType: typeof data.token_type === 'string' ? data.token_type : 'bearer',
  };
}

export async function fetchGitAccountProfile(
  kind: GitProviderKind,
  accessToken: string,
  host?: string,
  fetchImpl: FetchLike = fetch,
): Promise<GitAccountProfile> {
  const normHost = normalizeGitHost(kind, host);
  const apiBase = apiBaseForHost(kind, normHost);
  const endpoint = `${apiBase}/user`;

  const res = await fetchImpl(endpoint, {
    headers: {
      accept: 'application/json',
      authorization: `Bearer ${accessToken}`,
      'user-agent': 'sorane-delivery/2.0',
    },
  });
  if (!res.ok) {
    throw new Error(`Failed to fetch ${kind} user profile: ${res.status}`);
  }
  const data = (await res.json()) as Record<string, unknown>;
  if (kind === 'github') {
    const username = typeof data.login === 'string' ? data.login : '';
    const id = data.id !== undefined ? String(data.id) : '';
    if (!username || !id) throw new Error('Invalid GitHub user payload');
    return {
      provider: 'github',
      host: normHost,
      accountId: id,
      username,
      displayName: typeof data.name === 'string' && data.name ? data.name : username,
      subject: formatAccountSubject('github', normHost, username),
    };
  }

  const username = typeof data.username === 'string' ? data.username : '';
  const id = data.id !== undefined ? String(data.id) : '';
  if (!username || !id) throw new Error('Invalid GitLab user payload');
  return {
    provider: 'gitlab',
    host: normHost,
    accountId: id,
    username,
    displayName: typeof data.name === 'string' && data.name ? data.name : username,
    subject: formatAccountSubject('gitlab', normHost, username),
  };
}

export async function readGitMirrorFile(
  target: GitMirrorTarget,
  accessToken?: string,
  fetchImpl: FetchLike = fetch,
): Promise<{ content: string; revision: string } | null> {
  const apiBase = apiBaseForHost(target.provider, target.host);
  const headers: Record<string, string> = {
    accept: 'application/json',
    'user-agent': 'sorane-delivery/2.0',
  };
  if (accessToken) {
    headers.authorization = `Bearer ${accessToken}`;
  }

  if (target.provider === 'github') {
    const encodedPath = target.path.split('/').map(encodeURIComponent).join('/');
    const url = `${apiBase}/repos/${target.repository}/contents/${encodedPath}?ref=${encodeURIComponent(target.branch)}`;
    const res = await fetchImpl(url, { headers });
    if (res.status === 404) return null;
    if (!res.ok) throw new Error(`GitHub read failed: ${res.status}`);
    const data = (await res.json()) as Record<string, unknown>;
    const b64 = typeof data.content === 'string' ? data.content.replace(/\s+/g, '') : '';
    const sha = typeof data.sha === 'string' ? data.sha : '';
    return {
      content: new TextDecoder().decode(Uint8Array.from(atob(b64), (c) => c.charCodeAt(0))),
      revision: sha,
    };
  }

  const projectId = encodeURIComponent(target.repository);
  const filePath = encodeURIComponent(target.path);
  const url = `${apiBase}/projects/${projectId}/repository/files/${filePath}?ref=${encodeURIComponent(target.branch)}`;
  const res = await fetchImpl(url, { headers });
  if (res.status === 404) return null;
  if (!res.ok) throw new Error(`GitLab read failed: ${res.status}`);
  const data = (await res.json()) as Record<string, unknown>;
  const b64 = typeof data.content === 'string' ? data.content.replace(/\s+/g, '') : '';
  const commitId = typeof data.commit_id === 'string' ? data.commit_id : '';
  return {
    content: new TextDecoder().decode(Uint8Array.from(atob(b64), (c) => c.charCodeAt(0))),
    revision: commitId,
  };
}

function utf8ToBase64(text: string): string {
  const bytes = new TextEncoder().encode(text);
  let binary = '';
  for (let i = 0; i < bytes.length; i++) {
    binary += String.fromCharCode(bytes[i]);
  }
  return btoa(binary);
}

export async function upsertGitMirrorFile(
  target: GitMirrorTarget,
  content: string,
  commitMessage: string,
  accessToken: string,
  fetchImpl: FetchLike = fetch,
): Promise<{ revision: string; status: 'created' | 'updated' }> {
  const apiBase = apiBaseForHost(target.provider, target.host);
  const headers: Record<string, string> = {
    accept: 'application/json',
    'content-type': 'application/json',
    authorization: `Bearer ${accessToken}`,
    'user-agent': 'sorane-delivery/2.0',
  };

  const existing = await readGitMirrorFile(target, accessToken, fetchImpl);
  const contentB64 = utf8ToBase64(content);

  if (target.provider === 'github') {
    const encodedPath = target.path.split('/').map(encodeURIComponent).join('/');
    const url = `${apiBase}/repos/${target.repository}/contents/${encodedPath}`;
    const res = await fetchImpl(url, {
      method: 'PUT',
      headers,
      body: JSON.stringify({
        message: commitMessage,
        content: contentB64,
        branch: target.branch,
        ...(existing?.revision ? { sha: existing.revision } : {}),
      }),
    });
    if (!res.ok) throw new Error(`GitHub write failed: ${res.status}`);
    const data = (await res.json()) as { content?: { sha?: string } };
    return {
      revision: data.content?.sha ?? existing?.revision ?? '',
      status: existing ? 'updated' : 'created',
    };
  }

  const projectId = encodeURIComponent(target.repository);
  const filePath = encodeURIComponent(target.path);
  const url = `${apiBase}/projects/${projectId}/repository/files/${filePath}`;
  const res = await fetchImpl(url, {
    method: existing ? 'PUT' : 'POST',
    headers,
    body: JSON.stringify({
      branch: target.branch,
      content: contentB64,
      encoding: 'base64',
      commit_message: commitMessage,
    }),
  });
  if (!res.ok) throw new Error(`GitLab write failed: ${res.status}`);
  const data = (await res.json()) as { file_path?: string; commit_id?: string };
  return {
    revision: data.commit_id ?? '',
    status: existing ? 'updated' : 'created',
  };
}

export async function listGitMirrorFiles(
  targetDir: Omit<GitMirrorTarget, 'path'> & { path: string },
  accessToken?: string,
  fetchImpl: FetchLike = fetch,
): Promise<Array<{ name: string; path: string }>> {
  const apiBase = apiBaseForHost(targetDir.provider, targetDir.host);
  const headers: Record<string, string> = {
    accept: 'application/json',
    'user-agent': 'sorane-delivery/2.0',
  };
  if (accessToken) {
    headers.authorization = `Bearer ${accessToken}`;
  }

  const dirPath = targetDir.path.replace(/^\/+|\/+$/g, '');
  if (targetDir.provider === 'github') {
    const encodedDir = dirPath ? dirPath.split('/').map(encodeURIComponent).join('/') : '';
    const url = `${apiBase}/repos/${targetDir.repository}/contents/${encodedDir}?ref=${encodeURIComponent(targetDir.branch)}`;
    const res = await fetchImpl(url, { headers });
    if (res.status === 404) return [];
    if (!res.ok) throw new Error(`GitHub list failed: ${res.status}`);
    const data = (await res.json()) as Array<{ type?: string; name?: string; path?: string }>;
    if (!Array.isArray(data)) return [];
    return data
      .filter((item) => item.type === 'file' && typeof item.name === 'string' && typeof item.path === 'string')
      .map((item) => ({ name: item.name!, path: item.path! }));
  }

  const projectId = encodeURIComponent(targetDir.repository);
  const url = `${apiBase}/projects/${projectId}/repository/tree?path=${encodeURIComponent(dirPath)}&ref=${encodeURIComponent(targetDir.branch)}&per_page=100`;
  const res = await fetchImpl(url, { headers });
  if (res.status === 404) return [];
  if (!res.ok) throw new Error(`GitLab list failed: ${res.status}`);
  const data = (await res.json()) as Array<{ type?: string; name?: string; path?: string }>;
  if (!Array.isArray(data)) return [];
  return data
    .filter((item) => item.type === 'blob' && typeof item.name === 'string' && typeof item.path === 'string')
    .map((item) => ({ name: item.name!, path: item.path! }));
}

