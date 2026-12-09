// SPDX-License-Identifier: AGPL-3.0-only
// Unified Account & Cloud Vault Hub UI for soraneDocs Web.
// Presents Google (OIDC + Drive + Gemini) and GitHub (App OAuth + Repo Vault) in one modal
// backed by GET /api/auth/session and POST /api/auth/logout.

export interface AuthHubGoogleState {
  configured: boolean;
  authenticated: boolean;
  email: string | null;
  display_name: string | null;
  org_domain: string | null;
  vault_folder_id: string | null;
  include_gemini: boolean;
  has_refresh_token: boolean;
}

export interface AuthHubGitHubState {
  configured: boolean;
  authenticated: boolean;
  login: string | null;
  vault: { owner: string; repo: string; branch?: string; rootPath?: string } | null;
  install_url: string | null;
}

export interface AuthHubSession {
  google: AuthHubGoogleState;
  github: AuthHubGitHubState;
}

declare global {
  interface Window {
    soraneAuthHub?: ReturnType<typeof createAuthHubClient>;
    soraneOpenAuthHub?: () => Promise<void>;
    soraneOpenGoogleModal?: () => Promise<void>;
    soraneOpenGitHubModal?: () => void;
  }
}

const EMPTY_SESSION: AuthHubSession = {
  google: {
    configured: false,
    authenticated: false,
    email: null,
    display_name: null,
    org_domain: null,
    vault_folder_id: null,
    include_gemini: false,
    has_refresh_token: false,
  },
  github: {
    configured: false,
    authenticated: false,
    login: null,
    vault: null,
    install_url: null,
  },
};

export function createAuthHubClient(fetchImpl: typeof fetch = fetch) {
  return {
    async getSession(): Promise<AuthHubSession> {
      const res = await fetchImpl('/api/auth/session', { credentials: 'same-origin' });
      if (!res.ok) return EMPTY_SESSION;
      const data = (await res.json().catch(() => null)) as Partial<AuthHubSession> | null;
      return {
        google: { ...EMPTY_SESSION.google, ...(data?.google || {}) },
        github: { ...EMPTY_SESSION.github, ...(data?.github || {}) },
      };
    },
    async logoutAll(): Promise<void> {
      await fetchImpl('/api/auth/logout', { method: 'POST', credentials: 'same-origin' });
    },
  };
}

function makeButton(label: string, variant: 'primary' | 'secondary' | 'danger' = 'secondary'): HTMLButtonElement {
  const btn = document.createElement('button');
  btn.type = 'button';
  btn.textContent = label;
  const styles: Record<typeof variant, string> = {
    primary: 'border:0;background:#1a5fd6;color:#fff;border-radius:8px;padding:6px 12px;cursor:pointer;font:inherit;font-weight:600',
    secondary: 'border:1px solid #cbd5e1;background:#fff;color:#0f172a;border-radius:8px;padding:6px 12px;cursor:pointer;font:inherit',
    danger: 'border:1px solid #fecaca;background:#fff5f5;color:#b91c1c;border-radius:8px;padding:6px 12px;cursor:pointer;font:inherit',
  };
  btn.style.cssText = styles[variant];
  return btn;
}

function makeProviderCard(titleText: string, badgeText: string, connected: boolean): {
  card: HTMLDivElement;
  body: HTMLDivElement;
  actions: HTMLDivElement;
} {
  const card = document.createElement('div');
  card.style.cssText = 'border:1px solid #e2e8f0;border-radius:10px;padding:12px 14px;background:#f8fafc';

  const top = document.createElement('div');
  top.style.cssText = 'display:flex;align-items:center;justify-content:space-between;gap:8px;margin-bottom:6px';

  const title = document.createElement('div');
  title.textContent = titleText;
  title.style.cssText = 'font-weight:700;font-size:14px;color:#0f172a';

  const badge = document.createElement('span');
  badge.textContent = badgeText;
  badge.style.cssText = connected
    ? 'font-size:11px;font-weight:600;padding:2px 8px;border-radius:999px;background:#dcfce7;color:#166534'
    : 'font-size:11px;font-weight:600;padding:2px 8px;border-radius:999px;background:#e2e8f0;color:#475569';

  top.append(title, badge);

  const body = document.createElement('div');
  body.style.cssText = 'font-size:12.5px;color:#475569;margin-bottom:10px;line-height:1.5';

  const actions = document.createElement('div');
  actions.style.cssText = 'display:flex;flex-wrap:wrap;gap:8px;align-items:center';

  card.append(top, body, actions);
  return { card, body, actions };
}

function initBrowserAuthHub(): void {
  if (typeof window === 'undefined' || typeof document === 'undefined') return;
  const client = createAuthHubClient();
  window.soraneAuthHub = client;

  async function openAuthHubModal(): Promise<void> {
    document.getElementById('sorane-auth-hub-modal')?.remove();

    const overlay = document.createElement('div');
    overlay.id = 'sorane-auth-hub-modal';
    overlay.style.cssText = [
      'position:fixed',
      'inset:0',
      'z-index:20020',
      'background:rgba(15,23,42,.52)',
      'display:flex',
      'align-items:center',
      'justify-content:center',
      'padding:16px',
      'font:14px/1.5 system-ui,-apple-system,sans-serif',
    ].join(';');

    const dialog = document.createElement('div');
    dialog.style.cssText = [
      'width:min(560px,96vw)',
      'max-height:88vh',
      'overflow:auto',
      'background:#fff',
      'color:#0f172a',
      'border-radius:12px',
      'padding:20px 22px',
      'box-shadow:0 20px 60px rgba(15,23,42,.35)',
    ].join(';');

    const header = document.createElement('div');
    header.style.cssText = 'display:flex;align-items:center;justify-content:space-between;gap:12px;margin-bottom:12px';

    const heading = document.createElement('h2');
    heading.textContent = 'アカウント・クラウド連携';
    heading.style.cssText = 'margin:0;font-size:17px';

    const closeBtn = makeButton('閉じる', 'secondary');
    closeBtn.style.padding = '4px 10px';
    closeBtn.onclick = () => overlay.remove();

    header.append(heading, closeBtn);
    dialog.append(header);

    const statusLine = document.createElement('p');
    statusLine.textContent = '接続状態を確認中…';
    statusLine.style.cssText = 'margin:0 0 12px;font-size:13px;color:#64748b';
    dialog.append(statusLine);

    overlay.append(dialog);
    overlay.addEventListener('click', (e) => {
      if (e.target === overlay) overlay.remove();
    });
    document.body.append(overlay);

    const session = await client.getSession().catch(() => EMPTY_SESSION);
    statusLine.remove();

    const cardsWrap = document.createElement('div');
    cardsWrap.style.cssText = 'display:flex;flex-direction:column;gap:12px';

    // 1. Google OIDC (Drive Vault + Gemini AI)
    const g = session.google;
    const gCard = makeProviderCard(
      'Google アカウント（Drive Vault / Gemini AI）',
      g.authenticated ? '接続中' : g.configured ? '未接続' : '未設定',
      g.authenticated,
    );
    if (g.authenticated) {
      const lines = [
        `アカウント: ${g.email || '接続済み'}${g.org_domain ? ` (${g.org_domain})` : ''}`,
        `Google Drive Vault: ${g.vault_folder_id ? '接続済み' : '未初期化'} / Gemini AI: ${g.include_gemini ? '有効' : '無効'}`,
      ];
      if (!g.has_refresh_token) {
        lines.push('※ 継続ログイン用トークンが未取得です。「再認証して維持」を押すと1時間ごとの自動ログアウトを防げます。');
      }
      gCard.body.textContent = lines.join('\n');
      gCard.body.style.whiteSpace = 'pre-line';

      const openGoogleBtn = makeButton('Google Vault を開く', 'primary');
      openGoogleBtn.onclick = () => {
        overlay.remove();
        void window.soraneOpenGoogleModal?.();
      };
      gCard.actions.append(openGoogleBtn);

      if (!g.include_gemini) {
        const geminiBtn = makeButton('Gemini AI を有効化', 'secondary');
        geminiBtn.onclick = () => {
          const redirect = encodeURIComponent(location.pathname + location.search);
          location.href = `/api/google/auth/login?include_gemini=1&redirect=${redirect}`;
        };
        gCard.actions.append(geminiBtn);
      }

      if (!g.has_refresh_token) {
        const reauthBtn = makeButton('再認証して継続維持', 'secondary');
        reauthBtn.onclick = () => {
          const redirect = encodeURIComponent(location.pathname + location.search);
          const geminiParam = g.include_gemini ? '&include_gemini=1' : '';
          location.href = `/api/google/auth/login?prompt=consent${geminiParam}&redirect=${redirect}`;
        };
        gCard.actions.append(reauthBtn);
      }

      const gLogoutBtn = makeButton('ログアウト', 'danger');
      gLogoutBtn.onclick = async () => {
        await fetch('/api/google/auth/logout', { method: 'POST', credentials: 'same-origin' });
        location.reload();
      };
      gCard.actions.append(gLogoutBtn);
    } else {
      gCard.body.textContent = g.configured
        ? 'Google アカウントでログインすると、Google Drive（soraneDocs フォルダ）と Gemini AI を利用できます。'
        : 'この環境では Google OAuth が構成されていません。';
      if (g.configured) {
        const loginGeminiBtn = makeButton('Google でログイン（Drive + Gemini）', 'primary');
        loginGeminiBtn.onclick = () => {
          const redirect = encodeURIComponent(location.pathname + location.search);
          location.href = `/api/google/auth/login?include_gemini=1&redirect=${redirect}`;
        };
        const loginDriveBtn = makeButton('Drive のみでログイン', 'secondary');
        loginDriveBtn.onclick = () => {
          const redirect = encodeURIComponent(location.pathname + location.search);
          location.href = `/api/google/auth/login?redirect=${redirect}`;
        };
        gCard.actions.append(loginGeminiBtn, loginDriveBtn);
      }
    }
    cardsWrap.append(gCard.card);

    // 2. GitHub App OAuth (Repo Vault + Copilot)
    const gh = session.github;
    const ghCard = makeProviderCard(
      'GitHub アカウント（リポジトリ Vault / Copilot）',
      gh.authenticated ? '接続中' : gh.configured ? '未接続' : '未設定',
      gh.authenticated,
    );
    if (gh.authenticated) {
      const vaultText = gh.vault ? `${gh.vault.owner}/${gh.vault.repo}` : '未選択';
      ghCard.body.textContent = `アカウント: @${gh.login || ''}\n選択中 Vault リポジトリ: ${vaultText}`;
      ghCard.body.style.whiteSpace = 'pre-line';

      const openGhBtn = makeButton('リポジトリ・Vault 設定', 'primary');
      openGhBtn.onclick = () => {
        overlay.remove();
        window.soraneOpenGitHubModal?.();
      };
      const ghLogoutBtn = makeButton('ログアウト', 'danger');
      ghLogoutBtn.onclick = async () => {
        await fetch('/auth/github/logout', { method: 'POST', credentials: 'same-origin' });
        location.reload();
      };
      ghCard.actions.append(openGhBtn, ghLogoutBtn);
    } else {
      ghCard.body.textContent = gh.configured
        ? 'GitHub App でログインすると、Private リポジトリを Vault として同期・編集できます。'
        : 'この環境では GitHub App OAuth が構成されていません。';
      if (gh.configured) {
        const ghLoginBtn = makeButton('GitHub でログイン', 'primary');
        ghLoginBtn.onclick = () => {
          location.href = '/auth/github/login';
        };
        ghCard.actions.append(ghLoginBtn);
      }
    }
    cardsWrap.append(ghCard.card);

    dialog.append(cardsWrap);

    if (g.authenticated || gh.authenticated) {
      const footer = document.createElement('div');
      footer.style.cssText = 'display:flex;justify-content:flex-end;margin-top:14px;padding-top:12px;border-top:1px solid #e2e8f0';
      const logoutAllBtn = makeButton('すべてのアカウントからログアウト', 'danger');
      logoutAllBtn.onclick = async () => {
        await client.logoutAll();
        location.reload();
      };
      footer.append(logoutAllBtn);
      dialog.append(footer);
    }
  }

  window.soraneOpenAuthHub = openAuthHubModal;

  window.addEventListener('sorane:start-action', (event: Event) => {
    const action = (event as CustomEvent<{ action?: string }>).detail?.action;
    if (action === 'auth-hub') {
      void openAuthHubModal();
    }
  });
}

initBrowserAuthHub();
