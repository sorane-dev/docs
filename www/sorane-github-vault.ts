// SPDX-License-Identifier: AGPL-3.0-only
// GitHub App login + Private repository creation/selection and start-view integration for soraneDocs Web.

import type { RecentOpenInput } from './recent-files.js';

export interface GitHubVaultConfig {
  owner: string;
  repo: string;
  branch?: string;
  rootPath?: string;
}

export interface GitHubSession {
  configured: boolean;
  loggedIn: boolean;
  login: string | null;
  vault: GitHubVaultConfig | null;
  installUrl: string | null;
}

interface RepoStartItem {
  title: string;
  subtitle: string;
  name: string;
  url: string;
  badge: string;
}

interface OpenedRepoFile {
  path: string;
  name?: string;
  etag?: string;
}

interface GitHubRepoSummary {
  owner: string;
  repo: string;
  fullName: string;
  defaultBranch: string;
  private: boolean;
}

declare global {
  interface Window {
    soraneRecordRecent?: (input: RecentOpenInput) => Promise<void>;
    soraneSaveToGitHub?: (name: string, bytes: Uint8Array) => Promise<{ handled: boolean; name: string | null }>;
    soranePersistWebVaultFile?: (relPath: string, bytes: Uint8Array) => void;
    soraneDeleteWebVaultFile?: (relPath: string) => void;
    soraneSilentVaultSave?: (name: string, bytes: Uint8Array) => void;
    soraneSuggestNoteFileName?: (rawName: string, bytes: Uint8Array) => string;
    ibisOfficeAiModels?: (copilotToken?: string) => Promise<string>;
    ibisOfficeAiStream?: (body: string, csrf: string, onLine: (line: string) => void, copilotToken?: string) => Promise<void>;
    ibisOfficeAiDirectModels?: (provider: string, baseUrl: string, apiKey: string) => Promise<string>;
    ibisOfficeAiDirectStream?: (
      provider: string,
      baseUrl: string,
      apiKey: string,
      bodyJson: string,
      onLine: (line: string) => void,
    ) => Promise<void>;
  }
}

type WindowWithOptions = Window & {
  ibisOfficeOptions?: {
    startView?: Record<string, unknown>;
    defaultOpen?: string;
    [key: string]: unknown;
  };
};

const params = new URLSearchParams(location.search);
if (!params.has('host')) {
  let session: GitHubSession = { configured: false, loggedIn: false, login: null, vault: null, installUrl: null };
  let showingRepo = true;
  let repoItems: RepoStartItem[] = [];
  let openedRepoFile: OpenedRepoFile | null = null; // { path, name, etag }

  function badgeFor(name: string): string {
    const ext = name.includes('.') ? (name.split('.').pop() ?? 'FILE').toUpperCase() : 'FILE';
    if (ext === 'MARKDOWN') return 'MD';
    return ext.slice(0, 6);
  }

  function applyStartViewConfig() {
    const base = window.soraneStartBase;
    if (!base) return;
    const w = window as WindowWithOptions;
    const googleState = window.soraneGoogleState;
    const rawListTitle = w.ibisOfficeOptions?.startView?.listTitle;
    const currentListTitle = typeof rawListTitle === 'string' ? rawListTitle : '';
    const googleListActive = Boolean(!session.loggedIn && googleState?.authenticated && currentListTitle.startsWith('Google Drive:'));
    let selectAction: { label: string; action: string };
    if (!session.loggedIn) {
      selectAction = googleState?.authenticated
        ? { label: `Google: ${googleState.email} ▾`, action: 'google-vault' }
        : { label: 'クラウド連携（GitHub / Google）', action: 'github-vault' };
    } else if (!session.vault) {
      selectAction = { label: `GitHub リポジトリを選択 (@${session.login})`, action: 'github-vault' };
    } else {
      selectAction = { label: `GitHub: ${session.vault.owner}/${session.vault.repo} ▾`, action: 'github-vault' };
    }

    const vault = session.vault;
    const useRepoList = Boolean(session.loggedIn && vault && showingRepo);
    const currentItems = w.ibisOfficeOptions?.startView?.items;
    const nextConfig = {
      ...base,
      selectAction,
      listTitle: useRepoList && vault
        ? `GitHub: ${vault.owner}/${vault.repo} (${vault.branch})`
        : (googleListActive ? currentListTitle : base.listTitle),
      items: useRepoList
        ? repoItems
        : (googleListActive ? (Array.isArray(currentItems) ? currentItems : base.items) : base.items),
    };
    w.ibisOfficeOptions = {
      ...(w.ibisOfficeOptions || {}),
      startView: nextConfig,
    };
    if (typeof window.ibisOfficeSetStartView === 'function') {
      window.ibisOfficeSetStartView(nextConfig);
    }
  }

  async function refreshRepoTree() {
    if (!session.loggedIn || !session.vault) {
      repoItems = [];
      applyStartViewConfig();
      return;
    }
    try {
      const res = await fetch('/api/github/tree', { credentials: 'same-origin' });
      if (!res.ok) {
        repoItems = [];
        applyStartViewConfig();
        return;
      }
      const data = (await res.json()) as { files?: Array<{ name: string; path: string }> };
      repoItems = (data.files || []).map((f) => ({
        title: f.name,
        subtitle: f.path,
        name: f.name,
        url: `/api/github/file?path=${encodeURIComponent(f.path)}`,
        badge: badgeFor(f.name),
      }));
    } catch {
      repoItems = [];
    }
    applyStartViewConfig();
    if (session.loggedIn && session.vault && repoItems.length > 0) {
      const label = `${session.vault.owner}/${session.vault.repo}`;
      const relPaths = repoItems.map((f) => f.subtitle);
      window.ibisOfficeSetWebVaultTree?.(label, relPaths);
      const isFormAssistDir = (p: string) => /^(profiles|forms|requests|credentials)\//i.test(p);
      const textItems = repoItems
        .filter((f) => /\.(md|markdown|lawtext|txt|sd-jwt|mdoc)$/i.test(f.name))
        .sort((a, b) => Number(isFormAssistDir(b.subtitle)) - Number(isFormAssistDir(a.subtitle)))
        .slice(0, 60);
      void (async () => {
        for (const item of textItems) {
          try {
            const r = await fetch(item.url, { credentials: 'same-origin' });
            if (r.ok) {
              const text = await r.text();
              window.ibisOfficeHydrateWebVaultFile?.(item.subtitle, text);
            }
          } catch {
            /* ignore transient fetch failures */
          }
        }
      })();
    }
  }

  async function loadSession() {
    try {
      const res = await fetch('/api/github/session', { credentials: 'same-origin' });
      if (res.ok) {
        session = (await res.json()) as GitHubSession;
      }
    } catch {
      /* Keep unauthenticated fallback when API is unavailable. */
    }
    applyStartViewConfig();
    if (session.loggedIn && session.vault) {
      await refreshRepoTree();
    }
    if (params.get('github') === 'connected' && session.loggedIn) {
      const clean = new URL(location.href);
      clean.searchParams.delete('github');
      history.replaceState(null, '', clean.toString());
      if (!session.vault) void openRepoModal();
    }
  }

  function createModalShell(titleText: string): { overlay: HTMLDivElement; dialog: HTMLDivElement } {
    const existing = document.getElementById('sorane-gh-modal');
    if (existing) existing.remove();
    const overlay = document.createElement('div');
    overlay.id = 'sorane-gh-modal';
    overlay.style.cssText = 'position:fixed;inset:0;z-index:2000;background:rgba(15,23,42,.48);display:flex;align-items:center;justify-content:center;padding:16px;font:14px/1.5 system-ui,-apple-system,sans-serif;color:#0f172a';
    const dialog = document.createElement('div');
    dialog.setAttribute('role', 'dialog');
    dialog.setAttribute('aria-modal', 'true');
    dialog.style.cssText = 'width:min(560px,100%);max-height:86vh;overflow:auto;background:#fff;border-radius:14px;box-shadow:0 20px 50px rgba(15,23,42,.25);padding:20px 22px;display:flex;flex-direction:column;gap:14px';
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

  async function openRepoModal() {
    if (!session.loggedIn) {
      const { overlay, dialog } = createModalShell('クラウド連携（GitHub / Google）');

      const ghCard = document.createElement('div');
      ghCard.style.cssText = 'border:1px solid #e2e8f0;border-radius:10px;padding:12px 14px;display:flex;flex-direction:column;gap:8px;background:#f8fafc';
      const ghTitle = document.createElement('div');
      ghTitle.textContent = 'GitHub 連携';
      ghTitle.style.cssText = 'font-size:14px;font-weight:700;color:#0f172a';
      const ghDesc = document.createElement('div');
      ghDesc.style.cssText = 'font-size:12px;color:#475569';
      ghDesc.textContent = session.configured
        ? 'Private リポジトリでの文書保存・同期と、GitHub Copilot（AI アシスタント）を利用できます。'
        : 'このデプロイ先ではまだ GitHub App のシークレットが設定されていません（GITHUB_APP_CLIENT_ID 等）。';
      ghCard.append(ghTitle, ghDesc);
      if (session.configured) {
        const ghBtn = document.createElement('button');
        ghBtn.type = 'button';
        ghBtn.textContent = 'GitHub でログイン';
        ghBtn.style.cssText = 'align-self:flex-start;padding:8px 14px;border:0;border-radius:8px;background:#0f172a;color:#fff;font-weight:700;cursor:pointer;font:inherit';
        ghBtn.onclick = () => {
          location.href = '/auth/github/login';
        };
        ghCard.append(ghBtn);
      }
      dialog.append(ghCard);

      const googleCard = document.createElement('div');
      googleCard.style.cssText = 'border:1px solid #dbeafe;border-radius:10px;padding:12px 14px;display:flex;flex-direction:column;gap:8px;background:#f5f8ff';
      const gTitle = document.createElement('div');
      gTitle.textContent = 'Google アカウント連携';
      gTitle.style.cssText = 'font-size:14px;font-weight:700;color:#0f172a';
      const gDesc = document.createElement('div');
      gDesc.style.cssText = 'font-size:12px;color:#475569';
      const googleState = window.soraneGoogleState;
      gDesc.textContent = googleState?.authenticated
        ? `ログイン中: ${googleState.email}（Google Drive の soraneDocs フォルダと Gemini AI を利用できます）`
        : 'Google Drive の soraneDocs フォルダへの保存と、アシスタントの Gemini AI 連携を利用できます。';
      googleCard.append(gTitle, gDesc);
      const gBtn = document.createElement('button');
      gBtn.type = 'button';
      gBtn.textContent = googleState?.authenticated ? 'Google 連携を設定' : 'Google でログイン';
      gBtn.style.cssText = 'align-self:flex-start;padding:8px 14px;border:0;border-radius:8px;background:#1a73e8;color:#fff;font-weight:700;cursor:pointer;font:inherit';
      gBtn.onclick = () => {
        overlay.remove();
        if (typeof window.soraneOpenGoogleModal === 'function') {
          void window.soraneOpenGoogleModal();
        } else {
          location.href = '/api/google/auth/login?include_gemini=1';
        }
      };
      googleCard.append(gBtn);
      dialog.append(googleCard);
      return;
    }

    const { overlay, dialog } = createModalShell(`GitHub リポジトリ設定 (@${session.login})`);

    const status = document.createElement('div');
    status.style.cssText = 'font-size:12px;color:#475569';
    dialog.append(status);

    // Guided banner shown when the GitHub App is not yet installed or lacks repo creation approval.
    const installBanner = document.createElement('div');
    installBanner.style.cssText = 'display:none;background:#fffbeb;border:1px solid #fcd34d;border-radius:10px;padding:12px 14px;flex-direction:column;gap:8px';
    dialog.append(installBanner);

    // Primary section: Create a new private repository (default: soraneDocs)
    const createBox = document.createElement('form');
    createBox.style.cssText = 'background:#f5f8ff;border:1px solid #d5e2fa;border-radius:10px;padding:12px 14px;display:flex;flex-direction:column;gap:8px';
    const createHeading = document.createElement('div');
    createHeading.style.cssText = 'font-size:13px;font-weight:700;color:#17233d';
    createHeading.textContent = '新しい Private リポジトリを作成（おすすめ）';
    const createDesc = document.createElement('div');
    createDesc.style.cssText = 'font-size:12px;color:#475569';
    const indexCode = document.createElement('code');
    indexCode.textContent = 'index.md';
    const helpCode = document.createElement('code');
    helpCode.textContent = 'help/';
    createDesc.append(
      'メモや文書を安全に保存するため、非公開（Private）リポジトリを OKF 形式の ',
      indexCode,
      ' と ',
      helpCode,
      ' ガイド付きで作成します。',
    );
    const createRow = document.createElement('div');
    createRow.style.cssText = 'display:flex;gap:8px;flex-wrap:wrap';
    const createNameEl = document.createElement('input');
    createNameEl.name = 'name';
    createNameEl.value = 'soraneDocs';
    createNameEl.required = true;
    createNameEl.placeholder = 'リポジトリ名';
    createNameEl.style.cssText = 'flex:1;min-width:180px;padding:8px 10px;border:1px solid #cbd5e1;border-radius:8px;background:#fff;font:inherit';
    const createSubmit = document.createElement('button');
    createSubmit.type = 'submit';
    createSubmit.style.cssText = 'padding:8px 14px;border:0;border-radius:8px;background:#1e50b5;color:#fff;font-weight:700;cursor:pointer;white-space:nowrap';
    createSubmit.textContent = 'Private 作成して接続';
    createRow.append(createNameEl, createSubmit);
    createBox.append(createHeading, createDesc, createRow);
    dialog.append(createBox);

    const existingHeading = document.createElement('div');
    existingHeading.textContent = 'または既存のリポジトリを選択';
    existingHeading.style.cssText = 'font-size:12px;font-weight:700;color:#475569;margin-top:2px';
    dialog.append(existingHeading);

    const searchInput = document.createElement('input');
    searchInput.type = 'search';
    searchInput.placeholder = 'リポジトリを検索 (例: owner/repo)';
    searchInput.style.cssText = 'width:100%;padding:8px 10px;border:1px solid #cbd5e1;border-radius:8px;font:inherit';
    dialog.append(searchInput);

    const repoList = document.createElement('div');
    repoList.style.cssText = 'display:flex;flex-direction:column;gap:6px;max-height:240px;overflow:auto;border:1px solid #e2e8f0;border-radius:8px;padding:8px';
    dialog.append(repoList);

    const manualForm = document.createElement('form');
    manualForm.style.cssText = 'display:grid;grid-template-columns:1fr 1fr;gap:8px;border-top:1px solid #e2e8f0;padding-top:10px';
    const manualRepoEl = document.createElement('input');
    manualRepoEl.name = 'repo';
    manualRepoEl.placeholder = 'owner/repo を直接指定';
    manualRepoEl.required = true;
    manualRepoEl.style.cssText = 'grid-column:1/-1;padding:8px 10px;border:1px solid #cbd5e1;border-radius:8px;font:inherit';
    const manualBranchEl = document.createElement('input');
    manualBranchEl.name = 'branch';
    manualBranchEl.placeholder = 'ブランチ (省略時は既定)';
    manualBranchEl.style.cssText = 'padding:8px 10px;border:1px solid #cbd5e1;border-radius:8px;font:inherit';
    const manualRootEl = document.createElement('input');
    manualRootEl.name = 'rootPath';
    manualRootEl.placeholder = 'サブフォルダ (任意: docs)';
    manualRootEl.style.cssText = 'padding:8px 10px;border:1px solid #cbd5e1;border-radius:8px;font:inherit';
    const manualSubmit = document.createElement('button');
    manualSubmit.type = 'submit';
    manualSubmit.style.cssText = 'grid-column:1/-1;padding:8px 14px;border:1px solid #cbd5e1;border-radius:8px;background:#f8fafc;color:#0f172a;font-weight:700;cursor:pointer';
    manualSubmit.textContent = '指定したリポジトリを設定';
    manualForm.append(manualRepoEl, manualBranchEl, manualRootEl, manualSubmit);
    const manualRepoInput = manualForm.elements.namedItem('repo') as HTMLInputElement;
    const manualBranchInput = manualForm.elements.namedItem('branch') as HTMLInputElement;
    const manualRootPathInput = manualForm.elements.namedItem('rootPath') as HTMLInputElement;
    const createNameInput = createBox.elements.namedItem('name') as HTMLInputElement;
    if (session.vault) {
      manualRepoInput.value = `${session.vault.owner}/${session.vault.repo}`;
      manualBranchInput.value = session.vault.branch || '';
      manualRootPathInput.value = session.vault.rootPath || '';
    }
    dialog.append(manualForm);

    const footer = document.createElement('div');
    footer.style.cssText = 'display:flex;flex-wrap:wrap;gap:8px;justify-content:space-between;align-items:center;border-top:1px solid #e2e8f0;padding-top:10px;font-size:12px';

    const leftActions = document.createElement('div');
    leftActions.style.cssText = 'display:flex;gap:8px;flex-wrap:wrap;align-items:center';
    if (session.installUrl) {
      const addRepo = document.createElement('a');
      addRepo.href = session.installUrl;
      addRepo.target = '_blank';
      addRepo.rel = 'noopener noreferrer';
      addRepo.textContent = '許可リポジトリを追加 ↗';
      addRepo.style.cssText = 'color:#1e50b5;font-weight:600;text-decoration:none';
      leftActions.append(addRepo);
    }
    if (session.vault) {
      const currentVault = session.vault;
      const toggleBtn = document.createElement('button');
      toggleBtn.type = 'button';
      toggleBtn.textContent = showingRepo ? 'サンプル一覧を表示' : 'リポジトリのファイルを表示';
      toggleBtn.style.cssText = 'border:1px solid #cbd5e1;background:#fff;border-radius:6px;padding:4px 10px;cursor:pointer;font:inherit';
      toggleBtn.onclick = () => {
        showingRepo = !showingRepo;
        applyStartViewConfig();
        overlay.remove();
      };
      leftActions.append(toggleBtn);

      const syncHelpBtn = document.createElement('button');
      syncHelpBtn.type = 'button';
      syncHelpBtn.textContent = '最新ヘルプを転記・更新';
      syncHelpBtn.style.cssText = 'border:1px solid #bfdbfe;background:#eff6ff;color:#1d4ed8;border-radius:6px;padding:4px 10px;cursor:pointer;font:inherit;font-weight:600';
      syncHelpBtn.onclick = async () => {
        const confirmed = window.confirm(
          `接続中のリポジトリ (${currentVault.owner}/${currentVault.repo}) の help/ フォルダへ最新ヘルプを転記・更新します。\nhelp/ 内の既存ファイルは上書きされますが、他のフォルダやメモは変更されません。続行しますか？`,
        );
        if (!confirmed) return;
        syncHelpBtn.disabled = true;
        showStatus('最新ヘルプをリポジトリに転記しています…');
        try {
          const res = await fetch('/api/github/sync-help', {
            method: 'POST',
            credentials: 'same-origin',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ lang: navigator.language || 'ja' }),
          });
          const data = (await res.json().catch(() => ({}))) as { error?: string; count?: number; locale?: string };
          if (!res.ok) {
            showStatus(data.error || `ヘルプの転記に失敗しました (HTTP ${res.status})`, true);
            return;
          }
          await refreshRepoTree();
          showStatus(`最新ヘルプ（${data.count || 0} ファイル / ${data.locale || 'ja'}）を help/ に転記・更新しました。`);
        } catch {
          showStatus('ヘルプの転記中にネットワークエラーが発生しました。', true);
        } finally {
          syncHelpBtn.disabled = false;
        }
      };
      leftActions.append(syncHelpBtn);
    }

    const logoutBtn = document.createElement('button');
    logoutBtn.type = 'button';
    logoutBtn.textContent = 'ログアウト';
    logoutBtn.style.cssText = 'border:1px solid #fecaca;background:#fff5f5;color:#b91c1c;border-radius:6px;padding:4px 10px;cursor:pointer;font:inherit';
    logoutBtn.onclick = async () => {
      await fetch('/auth/github/logout', { method: 'POST', credentials: 'same-origin' });
      session = { ...session, loggedIn: false, login: null, vault: null };
      repoItems = [];
      openedRepoFile = null;
      applyStartViewConfig();
      overlay.remove();
    };
    footer.append(leftActions, logoutBtn);
    dialog.append(footer);

    function showStatus(msg: string, isError = false, linkUrl: string | null = null, linkLabel: string | null = null) {
      status.replaceChildren();
      status.style.color = isError ? '#b91c1c' : '#475569';
      status.append(document.createTextNode(msg));
      if (linkUrl) {
        status.append(document.createTextNode(' '));
        const a = document.createElement('a');
        a.href = linkUrl;
        a.target = '_blank';
        a.rel = 'noopener noreferrer';
        a.textContent = linkLabel || 'GitHub で開く ↗';
        a.style.cssText = 'color:#1e50b5;font-weight:700';
        status.append(a);
      }
    }

    async function selectRepo(owner: string, repo: string, branch: string, rootPath: string) {
      showStatus(`${owner}/${repo} を設定しています…`);
      const res = await fetch('/api/github/vault', {
        method: 'POST',
        credentials: 'same-origin',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ owner, repo, branch, rootPath }),
      });
      const data = (await res.json().catch(() => ({}))) as { error?: string; vault?: GitHubVaultConfig };
      if (!res.ok) {
        showStatus(data.error || `設定に失敗しました (HTTP ${res.status})`, true);
        return;
      }
      session.vault = data.vault ?? null;
      showingRepo = true;
      await refreshRepoTree();
      overlay.remove();
    }

    createBox.onsubmit = async (e) => {
      e.preventDefault();
      const repoName = createNameInput.value.trim() || 'soraneDocs';
      showStatus(`Private リポジトリ ${session.login}/${repoName} を作成しています…`);
      const res = await fetch('/api/github/repos/create', {
        method: 'POST',
        credentials: 'same-origin',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ name: repoName, lang: navigator.language || 'ja' }),
      });
      const data = (await res.json().catch(() => ({}))) as {
        error?: string;
        reauthRequired?: boolean;
        initFailed?: boolean;
        installSettingsUrl?: string;
        installUrl?: string;
        repoUrl?: string;
        fallbackCreateUrl?: string;
        diagnostics?: { installation?: unknown };
        vault?: GitHubVaultConfig;
      };
      if (!res.ok) {
        if (res.status === 401 || data.reauthRequired) {
          showStatus(
            data.error || 'GitHub の認証が期限切れです。再ログインしてください。',
            true,
            '/auth/github/login',
            'GitHub で再ログイン ↗',
          );
          return;
        }
        if (data.initFailed) {
          showStatus(
            data.error || `初期ファイルの書き込みに失敗しました (HTTP ${res.status})`,
            true,
            data.installSettingsUrl || data.installUrl || data.repoUrl || null,
            data.installSettingsUrl || data.installUrl ? 'GitHub App 設定を開く ↗' : 'GitHub でリポジトリを確認 ↗',
          );
          return;
        }
        const needsInstall = data.diagnostics?.installation === null && (data.installUrl || session.installUrl);
        const settingsOrFallback = data.installSettingsUrl || data.fallbackCreateUrl || null;
        showStatus(
          data.error || `作成に失敗しました (HTTP ${res.status})`,
          true,
          needsInstall ? (data.installUrl || session.installUrl) : settingsOrFallback,
          needsInstall
            ? 'GitHub App をインストール ↗'
            : (data.installSettingsUrl ? 'GitHub App 設定を開く ↗' : 'GitHub で Private リポジトリを作成 ↗'),
        );
        return;
      }
      session.vault = data.vault ?? null;
      showingRepo = true;
      await refreshRepoTree();
      overlay.remove();
    };

    manualForm.onsubmit = (e) => {
      e.preventDefault();
      const raw = manualRepoInput.value.trim();
      const parts = raw.split('/');
      if (parts.length !== 2 || !parts[0] || !parts[1]) {
        showStatus('owner/repo 形式で入力してください。', true);
        return;
      }
      void selectRepo(parts[0], parts[1], manualBranchInput.value.trim(), manualRootPathInput.value.trim());
    };

    let allRepos: GitHubRepoSummary[] = [];
    function renderRepos(filterText: string) {
      repoList.replaceChildren();
      const tokens = filterText.trim().toLowerCase().split(/\s+/).filter(Boolean);
      const filtered = allRepos.filter((r) => {
        if (!tokens.length) return true;
        const hay = r.fullName.toLowerCase();
        return tokens.every((tok) => hay.includes(tok));
      });
      if (allRepos.length > 0) {
        const countLine = document.createElement('div');
        countLine.style.cssText = 'font-size:11px;color:#64748b;padding:0 2px 2px';
        countLine.textContent = tokens.length
          ? `${filtered.length} / ${allRepos.length} 件を表示`
          : `全 ${allRepos.length} 件（更新順）`;
        repoList.append(countLine);
      }
      if (!filtered.length) {
        const empty = document.createElement('div');
        empty.style.cssText = 'color:#64748b;font-size:12px;padding:6px';
        empty.textContent = allRepos.length
          ? '一致するリポジトリがありません。'
          : '許可されたリポジトリがありません。上のフォームで Private リポジトリを作成するか、「許可リポジトリを追加」から選んでください。';
        repoList.append(empty);
        return;
      }
      for (const r of filtered) {
        const row = document.createElement('button');
        row.type = 'button';
        row.style.cssText = 'display:flex;justify-content:space-between;align-items:center;width:100%;text-align:left;padding:8px 10px;border:1px solid #e2e8f0;border-radius:8px;background:#f8fafc;cursor:pointer;font:inherit';
        const left = document.createElement('span');
        left.style.fontWeight = '600';
        left.textContent = r.fullName;
        const right = document.createElement('span');
        right.style.cssText = 'font-size:11px;color:#64748b';
        right.textContent = `${r.defaultBranch}${r.private ? ' · Private' : ' · Public'}`;
        row.append(left, right);
        row.onclick = () => {
          void selectRepo(r.owner, r.repo, r.defaultBranch, manualRootPathInput.value.trim());
        };
        repoList.append(row);
      }
    }

    searchInput.oninput = () => renderRepos(searchInput.value);

    let needsInstallRefresh = false;

    function updateInstallBanner(
      installed: boolean | undefined,
      canCreateRepo: boolean | undefined,
      installHref: string | undefined,
      repoSelection: string | undefined,
      installSettingsUrl: string | undefined,
      hasSoraneDocsRepo: boolean,
    ) {
      const href = installHref || session.installUrl;
      if (installed === false && href) {
        needsInstallRefresh = true;
        installBanner.style.display = 'flex';
        installBanner.replaceChildren();
        const heading = document.createElement('div');
        heading.style.cssText = 'font-size:13px;font-weight:700;color:#92400e';
        heading.textContent = 'ステップ 1: GitHub App（soraneDocs）をインストール';
        const desc = document.createElement('div');
        desc.style.cssText = 'font-size:12px;color:#78350f';
        desc.textContent = 'リポジトリの自動作成やファイルの読み書きを行うには、ご自身の GitHub アカウントへのインストールが必要です（「All repositories」を選択してください）。インストール後にこの画面へ戻ると自動で反映されます。';
        const actions = document.createElement('div');
        actions.style.cssText = 'display:flex;gap:8px;flex-wrap:wrap;align-items:center';
        const installLink = document.createElement('a');
        installLink.href = href;
        installLink.target = '_blank';
        installLink.rel = 'noopener noreferrer';
        installLink.textContent = 'GitHub App をインストール ↗';
        installLink.style.cssText = 'display:inline-block;padding:7px 14px;border-radius:8px;background:#1e50b5;color:#fff;font-weight:700;text-decoration:none;font-size:13px';
        const reloadBtn = document.createElement('button');
        reloadBtn.type = 'button';
        reloadBtn.textContent = 'インストール後に再読み込み';
        reloadBtn.style.cssText = 'padding:7px 12px;border:1px solid #d97706;border-radius:8px;background:#fff;color:#92400e;font-weight:600;cursor:pointer;font-size:12px';
        reloadBtn.onclick = () => { void loadRepos(); };
        actions.append(installLink, reloadBtn);
        installBanner.append(heading, desc, actions);
        return;
      }
      if (installed === true && canCreateRepo === false && !hasSoraneDocsRepo) {
        needsInstallRefresh = true;
        installBanner.style.display = 'flex';
        installBanner.replaceChildren();
        const heading = document.createElement('div');
        heading.style.cssText = 'font-size:13px;font-weight:700;color:#92400e';
        heading.textContent = repoSelection === 'selected'
          ? 'リポジトリ自動作成には「All repositories」の許可が必要です'
          : 'リポジトリ自動作成の権限承認が必要です';
        const desc = document.createElement('div');
        desc.style.cssText = 'font-size:12px;color:#78350f';
        desc.textContent = repoSelection === 'selected'
          ? '現在「Only select repositories」に設定されているため、新規作成した Private リポジトリを自動初期化できません。GitHub のアプリ設定で「All repositories」に変更し、権限（Repository creation: Write）の承認状況を確認してください。'
          : '新しい Private リポジトリを自動作成するには、GitHub のアプリ設定画面で権限更新（Repository creation: Write）を承認してください。';
        const actions = document.createElement('div');
        actions.style.cssText = 'display:flex;gap:8px;flex-wrap:wrap;align-items:center';
        const settingsLink = document.createElement('a');
        settingsLink.href = installSettingsUrl || 'https://github.com/settings/installations';
        settingsLink.target = '_blank';
        settingsLink.rel = 'noopener noreferrer';
        settingsLink.textContent = 'GitHub でアプリ設定を開く ↗';
        settingsLink.style.cssText = 'display:inline-block;padding:7px 14px;border-radius:8px;background:#1e50b5;color:#fff;font-weight:700;text-decoration:none;font-size:13px';
        const reloadBtn = document.createElement('button');
        reloadBtn.type = 'button';
        reloadBtn.textContent = '設定後に再読み込み';
        reloadBtn.style.cssText = 'padding:7px 12px;border:1px solid #d97706;border-radius:8px;background:#fff;color:#92400e;font-weight:600;cursor:pointer;font-size:12px';
        reloadBtn.onclick = () => { void loadRepos(); };
        actions.append(settingsLink, reloadBtn);
        installBanner.append(heading, desc, actions);
        return;
      }
      needsInstallRefresh = false;
      installBanner.style.display = 'none';
      installBanner.replaceChildren();
    }

    async function loadRepos() {
      showStatus('リポジトリ一覧を読み込んでいます…');
      try {
        const res = await fetch('/api/github/repos', { credentials: 'same-origin' });
        const data = await res.json().catch(() => ({}));
        if (res.status === 401 || data.reauthRequired) {
          showStatus(
            data.error || 'GitHub の認証が期限切れです。再ログインしてください。',
            true,
            '/auth/github/login',
            'GitHub で再ログイン ↗',
          );
          return;
        }
        if (res.ok && Array.isArray(data.repos)) {
          allRepos = data.repos;
          const loginLower = String(session.login || '').toLowerCase();
          const hasSoraneDocsRepo = allRepos.some(
            (r) => r.owner?.toLowerCase() === loginLower && r.repo?.toLowerCase() === 'soranedocs',
          );
          createBox.style.display = hasSoraneDocsRepo ? 'none' : 'flex';
          existingHeading.textContent = hasSoraneDocsRepo
            ? '接続するリポジトリを選択'
            : 'または既存のリポジトリを選択';
          updateInstallBanner(
            data.installed,
            data.canCreateRepo,
            data.installUrl,
            data.repoSelection,
            data.installSettingsUrl,
            hasSoraneDocsRepo,
          );
          if (data.installed === false) {
            showStatus('GitHub App がまだインストールされていません。上のボタンからインストールしてください。');
          } else {
            showStatus(`${allRepos.length} 件の既存リポジトリにアクセスできます。`);
          }
          renderRepos(searchInput.value);
        } else {
          showStatus(data.error || 'リポジトリ一覧の取得に失敗しました。', true);
        }
      } catch {
        showStatus('リポジトリ一覧の取得中にネットワークエラーが発生しました。', true);
      }
    }

    const onWindowFocus = () => {
      if (!document.body.contains(overlay)) {
        window.removeEventListener('focus', onWindowFocus);
        return;
      }
      if (needsInstallRefresh) {
        void loadRepos();
      }
    };
    window.addEventListener('focus', onWindowFocus);

    await loadRepos();
  }

  window.soraneOpenGitHubModal = openRepoModal;

  window.addEventListener('sorane:google-session-changed', () => {
    applyStartViewConfig();
  });

  window.addEventListener('sorane:start-action', (event: Event) => {
    if ((event as CustomEvent<{ action?: string }>).detail?.action === 'github-vault') {
      void openRepoModal();
    }
  });

  window.addEventListener('sorane:github-file-opened', (event: Event) => {
    openedRepoFile = (event as CustomEvent<OpenedRepoFile | null>).detail || null;
    if (openedRepoFile && session.loggedIn && session.vault && typeof window.soraneRecordRecent === 'function') {
      void window.soraneRecordRecent({
        source: 'github',
        name: openedRepoFile.name || (openedRepoFile.path || '').split('/').pop() || 'untitled',
        github: {
          owner: session.vault.owner,
          repo: session.vault.repo,
          ref: session.vault.branch || 'main',
          path: openedRepoFile.path,
        },
      });
    }
  });

  async function saveToGitHub(name: string, bytes: Uint8Array): Promise<{ handled: boolean; name: string | null }> {
    if (!session.loggedIn || !session.vault) {
      return { handled: false, name: null };
    }
    if (!(bytes instanceof Uint8Array)) {
      return { handled: false, name: null };
    }
    const existingPath = openedRepoFile?.path || null;
    let targetPath = existingPath;
    if (!targetPath) {
      const suggested = name || 'Untitled.md';
      const chosen = window.prompt(
        `GitHub (${session.vault.owner}/${session.vault.repo}) へ新規ファイルとして保存するパスを入力してください。\n（キャンセルするとローカル保存になります）`,
        suggested,
      );
      if (!chosen || !chosen.trim()) {
        return { handled: false, name: null };
      }
      targetPath = chosen.trim().replace(/^\/+/, '');
    }
    const message = window.prompt(
      `GitHub (${session.vault.owner}/${session.vault.repo}) へコミットするメッセージを入力してください。\n（キャンセルするとコミットしません）`,
      `${existingPath ? 'Update' : 'Add'} ${targetPath}`,
    );
    if (!message || !message.trim()) {
      return { handled: Boolean(existingPath), name: null };
    }
    const headers: Record<string, string> = { 'X-Commit-Message': message.trim() };
    if (openedRepoFile?.etag) headers['If-Match'] = openedRepoFile.etag;
    const res = await fetch(`/api/github/file?path=${encodeURIComponent(targetPath)}`, {
      method: 'PUT',
      credentials: 'same-origin',
      headers,
      body: bytes as unknown as BodyInit,
    });
    const data = (await res.json().catch(() => ({}))) as { sha?: string; error?: string };
    if (res.ok && data.sha) {
      const savedName = targetPath.split('/').pop() || targetPath;
      openedRepoFile = { path: targetPath, name: savedName, etag: `"${data.sha}"` };
      void refreshRepoTree();
      return { handled: true, name: savedName };
    }
    const errMsg = data.error || `HTTP ${res.status}`;
    alert(`GitHub コミットに失敗しました: ${errMsg}`);
    throw new Error(errMsg);
  }

  window.soraneSaveToGitHub = saveToGitHub;

  window.soranePersistWebVaultFile = (relPath: string, bytes: Uint8Array) => {
    const cleanPath = (relPath || '').trim().replace(/^\/+/, '');
    if (!cleanPath) return;
    if (session.loggedIn && session.vault) {
      const headers: Record<string, string> = {
        'X-Commit-Message': `Update ${cleanPath}`,
      };
      if (openedRepoFile?.path === cleanPath && openedRepoFile.etag) {
        headers['If-Match'] = openedRepoFile.etag;
      }
      void fetch(`/api/github/file?path=${encodeURIComponent(cleanPath)}`, {
        method: 'PUT',
        credentials: 'same-origin',
        headers,
        body: bytes as unknown as BodyInit,
      })
        .then(async (res) => {
          const data = (await res.json().catch(() => ({}))) as { sha?: string };
          if (res.ok && data.sha) {
            const savedName = cleanPath.split('/').pop() || cleanPath;
            if (!openedRepoFile || openedRepoFile.path === cleanPath) {
              openedRepoFile = { path: cleanPath, name: savedName, etag: `"${data.sha}"` };
            }
            void refreshRepoTree();
          }
        })
        .catch(() => {});
      return;
    }
    if (typeof window.soraneSilentVaultSave === 'function') {
      window.soraneSilentVaultSave(cleanPath, bytes);
    }
  };

  window.soraneDeleteWebVaultFile = (relPath: string) => {
    const cleanPath = (relPath || '').trim().replace(/^\/+/, '');
    if (!cleanPath) return;
    if (session.loggedIn && session.vault) {
      const headers: Record<string, string> = {
        'X-Commit-Message': `Delete ${cleanPath}`,
      };
      if (openedRepoFile?.path === cleanPath && openedRepoFile.etag) {
        headers['If-Match'] = openedRepoFile.etag;
      }
      void fetch(`/api/github/file?path=${encodeURIComponent(cleanPath)}`, {
        method: 'DELETE',
        credentials: 'same-origin',
        headers,
      })
        .then((res) => {
          if (res.ok) {
            if (openedRepoFile?.path === cleanPath) {
              openedRepoFile = null;
            }
            void refreshRepoTree();
          }
        })
        .catch(() => {});
    }
  };

  // Keep supporting ibisoffice:download if dispatched by embed/export callers.
  window.addEventListener('ibisoffice:download', (event: Event) => {
    const detail = (event as CustomEvent<{ bytes?: unknown; name?: string }>).detail;
    const bytes = detail?.bytes;
    if (!(bytes instanceof Uint8Array)) return;
    const rawName = detail?.name || 'Untitled.md';
    const suggestedName = typeof window.soraneSuggestNoteFileName === 'function'
      ? window.soraneSuggestNoteFileName(rawName, bytes)
      : rawName;
    void saveToGitHub(suggestedName, bytes).then((result) => {
      if (result.handled && result.name) {
        alert(`GitHub にコミットしました (${result.name})`);
      }
    }).catch(() => {});
  });

  let activeAiAbortController: AbortController | null = null;

  function normalizeBaseUrl(raw: string | undefined, fallback: string): string {
    const trimmed = (raw || '').trim().replace(/\/+$/, '');
    return trimmed || fallback;
  }

  function isLikelyNonChatModel(id: string): boolean {
    const lower = id.toLowerCase();
    return (
      lower.includes('embedding') ||
      lower.includes('whisper') ||
      lower.includes('tts') ||
      lower.includes('dall-e') ||
      lower.includes('moderation') ||
      lower.includes('transcribe') ||
      lower.includes('realtime') ||
      lower.includes('image') ||
      lower.includes('audio')
    );
  }

  function isFastModel(id: string): boolean {
    const lower = id.toLowerCase();
    return (
      lower.includes('mini') ||
      lower.includes('flash') ||
      lower.includes('haiku') ||
      lower.includes('nano') ||
      lower.includes('lite') ||
      lower.includes('small')
    );
  }

  async function readSseLines(body: ReadableStream<Uint8Array>, onLine: (line: string) => void): Promise<void> {
    const reader = body.getReader();
    const decoder = new TextDecoder();
    let buffer = '';
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      buffer += decoder.decode(value, { stream: true });
      let nl: number;
      while ((nl = buffer.indexOf('\n')) !== -1) {
        const line = buffer.slice(0, nl).replace(/\r$/, '');
        buffer = buffer.slice(nl + 1);
        if (line.length > 0 && typeof onLine === 'function') {
          onLine(line);
        }
      }
    }
    if (buffer.trim().length > 0 && typeof onLine === 'function') {
      onLine(buffer.replace(/\r$/, ''));
    }
  }

  window.ibisOfficeAiAbort = () => {
    if (activeAiAbortController) {
      activeAiAbortController.abort();
      activeAiAbortController = null;
    }
  };

  window.ibisOfficeAiModels = async (copilotToken?: string) => {
    const headers: Record<string, string> = {};
    const token = typeof copilotToken === 'string' ? copilotToken.trim() : '';
    if (token) {
      headers['X-Sorane-Copilot-Token'] = token;
    }
    let res: Response;
    try {
      res = await fetch('/api/ai/models', { credentials: 'same-origin', headers });
    } catch {
      throw new Error('network_error');
    }
    if (res.status === 401) {
      throw new Error('login_required');
    }
    if (!res.ok) {
      const data = (await res.json().catch(() => ({}))) as { error?: string; detail?: string };
      const code = data.error || 'ai_failed';
      throw new Error(data.detail ? `${code}: ${data.detail}` : code);
    }
    return await res.text();
  };

  window.ibisOfficeAiStream = async (body: string, csrf: string, onLine: (line: string) => void, copilotToken?: string) => {
    window.ibisOfficeAiAbort?.();
    const controller = new AbortController();
    activeAiAbortController = controller;
    try {
      const headers: Record<string, string> = {
        'Content-Type': 'application/json',
        'X-Sorane-CSRF': csrf || '',
      };
      const token = typeof copilotToken === 'string' ? copilotToken.trim() : '';
      if (token) {
        headers['X-Sorane-Copilot-Token'] = token;
      }
      let res: Response;
      try {
        res = await fetch('/api/ai/chat', {
          method: 'POST',
          credentials: 'same-origin',
          headers,
          body,
          signal: controller.signal,
        });
      } catch (err: unknown) {
        if (err instanceof Error && err.name === 'AbortError') throw err;
        throw new Error('network_error');
      }
      if (!res.ok) {
        const data = (await res.json().catch(() => ({}))) as { error?: string; detail?: string };
        const code = data.error || (res.status === 401 ? 'login_required' : 'ai_failed');
        throw new Error(data.detail ? `${code}: ${data.detail}` : code);
      }
      if (!res.body) {
        throw new Error('ai_failed');
      }
      await readSseLines(res.body, onLine);
    } catch (err: unknown) {
      if (err instanceof Error && err.name === 'AbortError') {
        throw new Error('aborted');
      }
      throw err;
    } finally {
      if (activeAiAbortController === controller) {
        activeAiAbortController = null;
      }
    }
  };

  window.ibisOfficeAiDirectModels = async (provider: string, baseUrl: string, apiKey: string) => {
    const kind = (provider || 'openai').trim().toLowerCase();
    const key = (apiKey || '').trim();
    const defaultBase =
      kind === 'anthropic'
        ? 'https://api.anthropic.com/v1'
        : kind === 'gemini'
          ? 'https://generativelanguage.googleapis.com/v1beta/openai'
          : 'https://api.openai.com/v1';
    const base = normalizeBaseUrl(baseUrl, defaultBase).replace(/\/chat\/completions$/, '').replace(/\/messages$/, '');
    const url = `${base}/models`;
    const headers: Record<string, string> = { Accept: 'application/json' };
    if (kind === 'anthropic') {
      if (key) headers['x-api-key'] = key;
      headers['anthropic-version'] = '2023-06-01';
      headers['anthropic-dangerous-direct-browser-access'] = 'true';
    } else if (key) {
      headers.Authorization = `Bearer ${key}`;
    }

    let res: Response;
    try {
      res = await fetch(url, { method: 'GET', headers });
    } catch {
      throw new Error('network_error');
    }
    if (!res.ok) {
      const data = (await res.json().catch(() => ({}))) as { error?: { message?: string }; message?: string };
      const msg = data?.error?.message || data?.message || `HTTP ${res.status}`;
      throw new Error(res.status === 401 ? 'invalid_api_key' : msg);
    }
    const payload = (await res.json().catch(() => ({}))) as {
      data?: Array<{ id?: string; name?: string; display_name?: string }>;
      models?: Array<{ id?: string; name?: string; display_name?: string }>;
    };
    const rawList = Array.isArray(payload?.data)
      ? payload.data
      : Array.isArray(payload?.models)
        ? payload.models
        : Array.isArray(payload)
          ? (payload as Array<{ id?: string; name?: string; display_name?: string }>)
          : [];
    const seen = new Set<string>();
    const models: Array<{ key: string; label: string; maxInputChars: number; fast: boolean }> = [];
    for (const item of rawList) {
      const rawId = typeof item?.id === 'string' ? item.id : typeof item?.name === 'string' ? item.name : '';
      const id = rawId.trim().replace(/^models\//, '');
      if (!id || seen.has(id) || isLikelyNonChatModel(id)) continue;
      seen.add(id);
      const display = typeof item?.display_name === 'string' && item.display_name.trim()
        ? `${item.display_name.trim()} (${id})`
        : id;
      models.push({
        key: id,
        label: display,
        maxInputChars: 32000,
        fast: isFastModel(id),
      });
    }
    const defaultModel = models.find((m) => !m.fast)?.key || models[0]?.key || null;
    const completionModel = models.find((m) => m.fast)?.key || models[0]?.key || null;
    return JSON.stringify({
      csrf: '',
      provider: kind,
      models,
      defaultModel,
      completionModel,
    });
  };

  window.ibisOfficeAiDirectStream = async (
    provider: string,
    baseUrl: string,
    apiKey: string,
    bodyJson: string,
    onLine: (line: string) => void,
  ) => {
    window.ibisOfficeAiAbort?.();
    const controller = new AbortController();
    activeAiAbortController = controller;
    try {
      const kind = (provider || 'openai').trim().toLowerCase();
      const key = (apiKey || '').trim();
      const parsed = JSON.parse(bodyJson) as {
        model?: string;
        messages?: Array<{
          role: string;
          content?: string;
          tool_call_id?: string;
          tool_calls?: Array<{ id?: string; function?: { name?: string; arguments?: string } }>;
        }>;
        tools?: Array<{ function?: { name?: string; description?: string; parameters?: unknown } }>;
      };
      const defaultBase =
        kind === 'anthropic'
          ? 'https://api.anthropic.com/v1'
          : kind === 'gemini'
            ? 'https://generativelanguage.googleapis.com/v1beta/openai'
            : 'https://api.openai.com/v1';
      const base = normalizeBaseUrl(baseUrl, defaultBase);

      let url: string;
      let headers: Record<string, string>;
      let payload: string;
      if (kind === 'anthropic') {
        url = base.endsWith('/messages') ? base : `${base}/messages`;
        headers = {
          'Content-Type': 'application/json',
          Accept: 'text/event-stream',
          'anthropic-version': '2023-06-01',
          'anthropic-dangerous-direct-browser-access': 'true',
          ...(key ? { 'x-api-key': key } : {}),
        };
        const systemParts: string[] = [];
        const turns: Array<{ role: string; content: string | Array<Record<string, unknown>> }> = [];
        for (const msg of parsed.messages || []) {
          if (msg.role === 'system' && msg.content) {
            systemParts.push(msg.content);
          } else if (msg.role === 'assistant') {
            const blocks: Array<Record<string, unknown>> = [];
            if (msg.content) {
              blocks.push({ type: 'text', text: msg.content });
            }
            if (Array.isArray(msg.tool_calls)) {
              for (const tc of msg.tool_calls) {
                const fn = tc?.function;
                if (!fn?.name) continue;
                let inputObj: Record<string, unknown> = {};
                if (typeof fn.arguments === 'string' && fn.arguments.trim()) {
                  try {
                    const parsedArgs = JSON.parse(fn.arguments) as unknown;
                    if (parsedArgs && typeof parsedArgs === 'object' && !Array.isArray(parsedArgs)) {
                      inputObj = parsedArgs as Record<string, unknown>;
                    }
                  } catch {
                    // Keep empty object on malformed arguments
                  }
                }
                blocks.push({
                  type: 'tool_use',
                  id: tc.id || `tool_${blocks.length}`,
                  name: fn.name,
                  input: inputObj,
                });
              }
            }
            if (blocks.length > 0) {
              turns.push({ role: 'assistant', content: blocks });
            }
          } else if (msg.role === 'tool') {
            const toolBlock: Record<string, unknown> = {
              type: 'tool_result',
              tool_use_id: msg.tool_call_id || '',
              content: typeof msg.content === 'string' ? msg.content : '',
            };
            const prev = turns[turns.length - 1];
            if (prev && prev.role === 'user' && Array.isArray(prev.content)) {
              prev.content.push(toolBlock);
            } else {
              turns.push({ role: 'user', content: [toolBlock] });
            }
          } else if (msg.role === 'user' && msg.content) {
            turns.push({ role: 'user', content: msg.content });
          }
        }
        const anthropicTools = Array.isArray(parsed.tools)
          ? parsed.tools
              .map((tool) => tool?.function)
              .filter((fn): fn is { name: string; description?: string; parameters?: unknown } =>
                Boolean(fn && typeof fn.name === 'string' && fn.name.trim()),
              )
              .map((fn) => ({
                name: fn.name.trim(),
                description: typeof fn.description === 'string' ? fn.description : '',
                input_schema:
                  fn.parameters && typeof fn.parameters === 'object'
                    ? fn.parameters
                    : { type: 'object', properties: {} },
              }))
          : [];
        payload = JSON.stringify({
          model: parsed.model,
          max_tokens: 4096,
          stream: true,
          ...(systemParts.length ? { system: systemParts.join('\n\n') } : {}),
          ...(anthropicTools.length ? { tools: anthropicTools } : {}),
          messages: turns,
        });
      } else {
        url = base.endsWith('/chat/completions') ? base : `${base}/chat/completions`;
        headers = {
          'Content-Type': 'application/json',
          Accept: 'text/event-stream',
          ...(key ? { Authorization: `Bearer ${key}` } : {}),
        };
        const directPayload: Record<string, unknown> = {
          model: parsed.model,
          messages: parsed.messages,
          stream: true,
        };
        if (Array.isArray(parsed.tools) && parsed.tools.length > 0) {
          directPayload.tools = parsed.tools;
        }
        payload = JSON.stringify(directPayload);
      }

      let res: Response;
      try {
        res = await fetch(url, {
          method: 'POST',
          headers,
          body: payload,
          signal: controller.signal,
        });
      } catch (err: unknown) {
        if (err instanceof Error && err.name === 'AbortError') throw err;
        throw new Error('network_error');
      }
      if (!res.ok) {
        const errData = (await res.json().catch(() => ({}))) as { error?: { message?: string }; message?: string };
        const detail = errData?.error?.message || errData?.message || '';
        if (res.status === 401) throw new Error('invalid_api_key');
        if (res.status === 429) throw new Error('rate_limited');
        throw new Error(detail || `HTTP ${res.status}`);
      }
      if (!res.body) {
        throw new Error('ai_failed');
      }
      if (kind === 'anthropic') {
        const blockToToolIdx = new Map<number, number>();
        let nextToolIdx = 0;
        await readSseLines(res.body, (line) => {
          const trimmed = line.trim();
          if (!trimmed.startsWith('data:')) return;
          const data = trimmed.slice(5).trim();
          if (!data) return;
          let ev: {
            type?: string;
            index?: number;
            content_block?: { type?: string; id?: string; name?: string };
            delta?: { type?: string; text?: string; partial_json?: string; stop_reason?: string };
            error?: { message?: string };
          };
          try {
            ev = JSON.parse(data) as typeof ev;
          } catch {
            return;
          }
          if (ev.type === 'content_block_start' && ev.content_block?.type === 'tool_use') {
            const toolIdx = nextToolIdx++;
            if (typeof ev.index === 'number') {
              blockToToolIdx.set(ev.index, toolIdx);
            }
            onLine(
              `data: ${JSON.stringify({
                choices: [
                  {
                    delta: {
                      tool_calls: [
                        {
                          index: toolIdx,
                          id: ev.content_block.id || `call_${toolIdx}`,
                          type: 'function',
                          function: {
                            name: ev.content_block.name || '',
                            arguments: '',
                          },
                        },
                      ],
                    },
                  },
                ],
              })}`,
            );
          } else if (ev.type === 'content_block_delta' && ev.delta?.type === 'text_delta' && typeof ev.delta.text === 'string') {
            onLine(`data: ${JSON.stringify({ choices: [{ delta: { content: ev.delta.text } }] })}`);
          } else if (ev.type === 'content_block_delta' && ev.delta?.type === 'input_json_delta' && typeof ev.delta.partial_json === 'string') {
            const toolIdx = typeof ev.index === 'number' && blockToToolIdx.has(ev.index)
              ? blockToToolIdx.get(ev.index)
              : Math.max(0, nextToolIdx - 1);
            onLine(
              `data: ${JSON.stringify({
                choices: [
                  {
                    delta: {
                      tool_calls: [
                        {
                          index: toolIdx,
                          function: { arguments: ev.delta.partial_json },
                        },
                      ],
                    },
                  },
                ],
              })}`,
            );
          } else if (ev.type === 'message_delta' && ev.delta?.stop_reason) {
            const finishReason = ev.delta.stop_reason === 'tool_use' ? 'tool_calls' : 'stop';
            onLine(`data: ${JSON.stringify({ choices: [{ delta: {}, finish_reason: finishReason }] })}`);
          } else if (ev.type === 'message_stop') {
            onLine('data: [DONE]');
          } else if (ev.type === 'error') {
            onLine(`data: ${JSON.stringify({ error: { message: ev.error?.message || 'Anthropic API error' } })}`);
          }
        });
      } else {
        await readSseLines(res.body, onLine);
      }
    } catch (err: unknown) {
      if (err instanceof Error && err.name === 'AbortError') {
        throw new Error('aborted');
      }
      throw err;
    } finally {
      if (activeAiAbortController === controller) {
        activeAiAbortController = null;
      }
    }
  };

  void loadSession();
}
