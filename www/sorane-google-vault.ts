// SPDX-License-Identifier: AGPL-3.0-only
// Google OAuth + Google Drive (soraneDocs) Vault + Gemini API client for soraneDocs Web.

import { openGeminiLiveModal } from './sorane-gemini-live.js';

export interface GoogleSession {
  authenticated: boolean;
  configured: boolean;
  include_gemini: boolean;
  email: string | null;
  display_name?: string | null;
  org_domain: string | null;
  vault_folder_id: string | null;
  csrf?: string;
}

export interface GoogleDriveFile {
  id: string;
  name: string;
  mimeType?: string;
  modifiedTime?: string;
}

export interface OpenedGoogleFile {
  id: string;
  name: string;
}

export interface GoogleLoginOptions {
  includeGemini?: boolean;
  hostedDomain?: string;
  redirect?: string;
}

export interface SaveGoogleFileParams {
  id?: string;
  name?: string;
  content: BodyInit;
  mimeType?: string;
  folderId?: string | null;
}

export interface GoogleHttpError extends Error {
  status?: number;
  detail?: unknown;
}

interface StartViewConfig {
  selectAction?: { label: string; action: string };
  listTitle?: string;
  items?: Array<{
    title: string;
    subtitle: string;
    name: string;
    url: string;
    badge: string;
  }>;
  [key: string]: unknown;
}

declare global {
  interface Window {
    soraneStartBase?: StartViewConfig;
    ibisOfficeSetStartView?: (config: Record<string, unknown>) => void;
    ibisOfficeSetWebVaultTree?: (label: string, relPaths: string[]) => void;
    ibisOfficeHydrateWebVaultFile?: (name: string, content: string) => void;
    ibisOfficeAiAbort?: () => void;
    ibisOfficeGoogleAiAbort?: () => void;
    ibisOfficeGoogleAiModels?: () => Promise<string>;
    ibisOfficeGoogleAiStream?: (body: string, onLine: (line: string) => void) => Promise<void>;
    soraneGoogleVault?: ReturnType<typeof createGoogleVaultClient>;
    soraneGoogleState?: GoogleSession;
    soraneOpenGoogleModal?: () => Promise<void>;
    soraneOpenGeminiLiveModal?: () => void;
    soraneOpenGitHubModal?: () => void;
    soraneSaveToGoogleDrive?: (
      name: string,
      bytes: Uint8Array,
    ) => Promise<{ handled: boolean; name: string | null }>;
    soraneSilentVaultSave?: (name: string, bytes: Uint8Array) => void;
  }
}

type WindowWithOptions = Window & {
  ibisOfficeOptions?: {
    startView?: Record<string, unknown>;
    defaultOpen?: string;
    [key: string]: unknown;
  };
};

export function createGoogleVaultClient(fetchImpl: typeof fetch = fetch) {
  let csrfToken = '';
  const csrfHeaders = (extra: Record<string, string> = {}): Record<string, string> => (
    csrfToken ? { ...extra, 'x-sorane-csrf': csrfToken } : { ...extra }
  );
  const fetchJson = async <T = Record<string, unknown>>(url: string, init: RequestInit = {}): Promise<T> => {
    const res = await fetchImpl(url, { credentials: 'same-origin', ...init });
    const data = (await res.json().catch(() => ({}))) as Record<string, unknown>;
    if (!res.ok) {
      const err: GoogleHttpError = new Error(
        typeof data.error === 'string' && data.error ? data.error : `HTTP ${res.status}`,
      );
      err.status = res.status;
      if (data.detail) err.detail = data.detail;
      throw err;
    }
    if (typeof data.csrf === 'string' && data.csrf) {
      csrfToken = data.csrf;
    }
    return data as T;
  };

  return {
    getSession(): Promise<GoogleSession> {
      return fetchJson<GoogleSession>('/api/google/auth/session');
    },
    buildLoginUrl(options: GoogleLoginOptions = {}): string {
      const url = new URL('/api/google/auth/login', typeof location !== 'undefined' ? location.origin : 'https://docs.sorane.dev');
      if (options.includeGemini) url.searchParams.set('include_gemini', '1');
      if (options.hostedDomain) url.searchParams.set('hd', options.hostedDomain);
      if (options.redirect) url.searchParams.set('redirect', options.redirect);
      return url.pathname + url.search;
    },
    logout(): Promise<Record<string, unknown>> {
      return fetchJson('/api/google/auth/logout', { method: 'POST', headers: csrfHeaders() });
    },
    initVault(folderName = 'soraneDocs'): Promise<{ folder_id: string }> {
      return fetchJson<{ folder_id: string }>('/api/google/drive/vault/init', {
        method: 'POST',
        headers: csrfHeaders({ 'content-type': 'application/json' }),
        body: JSON.stringify({ folder_name: folderName }),
      });
    },
    listFiles(folderId?: string | null): Promise<{ files?: GoogleDriveFile[] }> {
      const q = folderId ? `?folder_id=${encodeURIComponent(folderId)}` : '';
      return fetchJson<{ files?: GoogleDriveFile[] }>(`/api/google/drive/files${q}`);
    },
    async readFileText(fileId: string): Promise<string> {
      const res = await fetchImpl(`/api/google/drive/file?id=${encodeURIComponent(fileId)}`, {
        credentials: 'same-origin',
      });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      return res.text();
    },
    async saveFile({ id, name, content, mimeType = 'text/markdown', folderId }: SaveGoogleFileParams): Promise<{ id?: string; name?: string }> {
      const params = new URLSearchParams();
      if (id) params.set('id', id);
      if (name) params.set('name', name);
      if (mimeType) params.set('mime_type', mimeType);
      if (folderId) params.set('folder_id', folderId);
      return fetchJson<{ id?: string; name?: string }>(`/api/google/drive/file?${params.toString()}`, {
        method: 'PUT',
        headers: csrfHeaders({ 'content-type': mimeType }),
        body: content,
      });
    },
    generateWithGemini(promptOrRequest: string | Record<string, unknown>, model = 'gemini-2.5-flash'): Promise<Record<string, unknown>> {
      const requestBody = typeof promptOrRequest === 'string'
        ? { contents: [{ parts: [{ text: promptOrRequest }] }] }
        : promptOrRequest;
      return fetchJson('/api/google/gemini/generate', {
        method: 'POST',
        headers: csrfHeaders({ 'content-type': 'application/json' }),
        body: JSON.stringify({ model, request: requestBody }),
      });
    },
    async getGeminiModels(): Promise<string> {
      const res = await fetchImpl('/api/google/gemini/models', { credentials: 'same-origin' });
      const text = await res.text();
      if (!res.ok) {
        let data: Record<string, unknown> = {};
        try { data = JSON.parse(text) as Record<string, unknown>; } catch {}
        const code = (typeof data.error === 'string' && data.error) || (res.status === 401 ? 'google_login_required' : 'ai_failed');
        throw new Error(data.detail ? `${code}: ${String(data.detail)}` : code);
      }
      try {
        const parsed = JSON.parse(text) as { csrf?: unknown };
        if (typeof parsed.csrf === 'string' && parsed.csrf) {
          csrfToken = parsed.csrf;
        }
      } catch {}
      return text;
    },
    async streamGeminiChat(bodyJson: string, onLine: (line: string) => void, signal?: AbortSignal): Promise<void> {
      const res = await fetchImpl('/api/google/gemini/stream', {
        method: 'POST',
        credentials: 'same-origin',
        headers: csrfHeaders({ 'content-type': 'application/json' }),
        body: bodyJson,
        signal,
      });
      if (!res.ok) {
        const data = (await res.json().catch(() => ({}))) as Record<string, unknown>;
        const code = (typeof data.error === 'string' && data.error) || (res.status === 401 ? 'google_login_required' : 'ai_failed');
        throw new Error(data.detail ? `${code}: ${String(data.detail)}` : code);
      }
      if (!res.body) throw new Error('ai_failed');
      const reader = res.body.getReader();
      const decoder = new TextDecoder();
      let buffer = '';
      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        buffer += decoder.decode(value, { stream: true });
        let nl = buffer.indexOf('\n');
        while (nl !== -1) {
          onLine(buffer.slice(0, nl).replace(/\r$/, ''));
          buffer = buffer.slice(nl + 1);
          nl = buffer.indexOf('\n');
        }
      }
      buffer += decoder.decode();
      if (buffer.length > 0) {
        onLine(buffer.replace(/\r$/, ''));
      }
    },
  };
}

function badgeFor(name: string): string {
  const ext = name.includes('.') ? (name.split('.').pop() ?? 'FILE').toUpperCase() : 'FILE';
  return ext === 'MARKDOWN' ? 'MD' : ext.slice(0, 6);
}

function mimeForName(name: string): string {
  const lower = String(name || '').toLowerCase();
  if (lower.endsWith('.md') || lower.endsWith('.markdown')) return 'text/markdown';
  if (lower.endsWith('.json')) return 'application/json';
  if (lower.endsWith('.csv')) return 'text/csv';
  if (lower.endsWith('.txt') || lower.endsWith('.lawtext')) return 'text/plain';
  return 'application/octet-stream';
}

function createGoogleModalShell(titleText: string): { overlay: HTMLDivElement; dialog: HTMLDivElement } {
  const existing = document.getElementById('sorane-google-modal');
  if (existing) existing.remove();
  const overlay = document.createElement('div');
  overlay.id = 'sorane-google-modal';
  overlay.style.cssText = 'position:fixed;inset:0;z-index:2000;background:rgba(15,23,42,.48);display:flex;align-items:center;justify-content:center;padding:16px;font:14px/1.5 system-ui,-apple-system,sans-serif;color:#0f172a';
  const dialog = document.createElement('div');
  dialog.setAttribute('role', 'dialog');
  dialog.setAttribute('aria-modal', 'true');
  dialog.style.cssText = 'width:min(520px,100%);max-height:86vh;overflow:auto;background:#fff;border-radius:14px;box-shadow:0 20px 50px rgba(15,23,42,.25);padding:20px 22px;display:flex;flex-direction:column;gap:14px';
  const header = document.createElement('div');
  header.style.cssText = 'display:flex;align-items:center;justify-content:space-between;gap:12px';
  const title = document.createElement('h2');
  title.textContent = titleText;
  title.style.cssText = 'margin:0;font-size:17px;font-weight:700';
  const close = document.createElement('button');
  close.type = 'button';
  close.textContent = '✕';
  close.setAttribute('aria-label', '閉じる');
  close.style.cssText = 'border:0;background:transparent;font-size:18px;cursor:pointer;color:#64748b;padding:4px 8px';
  close.onclick = () => overlay.remove();
  overlay.onclick = (e) => { if (e.target === overlay) overlay.remove(); };
  header.append(title, close);
  dialog.append(header);
  overlay.append(dialog);
  document.body.append(overlay);
  return { overlay, dialog };
}

async function initBrowserGoogleVault(): Promise<void> {
  if (typeof window === 'undefined' || typeof location === 'undefined') return;
  const params = new URLSearchParams(location.search);
  if (params.has('host')) return;

  const client = createGoogleVaultClient(window.fetch.bind(window));
  window.soraneGoogleVault = client;

  let session: GoogleSession = { authenticated: false, configured: false, include_gemini: false, email: null, org_domain: null, vault_folder_id: null };
  let showingDrive = true;
  let driveFiles: GoogleDriveFile[] = [];
  let openedGoogleFile: OpenedGoogleFile | null = null;
  let activeGoogleAiAbort: AbortController | null = null;

  const publishSessionState = () => {
    window.soraneGoogleState = session;
    window.dispatchEvent(new CustomEvent('sorane:google-session-changed', { detail: session }));
  };

  const applyGoogleStartView = () => {
    const base = window.soraneStartBase;
    if (!base) return;
    const w = window as WindowWithOptions;
    const rawListTitle = w.ibisOfficeOptions?.startView?.listTitle;
    const currentListTitle = typeof rawListTitle === 'string' ? rawListTitle : '';
    if (currentListTitle.startsWith('GitHub:')) return;

    const rawAction = w.ibisOfficeOptions?.startView?.selectAction;
    const currentAction =
      rawAction && typeof rawAction === 'object' && 'label' in rawAction && 'action' in rawAction
        ? (rawAction as { label: string; action: string })
        : undefined;
    let selectAction: { label: string; action: string } | undefined = currentAction;
    if (session.authenticated) {
      selectAction = { label: `Google: ${session.email} ▾`, action: 'google-vault' };
    } else if (currentAction?.action === 'google-vault') {
      selectAction = base.selectAction;
    }

    const useDrive = Boolean(session.authenticated && session.vault_folder_id && showingDrive);
    const label = session.authenticated
      ? `Google Drive: soraneDocs (${session.org_domain || session.email})`
      : (base.listTitle ?? '');
    const items = useDrive
      ? driveFiles.map((f) => ({
          title: f.name,
          subtitle: label,
          name: f.name,
          url: `/api/google/drive/file?id=${encodeURIComponent(f.id)}&name=${encodeURIComponent(f.name)}`,
          badge: badgeFor(f.name),
        }))
      : base.items;

    const nextConfig: StartViewConfig = {
      ...base,
      ...(selectAction ? { selectAction } : {}),
      listTitle: useDrive ? label : base.listTitle,
      items: useDrive && items && items.length > 0 ? items : base.items,
    };
    w.ibisOfficeOptions = {
      ...(w.ibisOfficeOptions || {}),
      startView: nextConfig,
    };
    window.ibisOfficeSetStartView?.(nextConfig);
  };

  const refreshDriveFiles = async () => {
    if (!session.authenticated) {
      driveFiles = [];
      applyGoogleStartView();
      return;
    }
    if (!session.vault_folder_id) {
      try {
        const initRes = await client.initVault('soraneDocs');
        session.vault_folder_id = initRes.folder_id;
      } catch {
        return;
      }
    }
    try {
      const listRes = await client.listFiles(session.vault_folder_id);
      driveFiles = listRes.files || [];
    } catch {
      driveFiles = [];
    }

    const label = `Google Drive: soraneDocs (${session.org_domain || session.email})`;
    const relPaths = driveFiles.map((f) => f.name);
    window.ibisOfficeSetWebVaultTree?.(label, relPaths);
    applyGoogleStartView();

    const textFiles = driveFiles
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
  };

  window.ibisOfficeGoogleAiAbort = () => {
    if (activeGoogleAiAbort) {
      activeGoogleAiAbort.abort();
      activeGoogleAiAbort = null;
    }
  };

  const prevAiAbort = window.ibisOfficeAiAbort;
  window.ibisOfficeAiAbort = () => {
    prevAiAbort?.();
    window.ibisOfficeGoogleAiAbort?.();
  };

  window.ibisOfficeGoogleAiModels = () => client.getGeminiModels();

  window.ibisOfficeGoogleAiStream = async (body, onLine) => {
    window.ibisOfficeGoogleAiAbort?.();
    const controller = new AbortController();
    activeGoogleAiAbort = controller;
    try {
      await client.streamGeminiChat(body, onLine, controller.signal);
    } catch (err: unknown) {
      if (err instanceof Error && err.name === 'AbortError') {
        throw new Error('aborted');
      }
      throw err;
    } finally {
      if (activeGoogleAiAbort === controller) {
        activeGoogleAiAbort = null;
      }
    }
  };

  async function openGoogleModal() {
    try {
      session = await client.getSession();
      publishSessionState();
    } catch {
      /* keep last known session */
    }

    if (!session.configured) {
      const { dialog } = createGoogleModalShell('Google アカウント連携（未設定）');
      const p = document.createElement('p');
      p.style.cssText = 'margin:0;color:#475569';
      p.textContent = 'このデプロイ先ではまだ Google OAuth が設定されていません。Cloudflare Workers に GOOGLE_OAUTH_CLIENT_ID / GOOGLE_OAUTH_CLIENT_SECRET / GOOGLE_SESSION_SECRET を設定すると Google ログインが有効になります。';
      dialog.append(p);
      return;
    }

    if (!session.authenticated) {
      const { dialog } = createGoogleModalShell('Google アカウントでログイン');

      const desc = document.createElement('p');
      desc.style.cssText = 'margin:0;color:#475569;font-size:13px';
      desc.textContent = 'Google Drive の専用フォルダ（soraneDocs）への文書保存と、アシスタントでの Gemini AI 連携を利用できます。';
      dialog.append(desc);

      const form = document.createElement('form');
      form.style.cssText = 'display:flex;flex-direction:column;gap:12px';

      const geminiLabel = document.createElement('label');
      geminiLabel.style.cssText = 'display:flex;align-items:center;gap:8px;font-size:13px;cursor:pointer';
      const geminiCheck = document.createElement('input');
      geminiCheck.type = 'checkbox';
      geminiCheck.checked = false;
      const geminiText = document.createElement('span');
      geminiText.textContent = 'アシスタント機能で Gemini AI も連携する（明示的に許可した内容のみ送信）';
      geminiLabel.append(geminiCheck, geminiText);
      form.append(geminiLabel);

      const geminiNotice = document.createElement('div');
      geminiNotice.style.cssText = 'font-size:11px;color:#475569;line-height:1.45';
      geminiNotice.textContent =
        '注意: Gemini API は外部 AI サービスです。ZDR（学習不使用）契約のない環境では、機密区分 RESTRICTED・個人情報・秘密鍵を含む文書を送信しないでください。';
      form.append(geminiNotice);

      const hdInput = document.createElement('input');
      hdInput.type = 'text';
      hdInput.placeholder = 'Google Workspace ドメイン制限（任意: example.lg.jp）';
      hdInput.style.cssText = 'width:100%;padding:8px 10px;border:1px solid #cbd5e1;border-radius:8px;font:inherit';
      form.append(hdInput);

      const submitBtn = document.createElement('button');
      submitBtn.type = 'submit';
      submitBtn.textContent = 'Google でログイン';
      submitBtn.style.cssText = 'padding:10px 14px;border:0;border-radius:8px;background:#1a73e8;color:#fff;font-weight:700;cursor:pointer;font:inherit';
      form.append(submitBtn);

      form.onsubmit = (e) => {
        e.preventDefault();
        location.href = client.buildLoginUrl({
          includeGemini: geminiCheck.checked,
          hostedDomain: hdInput.value.trim() || undefined,
          redirect: location.pathname + location.search,
        });
      };
      dialog.append(form);

      if (typeof window.soraneOpenGitHubModal === 'function') {
        const ghRow = document.createElement('div');
        ghRow.style.cssText = 'border-top:1px solid #e2e8f0;padding-top:10px;display:flex;justify-content:flex-end';
        const ghBtn = document.createElement('button');
        ghBtn.type = 'button';
        ghBtn.textContent = 'GitHub 連携を開く';
        ghBtn.style.cssText = 'border:1px solid #cbd5e1;background:#fff;border-radius:6px;padding:4px 10px;cursor:pointer;font:inherit;font-size:12px';
        ghBtn.onclick = () => {
          document.getElementById('sorane-google-modal')?.remove();
          window.soraneOpenGitHubModal?.();
        };
        ghRow.append(ghBtn);
        dialog.append(ghRow);
      }
      return;
    }

    const { overlay, dialog } = createGoogleModalShell(`Google 連携 (${session.email})`);

    const infoBox = document.createElement('div');
    infoBox.style.cssText = 'background:#f8fafc;border:1px solid #e2e8f0;border-radius:10px;padding:12px 14px;display:flex;flex-direction:column;gap:4px;font-size:13px';
    const accountLine = document.createElement('div');
    accountLine.textContent = `アカウント: ${session.display_name || session.email} (${session.email})`;
    infoBox.append(accountLine);
    if (session.org_domain) {
      const orgLine = document.createElement('div');
      orgLine.textContent = `組織ドメイン: ${session.org_domain}`;
      infoBox.append(orgLine);
    }
    const driveLine = document.createElement('div');
    driveLine.textContent = `Google Drive フォルダ: soraneDocs (${session.vault_folder_id ? '接続済み' : '未初期化'})`;
    infoBox.append(driveLine);
    const geminiLine = document.createElement('div');
    geminiLine.textContent = `Gemini AI 連携: ${session.include_gemini ? '有効（アシスタントで利用可）' : '未許可'}`;
    infoBox.append(geminiLine);
    dialog.append(infoBox);

    const actions = document.createElement('div');
    actions.style.cssText = 'display:flex;flex-wrap:wrap;gap:8px;align-items:center';

    const toggleBtn = document.createElement('button');
    toggleBtn.type = 'button';
    toggleBtn.textContent = showingDrive ? 'サンプル一覧を表示' : 'Google Drive のファイルを表示';
    toggleBtn.style.cssText = 'border:1px solid #cbd5e1;background:#fff;border-radius:8px;padding:6px 12px;cursor:pointer;font:inherit';
    toggleBtn.onclick = () => {
      showingDrive = !showingDrive;
      applyGoogleStartView();
      overlay.remove();
    };
    actions.append(toggleBtn);

    if (session.include_gemini) {
      const liveBtn = document.createElement('button');
      liveBtn.type = 'button';
      liveBtn.textContent = '音声アシスタント (Live API)';
      liveBtn.style.cssText = 'border:0;background:#1a73e8;color:#fff;border-radius:8px;padding:6px 12px;cursor:pointer;font:inherit;font-weight:600';
      liveBtn.onclick = () => {
        overlay.remove();
        window.soraneOpenGeminiLiveModal?.();
      };
      actions.append(liveBtn);
    } else {
      const enableGeminiBtn = document.createElement('button');
      enableGeminiBtn.type = 'button';
      enableGeminiBtn.textContent = 'Gemini AI 連携を有効にする';
      enableGeminiBtn.style.cssText = 'border:0;background:#1a73e8;color:#fff;border-radius:8px;padding:6px 12px;cursor:pointer;font:inherit;font-weight:600';
      enableGeminiBtn.onclick = () => {
        location.href = client.buildLoginUrl({
          includeGemini: true,
          hostedDomain: session.org_domain || undefined,
          redirect: location.pathname + location.search,
        });
      };
      actions.append(enableGeminiBtn);
    }

    if (typeof window.soraneOpenGitHubModal === 'function') {
      const ghBtn = document.createElement('button');
      ghBtn.type = 'button';
      ghBtn.textContent = 'GitHub 連携';
      ghBtn.style.cssText = 'border:1px solid #cbd5e1;background:#fff;border-radius:8px;padding:6px 12px;cursor:pointer;font:inherit';
      ghBtn.onclick = () => {
        overlay.remove();
        window.soraneOpenGitHubModal?.();
      };
      actions.append(ghBtn);
    }

    const logoutBtn = document.createElement('button');
    logoutBtn.type = 'button';
    logoutBtn.textContent = 'ログアウト';
    logoutBtn.style.cssText = 'margin-left:auto;border:1px solid #fecaca;background:#fff5f5;color:#b91c1c;border-radius:8px;padding:6px 12px;cursor:pointer;font:inherit';
    logoutBtn.onclick = async () => {
      await client.logout();
      session = { authenticated: false, configured: session.configured, include_gemini: false, email: null, org_domain: null, vault_folder_id: null };
      driveFiles = [];
      openedGoogleFile = null;
      publishSessionState();
      applyGoogleStartView();
      overlay.remove();
    };
    actions.append(logoutBtn);
    dialog.append(actions);
  }

  window.soraneOpenGoogleModal = openGoogleModal;
  window.soraneOpenGeminiLiveModal = () => {
    openGeminiLiveModal({
      getOpenedFile: () => openedGoogleFile,
      getLiveModels: async () => JSON.parse(await client.getGeminiModels()),
      readFileText: (fileId: string) => client.readFileText(fileId),
      saveFileText: async ({ id, name, content }: { id?: string; name?: string; content: string }) => {
        const bytes = new TextEncoder().encode(content);
        return client.saveFile({
          id,
          name,
          content: bytes,
          mimeType: mimeForName(name || ''),
          folderId: session.vault_folder_id,
        });
      },
      onHydrate: (name: string, content: string) => {
        window.ibisOfficeHydrateWebVaultFile?.(name, content);
      },
    });
  };

  window.addEventListener('sorane:start-action', (event: Event) => {
    const action = (event as CustomEvent<{ action?: string }>).detail?.action;
    if (action === 'google-vault') {
      void openGoogleModal();
    } else if (action === 'google-login-gemini') {
      location.href = client.buildLoginUrl({
        includeGemini: true,
        redirect: location.pathname + location.search,
      });
    } else if (action === 'open-gemini-live') {
      if (session.authenticated && session.include_gemini) {
        window.soraneOpenGeminiLiveModal?.();
      } else {
        void openGoogleModal();
      }
    }
  });

  window.addEventListener('sorane:google-file-opened', (event: Event) => {
    openedGoogleFile = (event as CustomEvent<OpenedGoogleFile | null>).detail || null;
  });

  async function saveToGoogleDrive(
    name: string,
    bytes: Uint8Array,
    options: { silent?: boolean } = {},
  ): Promise<{ handled: boolean; name: string | null }> {
    if (!session.authenticated || !session.vault_folder_id) {
      return { handled: false, name: null };
    }
    if (!(bytes instanceof Uint8Array)) {
      return { handled: false, name: null };
    }
    const fileId = options.silent ? '' : (openedGoogleFile?.id || '');
    let targetName = (options.silent ? name : (openedGoogleFile?.name || name)) || 'Untitled.md';
    if (!fileId && !options.silent) {
      const chosen = window.prompt(
        `Google Drive (soraneDocs) へ新規保存するファイル名を入力してください。\n（キャンセルするとローカル保存になります）`,
        targetName,
      );
      if (!chosen || !chosen.trim()) {
        return { handled: false, name: null };
      }
      targetName = chosen.trim();
    }
    const saved = await client.saveFile({
      id: fileId || undefined,
      name: targetName,
      content: bytes as unknown as BodyInit,
      mimeType: mimeForName(targetName),
      folderId: session.vault_folder_id,
    });
    if (saved && saved.id) {
      openedGoogleFile = { id: saved.id, name: saved.name || targetName };
      void refreshDriveFiles();
      return { handled: true, name: openedGoogleFile.name };
    }
    return { handled: false, name: null };
  }

  window.soraneSaveToGoogleDrive = saveToGoogleDrive;
  window.soraneSilentVaultSave = (name, bytes) => {
    void saveToGoogleDrive(name, bytes, { silent: true }).catch(() => {});
  };

  try {
    session = await client.getSession();
  } catch {
    return;
  }
  publishSessionState();
  if (!session.authenticated) return;

  await refreshDriveFiles();
}

void initBrowserGoogleVault();
