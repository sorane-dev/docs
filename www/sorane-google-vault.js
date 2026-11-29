// SPDX-License-Identifier: AGPL-3.0-only
// Google OAuth + Google Drive (soraneDocs) Vault + Gemini API client for soraneDocs Web.

export function createGoogleVaultClient(fetchImpl = fetch) {
  const fetchJson = async (url, init = {}) => {
    const res = await fetchImpl(url, { credentials: 'same-origin', ...init });
    const data = await res.json().catch(() => ({}));
    if (!res.ok) {
      const err = new Error(data.error || `HTTP ${res.status}`);
      err.status = res.status;
      throw err;
    }
    return data;
  };

  return {
    getSession() {
      return fetchJson('/api/google/auth/session');
    },
    buildLoginUrl(options = {}) {
      const url = new URL('/api/google/auth/login', typeof location !== 'undefined' ? location.origin : 'https://docs.sorane.dev');
      if (options.includeGemini) url.searchParams.set('include_gemini', '1');
      if (options.hostedDomain) url.searchParams.set('hd', options.hostedDomain);
      if (options.redirect) url.searchParams.set('redirect', options.redirect);
      return url.pathname + url.search;
    },
    logout() {
      return fetchJson('/api/google/auth/logout', { method: 'POST' });
    },
    initVault(folderName = 'soraneDocs') {
      return fetchJson('/api/google/drive/vault/init', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ folder_name: folderName }),
      });
    },
    listFiles(folderId) {
      const q = folderId ? `?folder_id=${encodeURIComponent(folderId)}` : '';
      return fetchJson(`/api/google/drive/files${q}`);
    },
    async readFileText(fileId) {
      const res = await fetchImpl(`/api/google/drive/file?id=${encodeURIComponent(fileId)}`, {
        credentials: 'same-origin',
      });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      return res.text();
    },
    async saveFile({ id, name, content, mimeType = 'text/markdown', folderId }) {
      const params = new URLSearchParams();
      if (id) params.set('id', id);
      if (name) params.set('name', name);
      if (mimeType) params.set('mime_type', mimeType);
      if (folderId) params.set('folder_id', folderId);
      return fetchJson(`/api/google/drive/file?${params.toString()}`, {
        method: 'PUT',
        headers: { 'content-type': mimeType },
        body: content,
      });
    },
    generateWithGemini(promptOrRequest, model = 'gemini-2.5-flash') {
      const requestBody = typeof promptOrRequest === 'string'
        ? { contents: [{ parts: [{ text: promptOrRequest }] }] }
        : promptOrRequest;
      return fetchJson('/api/google/gemini/generate', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ model, request: requestBody }),
      });
    },
  };
}

function badgeFor(name) {
  const ext = name.includes('.') ? name.split('.').pop().toUpperCase() : 'FILE';
  return ext === 'MARKDOWN' ? 'MD' : ext.slice(0, 6);
}

async function initBrowserGoogleVault() {
  if (typeof window === 'undefined' || typeof location === 'undefined') return;
  const params = new URLSearchParams(location.search);
  if (params.has('host')) return;

  const client = createGoogleVaultClient(window.fetch.bind(window));
  window.soraneGoogleVault = client;

  let session;
  try {
    session = await client.getSession();
  } catch {
    return;
  }
  if (!session.authenticated) return;

  if (!session.vault_folder_id) {
    try {
      const initRes = await client.initVault('soraneDocs');
      session.vault_folder_id = initRes.folder_id;
    } catch {
      return;
    }
  }

  let files = [];
  try {
    const listRes = await client.listFiles(session.vault_folder_id);
    files = listRes.files || [];
  } catch {
    return;
  }

  const label = `Google Drive: soraneDocs (${session.org_domain || session.email})`;
  const relPaths = files.map((f) => f.name);
  window.ibisOfficeSetWebVaultTree?.(label, relPaths);

  const base = window.soraneStartBase;
  const currentListTitle = window.ibisOfficeOptions?.startView?.listTitle ?? '';
  if (base && !currentListTitle.startsWith('GitHub:')) {
    const items = files.map((f) => ({
      title: f.name,
      subtitle: label,
      name: f.name,
      url: `/api/google/drive/file?id=${encodeURIComponent(f.id)}`,
      badge: badgeFor(f.name),
    }));
    const nextConfig = {
      ...base,
      listTitle: label,
      items: items.length > 0 ? items : base.items,
    };
    window.ibisOfficeOptions = {
      ...(window.ibisOfficeOptions || {}),
      startView: nextConfig,
    };
    window.ibisOfficeSetStartView?.(nextConfig);
  }

  const textFiles = files
    .filter((f) => /\.(md|markdown|lawtext|txt|sd-jwt|mdoc|json)$/i.test(f.name))
    .slice(0, 40);
  for (const file of textFiles) {
    try {
      const text = await client.readFileText(file.id);
      window.ibisOfficeHydrateWebVaultFile?.(file.name, text);
    } catch {
      /* ignore transient fetch errors */
    }
  }
}

void initBrowserGoogleVault();
