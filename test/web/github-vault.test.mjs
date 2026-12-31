// SPDX-License-Identifier: AGPL-3.0-only
import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  detectSoraneContentDir,
  dispatchGitHubVault,
  isGitHubVaultRoute,
  sealSession,
  unsealSession,
} from '../../worker/github-vault.js';

const TEST_ENV = {
  GITHUB_APP_CLIENT_ID: 'Iv1.testclientid',
  GITHUB_APP_CLIENT_SECRET: 'test-client-secret',
  GITHUB_APP_SLUG: 'soranedocs-vault',
  GITHUB_SESSION_SECRET: 'super-secret-session-key-for-tests',
};

test('isGitHubVaultRoute matches /auth/github/* and /api/github/* only', () => {
  assert.equal(isGitHubVaultRoute('/auth/github/login'), true);
  assert.equal(isGitHubVaultRoute('/api/github/session'), true);
  assert.equal(isGitHubVaultRoute('/api/samples'), false);
  assert.equal(isGitHubVaultRoute('/index.html'), false);
});

test('sealSession and unsealSession round-trip and reject tampered tokens', async () => {
  const payload = {
    accessToken: 'ghu_secret_token',
    login: 'masanork',
    vault: { owner: 'sorane-dev', repo: 'notes', branch: 'main', rootPath: 'docs' },
    iat: 1700000000000,
  };
  const token = await sealSession(payload, TEST_ENV.GITHUB_SESSION_SECRET);
  assert.ok(token.startsWith('v3.'), 'new sessions must use v3 HKDF-SHA-384 + random salt');
  assert.ok(!token.includes('ghu_secret_token'), 'token must be encrypted');
  const decoded = await unsealSession(token, TEST_ENV.GITHUB_SESSION_SECRET);
  assert.deepEqual(decoded, payload);
  assert.equal(await unsealSession(token, 'wrong-secret'), null);
  assert.equal(await unsealSession(token.slice(0, -4) + 'AAAA', TEST_ENV.GITHUB_SESSION_SECRET), null);
  // Fresh random salt ensures two encryptions produce distinct tokens.
  const token2 = await sealSession(payload, TEST_ENV.GITHUB_SESSION_SECRET);
  assert.notEqual(token, token2);
});

test('GET /api/github/session reports unconfigured state safely', async () => {
  const res = await dispatchGitHubVault(new Request('https://docs.sorane.dev/api/github/session'), {});
  assert.equal(res.status, 200);
  const body = await res.json();
  assert.deepEqual(body, {
    configured: false,
    loggedIn: false,
    login: null,
    vault: null,
    installUrl: null,
  });
});

test('GET /auth/github/login redirects to GitHub OAuth with state cookie', async () => {
  const res = await dispatchGitHubVault(new Request('https://docs.sorane.dev/auth/github/login'), TEST_ENV);
  assert.equal(res.status, 302);
  const location = new URL(res.headers.get('Location'));
  assert.equal(location.origin, 'https://github.com');
  assert.equal(location.pathname, '/login/oauth/authorize');
  assert.equal(location.searchParams.get('client_id'), TEST_ENV.GITHUB_APP_CLIENT_ID);
  assert.equal(location.searchParams.get('redirect_uri'), 'https://docs.sorane.dev/auth/github/callback');
  const cookie = res.headers.get('Set-Cookie') || '';
  assert.match(cookie, /sorane_gh_state=/);
  assert.match(cookie, /HttpOnly/);
  assert.match(cookie, /Secure/);
});

test('GET /api/github/session returns login and vault without exposing accessToken', async () => {
  const sealed = await sealSession(
    {
      accessToken: 'ghu_never_expose',
      login: 'masanork',
      vault: { owner: 'sorane-dev', repo: 'vault', branch: 'main', rootPath: '' },
      iat: Date.now(),
    },
    TEST_ENV.GITHUB_SESSION_SECRET,
  );
  const res = await dispatchGitHubVault(
    new Request('https://docs.sorane.dev/api/github/session', {
      headers: { Cookie: `sorane_gh_session=${sealed}` },
    }),
    TEST_ENV,
  );
  assert.equal(res.status, 200);
  const text = await res.text();
  assert.ok(!text.includes('ghu_never_expose'));
  const body = JSON.parse(text);
  assert.equal(body.configured, true);
  assert.equal(body.loggedIn, true);
  assert.equal(body.login, 'masanork');
  assert.equal(body.vault.owner, 'sorane-dev');
  assert.equal(body.installUrl, 'https://github.com/apps/soranedocs-vault/installations/new');
});

test('POST /api/github/vault rejects path traversal and unauthenticated requests', async () => {
  const unauth = await dispatchGitHubVault(
    new Request('https://docs.sorane.dev/api/github/vault', { method: 'POST', body: '{}' }),
    TEST_ENV,
  );
  assert.equal(unauth.status, 401);

  const sealed = await sealSession(
    { accessToken: 'ghu_tok', login: 'masanork', vault: null, iat: Date.now() },
    TEST_ENV.GITHUB_SESSION_SECRET,
  );
  const badOwner = await dispatchGitHubVault(
    new Request('https://docs.sorane.dev/api/github/vault', {
      method: 'POST',
      headers: { Cookie: `sorane_gh_session=${sealed}`, 'Content-Type': 'application/json' },
      body: JSON.stringify({ owner: '../evil', repo: 'test' }),
    }),
    TEST_ENV,
  );
  assert.equal(badOwner.status, 400);
});

test('POST /api/github/repos/create validates auth and repository name', async () => {
  const unauth = await dispatchGitHubVault(
    new Request('https://docs.sorane.dev/api/github/repos/create', { method: 'POST', body: '{}' }),
    TEST_ENV,
  );
  assert.equal(unauth.status, 401);

  const sealed = await sealSession(
    { accessToken: 'ghu_tok', login: 'masanork', vault: null, iat: Date.now() },
    TEST_ENV.GITHUB_SESSION_SECRET,
  );
  const badName = await dispatchGitHubVault(
    new Request('https://docs.sorane.dev/api/github/repos/create', {
      method: 'POST',
      headers: { Cookie: `sorane_gh_session=${sealed}`, 'Content-Type': 'application/json' },
      body: JSON.stringify({ name: '../bad name' }),
    }),
    TEST_ENV,
  );
  assert.equal(badName.status, 400);
});

test('POST /api/github/repos/create includes permission diagnostics on 403', async () => {
  const sealed = await sealSession(
    { accessToken: 'ghu_tok', login: 'masanork', vault: null, iat: Date.now() },
    TEST_ENV.GITHUB_SESSION_SECRET,
  );
  const origFetch = globalThis.fetch;
  globalThis.fetch = async (input) => {
    const url = String(input);
    if (url.endsWith('/user/repos')) {
      return new Response(JSON.stringify({ message: 'Resource not accessible by integration' }), {
        status: 403,
        headers: {
          'Content-Type': 'application/json',
          'X-Accepted-GitHub-Permissions': 'administration=write',
        },
      });
    }
    if (url.includes('/user/installations')) {
      return new Response(
        JSON.stringify({
          installations: [
            {
              account: { login: 'masanork' },
              repository_selection: 'selected',
              permissions: { contents: 'write', repository_creation: 'write' },
            },
          ],
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      );
    }
    throw new Error(`Unexpected fetch: ${url}`);
  };
  try {
    const res = await dispatchGitHubVault(
      new Request('https://docs.sorane.dev/api/github/repos/create', {
        method: 'POST',
        headers: { Cookie: `sorane_gh_session=${sealed}`, 'Content-Type': 'application/json' },
        body: JSON.stringify({ name: 'soraneDocs' }),
      }),
      TEST_ENV,
    );
    assert.equal(res.status, 403);
    const body = await res.json();
    assert.match(body.error, /required: administration=write/);
    assert.match(body.error, /selection: selected/);
    assert.match(body.error, /granted: contents:write, repository_creation:write/);
    assert.equal(body.diagnostics.acceptedPermissions, 'administration=write');
    assert.equal(body.diagnostics.installation.repositorySelection, 'selected');
  } finally {
    globalThis.fetch = origFetch;
  }
});

test('GET /api/github/repos reports installed and canCreateRepo flags', async () => {
  const sealed = await sealSession(
    { accessToken: 'ghu_tok', login: 'masanork', vault: null, iat: Date.now() },
    TEST_ENV.GITHUB_SESSION_SECRET,
  );
  const origFetch = globalThis.fetch;
  globalThis.fetch = async (input) => {
    const url = String(input);
    if (url.includes('/user/installations')) {
      return new Response(JSON.stringify({ installations: [] }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    if (url.includes('/user/repos')) {
      return new Response(JSON.stringify([]), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    throw new Error(`Unexpected fetch: ${url}`);
  };
  try {
    const res = await dispatchGitHubVault(
      new Request('https://docs.sorane.dev/api/github/repos', {
        headers: { Cookie: `sorane_gh_session=${sealed}` },
      }),
      TEST_ENV,
    );
    assert.equal(res.status, 200);
    const body = await res.json();
    assert.equal(body.installed, false);
    assert.equal(body.canCreateRepo, false);
    assert.equal(body.installUrl, 'https://github.com/apps/soranedocs-vault/installations/new');
  } finally {
    globalThis.fetch = origFetch;
  }
});

test('GET /api/github/repos requires repository_selection=all on personal installation for canCreateRepo', async () => {
  const sealed = await sealSession(
    { accessToken: 'ghu_tok', login: 'masanork', vault: null, iat: Date.now() },
    TEST_ENV.GITHUB_SESSION_SECRET,
  );
  const origFetch = globalThis.fetch;
  let selection = 'selected';
  globalThis.fetch = async (input) => {
    const url = String(input);
    if (url.includes('/user/installations?')) {
      return new Response(
        JSON.stringify({
          installations: [
            {
              id: 42,
              account: { login: 'masanork' },
              repository_selection: selection,
              html_url: 'https://github.com/settings/installations/42',
              permissions: { contents: 'write', repository_creation: 'write' },
            },
          ],
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      );
    }
    if (url.includes('/user/installations/42/repositories')) {
      return new Response(JSON.stringify({ repositories: [] }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    if (url.includes('/user/repos')) {
      return new Response(JSON.stringify([]), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    throw new Error(`Unexpected fetch: ${url}`);
  };
  try {
    const selectedRes = await dispatchGitHubVault(
      new Request('https://docs.sorane.dev/api/github/repos', {
        headers: { Cookie: `sorane_gh_session=${sealed}` },
      }),
      TEST_ENV,
    );
    assert.equal(selectedRes.status, 200);
    const selectedBody = await selectedRes.json();
    assert.equal(selectedBody.installed, true);
    assert.equal(selectedBody.canCreateRepo, false);
    assert.equal(selectedBody.repoSelection, 'selected');
    assert.equal(selectedBody.installSettingsUrl, 'https://github.com/settings/installations/42');

    selection = 'all';
    const allRes = await dispatchGitHubVault(
      new Request('https://docs.sorane.dev/api/github/repos', {
        headers: { Cookie: `sorane_gh_session=${sealed}` },
      }),
      TEST_ENV,
    );
    assert.equal(allRes.status, 200);
    const allBody = await allRes.json();
    assert.equal(allBody.installed, true);
    assert.equal(allBody.canCreateRepo, true);
    assert.equal(allBody.repoSelection, 'all');
  } finally {
    globalThis.fetch = origFetch;
  }
});

test('GET /api/github/repos paginates installation repositories beyond 100 items', async () => {
  const sealed = await sealSession(
    { accessToken: 'ghu_tok', login: 'masanork', vault: null, iat: Date.now() },
    TEST_ENV.GITHUB_SESSION_SECRET,
  );
  const origFetch = globalThis.fetch;
  const requestedPages = [];
  const makeRepo = (idx) => ({
    full_name: `masanork/repo-${String(idx).padStart(3, '0')}`,
    name: `repo-${String(idx).padStart(3, '0')}`,
    owner: { login: 'masanork' },
    default_branch: 'main',
    private: true,
    updated_at: `2026-12-08T00:${String(Math.floor(idx / 60)).padStart(2, '0')}:${String(idx % 60).padStart(2, '0')}Z`,
  });
  globalThis.fetch = async (input) => {
    const url = String(input);
    if (url.includes('/user/installations?')) {
      return new Response(
        JSON.stringify({
          installations: [
            {
              id: 77,
              account: { login: 'masanork' },
              repository_selection: 'all',
              permissions: { contents: 'write' },
            },
          ],
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      );
    }
    if (url.includes('/user/installations/77/repositories')) {
      const page = Number(new URL(url).searchParams.get('page') || '1');
      requestedPages.push(page);
      const batch =
        page === 1
          ? Array.from({ length: 100 }, (_, i) => makeRepo(i + 1))
          : page === 2
            ? Array.from({ length: 5 }, (_, i) => makeRepo(101 + i))
            : [];
      return new Response(JSON.stringify({ repositories: batch }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    throw new Error(`Unexpected fetch: ${url}`);
  };
  try {
    const res = await dispatchGitHubVault(
      new Request('https://docs.sorane.dev/api/github/repos', {
        headers: { Cookie: `sorane_gh_session=${sealed}` },
      }),
      TEST_ENV,
    );
    assert.equal(res.status, 200);
    const body = await res.json();
    assert.deepEqual(requestedPages, [1, 2]);
    assert.equal(body.repos.length, 105);
    assert.equal(body.repos[0].fullName, 'masanork/repo-105');
  } finally {
    globalThis.fetch = origFetch;
  }
});

test('POST /api/github/repos/create fails with initFailed when index.md commit is rejected', async () => {
  const sealed = await sealSession(
    { accessToken: 'ghu_tok', login: 'masanork', vault: null, iat: Date.now() },
    TEST_ENV.GITHUB_SESSION_SECRET,
  );
  const origFetch = globalThis.fetch;
  globalThis.fetch = async (input, init) => {
    const url = String(input);
    if (url.endsWith('/user/repos') && init?.method === 'POST') {
      return new Response(
        JSON.stringify({
          name: 'soraneDocs',
          owner: { login: 'masanork' },
          default_branch: 'main',
          html_url: 'https://github.com/masanork/soraneDocs',
        }),
        { status: 201, headers: { 'Content-Type': 'application/json' } },
      );
    }
    if (url.includes('/contents/index.md') && init?.method === 'PUT') {
      return new Response(JSON.stringify({ message: 'Resource not accessible by integration' }), {
        status: 403,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    if (url.includes('/user/installations')) {
      return new Response(
        JSON.stringify({
          installations: [
            {
              account: { login: 'masanork' },
              html_url: 'https://github.com/settings/installations/42',
            },
          ],
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      );
    }
    throw new Error(`Unexpected fetch: ${url}`);
  };
  try {
    const res = await dispatchGitHubVault(
      new Request('https://docs.sorane.dev/api/github/repos/create', {
        method: 'POST',
        headers: { Cookie: `sorane_gh_session=${sealed}`, 'Content-Type': 'application/json' },
        body: JSON.stringify({ name: 'soraneDocs' }),
      }),
      TEST_ENV,
    );
    assert.equal(res.status, 409);
    const body = await res.json();
    assert.equal(body.initFailed, true);
    assert.equal(body.repoUrl, 'https://github.com/masanork/soraneDocs');
    assert.equal(body.installSettingsUrl, 'https://github.com/settings/installations/42');
  } finally {
    globalThis.fetch = origFetch;
  }
});

test('POST /api/github/repos/create succeeds with structured OKF help index.md and sets vault cookie', async () => {
  const sealed = await sealSession(
    { accessToken: 'ghu_tok', login: 'masanork', vault: null, iat: Date.now() },
    TEST_ENV.GITHUB_SESSION_SECRET,
  );
  const origFetch = globalThis.fetch;
  let capturedIndexMarkdown = '';
  globalThis.fetch = async (input, init) => {
    const url = String(input);
    if (url.endsWith('/user/repos') && init?.method === 'POST') {
      return new Response(
        JSON.stringify({
          name: 'soraneDocs',
          owner: { login: 'masanork' },
          default_branch: 'main',
          html_url: 'https://github.com/masanork/soraneDocs',
        }),
        { status: 201, headers: { 'Content-Type': 'application/json' } },
      );
    }
    if (url.includes('/contents/index.md') && init?.method === 'PUT') {
      const payload = JSON.parse(String(init.body));
      capturedIndexMarkdown = Buffer.from(payload.content, 'base64').toString('utf8');
      return new Response(JSON.stringify({ content: { sha: 'abc123' } }), {
        status: 201,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    if (url.endsWith('/git/ref/heads/main')) {
      return new Response(JSON.stringify({ object: { sha: 'commit_1' } }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    if (url.endsWith('/git/commits/commit_1')) {
      return new Response(JSON.stringify({ tree: { sha: 'tree_1' } }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    if (url.endsWith('/git/trees')) {
      return new Response(JSON.stringify({ sha: 'tree_2' }), {
        status: 201,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    if (url.endsWith('/git/commits')) {
      return new Response(JSON.stringify({ sha: 'commit_2' }), {
        status: 201,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    if (url.endsWith('/git/refs/heads/main') && init?.method === 'PATCH') {
      return new Response(JSON.stringify({ object: { sha: 'commit_2' } }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    throw new Error(`Unexpected fetch: ${url}`);
  };
  try {
    const res = await dispatchGitHubVault(
      new Request('https://docs.sorane.dev/api/github/repos/create', {
        method: 'POST',
        headers: { Cookie: `sorane_gh_session=${sealed}`, 'Content-Type': 'application/json' },
        body: JSON.stringify({ name: 'soraneDocs' }),
      }),
      TEST_ENV,
    );
    assert.equal(res.status, 201);
    const body = await res.json();
    assert.equal(body.ok, true);
    assert.equal(body.helpSynced, true);
    assert.deepEqual(body.vault, { owner: 'masanork', repo: 'soraneDocs', branch: 'main', rootPath: '' });
    assert.match(res.headers.get('Set-Cookie') || '', /sorane_gh_session=/);
    assert.match(capturedIndexMarkdown, /profile: sorane-okf\/0\.1/);
    assert.match(capturedIndexMarkdown, /\[\[help\/index\|/);
    assert.match(capturedIndexMarkdown, /## 1\. 基本的な使い方/);
    assert.match(capturedIndexMarkdown, /## 2\. 対応しているファイル形式/);
    assert.match(capturedIndexMarkdown, /## 3\. おすすめのフォルダ構成/);
  } finally {
    globalThis.fetch = origFetch;
  }
});

test('POST /api/github/repos/create returns alreadyExists guidance on 422', async () => {
  const sealed = await sealSession(
    { accessToken: 'ghu_tok', login: 'masanork', vault: null, iat: Date.now() },
    TEST_ENV.GITHUB_SESSION_SECRET,
  );
  const origFetch = globalThis.fetch;
  globalThis.fetch = async (input, init) => {
    const url = String(input);
    if (url.endsWith('/user/repos') && init?.method === 'POST') {
      return new Response(
        JSON.stringify({ message: 'Repository creation failed.' }),
        { status: 422, headers: { 'Content-Type': 'application/json' } },
      );
    }
    if (url.includes('/user/installations')) {
      return new Response(
        JSON.stringify({
          installations: [
            {
              account: { login: 'masanork' },
              html_url: 'https://github.com/settings/installations/42',
            },
          ],
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      );
    }
    throw new Error(`Unexpected fetch: ${url}`);
  };
  try {
    const res = await dispatchGitHubVault(
      new Request('https://docs.sorane.dev/api/github/repos/create', {
        method: 'POST',
        headers: { Cookie: `sorane_gh_session=${sealed}`, 'Content-Type': 'application/json' },
        body: JSON.stringify({ name: 'soraneDocs' }),
      }),
      TEST_ENV,
    );
    assert.equal(res.status, 422);
    const body = await res.json();
    assert.equal(body.alreadyExists, true);
    assert.equal(body.installSettingsUrl, 'https://github.com/settings/installations/42');
    assert.match(body.error, /すでに存在するため/);
  } finally {
    globalThis.fetch = origFetch;
  }
});

test('GET /api/ai/models and POST /api/ai/chat dynamically discover and proxy GitHub Copilot API models', async () => {
  const unauth = await dispatchGitHubVault(
    new Request('https://docs.sorane.dev/api/ai/models'),
    TEST_ENV,
  );
  assert.equal(unauth.status, 401);

  const sealed = await sealSession(
    { accessToken: 'ghu_ai_tok', login: 'masanork', vault: null, iat: 1700000000000 },
    TEST_ENV.GITHUB_SESSION_SECRET,
  );

  const origFetch = globalThis.fetch;
  const seenChatModels = [];
  const seenPayloads = [];
  globalThis.fetch = async (input, init) => {
    const url = String(input);
    if (url === 'https://api.github.com/copilot_internal/v2/token') {
      assert.equal(init.headers.Authorization, 'Bearer ghu_ai_tok');
      assert.ok(init.headers['Copilot-Integration-Id']);
      return new Response(
        JSON.stringify({
          token: 'tid=copilot_session_tok',
          expires_at: 1900000000,
          endpoints: { api: 'https://api.individual.githubcopilot.com' },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      );
    }
    if (url === 'https://api.individual.githubcopilot.com/models') {
      assert.equal(init.headers.Authorization, 'Bearer tid=copilot_session_tok');
      return new Response(
        JSON.stringify({
          object: 'list',
          data: [
            {
              id: 'text-embedding-3-small',
              capabilities: { type: 'embeddings' },
            },
            {
              id: 'disabled-chat',
              policy: { state: 'disabled' },
              capabilities: { type: 'chat' },
            },
            {
              id: 'gpt-4.1',
              name: 'GPT-4.1',
              vendor: 'OpenAI',
              model_picker_enabled: true,
              capabilities: {
                type: 'chat',
                limits: { max_prompt_tokens: 64000 },
                supports: { streaming: true, tool_calls: true },
              },
            },
            {
              id: 'gpt-5-mini',
              name: 'GPT-5 mini',
              vendor: 'OpenAI',
              model_picker_enabled: true,
              capabilities: {
                type: 'chat',
                limits: { max_prompt_tokens: 32000 },
                supports: { streaming: true, tool_calls: true },
              },
            },
          ],
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      );
    }
    if (url === 'https://api.individual.githubcopilot.com/chat/completions') {
      assert.equal(init.headers.Authorization, 'Bearer tid=copilot_session_tok');
      assert.equal(init.headers['Openai-Intent'], 'conversation-panel');
      const payload = JSON.parse(String(init.body));
      seenChatModels.push(payload.model);
      seenPayloads.push(payload);
      return new Response('data: {"choices":[{"delta":{"content":"hello"}}]}\n\ndata: [DONE]\n\n', {
        status: 200,
        headers: { 'Content-Type': 'text/event-stream' },
      });
    }
    throw new Error(`Unexpected fetch: ${url}`);
  };

  try {
    const modelsRes = await dispatchGitHubVault(
      new Request('https://docs.sorane.dev/api/ai/models', {
        headers: { Cookie: `sorane_gh_session=${sealed}` },
      }),
      TEST_ENV,
    );
    assert.equal(modelsRes.status, 200);
    const catalog = await modelsRes.json();
    assert.ok(typeof catalog.csrf === 'string' && catalog.csrf.length > 10);
    assert.equal(catalog.provider, 'github-copilot');
    assert.deepEqual(
      catalog.models.map((m) => m.key),
      ['gpt-4.1', 'gpt-5-mini'],
    );
    assert.equal(catalog.defaultModel, 'gpt-4.1');
    assert.equal(catalog.completionModel, 'gpt-5-mini');

    const badCsrf = await dispatchGitHubVault(
      new Request('https://docs.sorane.dev/api/ai/chat', {
        method: 'POST',
        headers: {
          Cookie: `sorane_gh_session=${sealed}`,
          'Content-Type': 'application/json',
          'X-Sorane-CSRF': 'wrong',
        },
        body: JSON.stringify({ model: 'gpt-4.1', messages: [{ role: 'user', content: 'hi' }] }),
      }),
      TEST_ENV,
    );
    assert.equal(badCsrf.status, 403);

    // Explicitly requested available model with system harness and tools
    const chatRes = await dispatchGitHubVault(
      new Request('https://docs.sorane.dev/api/ai/chat', {
        method: 'POST',
        headers: {
          Cookie: `sorane_gh_session=${sealed}`,
          'Content-Type': 'application/json',
          'X-Sorane-CSRF': catalog.csrf,
        },
        body: JSON.stringify({
          model: 'gpt-4.1',
          messages: [
            { role: 'system', content: 'You are soraneDocs AI Assistant.' },
            { role: 'user', content: '一太郎のサンプルを見たい' },
          ],
          tools: [
            {
              type: 'function',
              function: {
                name: 'list_vault_and_samples',
                description: 'List available documents and samples.',
                parameters: { type: 'object', properties: {} },
              },
            },
          ],
        }),
      }),
      TEST_ENV,
    );
    assert.equal(chatRes.status, 200);
    assert.equal(chatRes.headers.get('X-Sorane-Model'), 'gpt-4.1');
    const sseText = await chatRes.text();
    assert.match(sseText, /"content":"hello"/);

    // Stale/unlisted model for completion falls back to dynamically discovered fast completionModel and omits tools
    const completionRes = await dispatchGitHubVault(
      new Request('https://docs.sorane.dev/api/ai/chat', {
        method: 'POST',
        headers: {
          Cookie: `sorane_gh_session=${sealed}`,
          'Content-Type': 'application/json',
          'X-Sorane-CSRF': catalog.csrf,
        },
        body: JSON.stringify({
          model: 'openai/gpt-4.1-mini',
          purpose: 'completion',
          messages: [{ role: 'user', content: 'complete this' }],
          tools: [{ type: 'function', function: { name: 'list_vault_and_samples', description: 'List' } }],
        }),
      }),
      TEST_ENV,
    );
    assert.equal(completionRes.status, 200);
    assert.equal(completionRes.headers.get('X-Sorane-Model'), 'gpt-5-mini');
    assert.deepEqual(seenChatModels, ['gpt-4.1', 'gpt-5-mini']);
    assert.equal(seenPayloads[0].messages[0].role, 'system');
    assert.equal(seenPayloads[0].tools.length, 1);
    assert.equal(seenPayloads[0].tools[0].function.name, 'list_vault_and_samples');
    assert.equal(seenPayloads[1].tools, undefined);
  } finally {
    globalThis.fetch = origFetch;
  }
});

test('GET /api/ai/models supports X-Sorane-Copilot-Token PAT, direct Bearer fallback, and rich diagnostics', async () => {
  const origFetch = globalThis.fetch;
  let directMode = true;
  globalThis.fetch = async (input, init) => {
    const url = String(input);
    if (url === 'https://api.github.com/copilot_internal/v2/token') {
      assert.equal(init.headers.Authorization, 'Bearer github_pat_copilot_test');
      return new Response(JSON.stringify({ message: 'Resource not accessible by integration' }), {
        status: 403,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    if (url === 'https://api.githubcopilot.com/models') {
      assert.equal(init.headers.Authorization, 'Bearer github_pat_copilot_test');
      if (directMode) {
        return new Response(
          JSON.stringify({
            object: 'list',
            data: [{ id: 'gpt-4.1-mini', name: 'GPT-4.1 mini', model_picker_enabled: true, capabilities: { type: 'chat' } }],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      return new Response(JSON.stringify({ message: 'unauthorized' }), {
        status: 401,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    throw new Error(`Unexpected fetch: ${url}`);
  };

  try {
    const okRes = await dispatchGitHubVault(
      new Request('https://docs.sorane.dev/api/ai/models', {
        headers: {
          Origin: 'https://docs.sorane.dev',
          'X-Sorane-Copilot-Token': 'github_pat_copilot_test',
        },
      }),
      TEST_ENV,
    );
    assert.equal(okRes.status, 200);
    const okBody = await okRes.json();
    assert.equal(okBody.models.length, 1);
    assert.equal(okBody.models[0].key, 'gpt-4.1-mini');

    directMode = false;
    const failRes = await dispatchGitHubVault(
      new Request('https://docs.sorane.dev/api/ai/models', {
        headers: {
          Origin: 'https://docs.sorane.dev',
          'X-Sorane-Copilot-Token': 'github_pat_copilot_test',
        },
      }),
      TEST_ENV,
    );
    assert.equal(failRes.status, 200);
    const failBody = await failRes.json();
    assert.equal(failBody.error, 'copilot_unavailable');
    assert.match(failBody.detail, /token_exchange: HTTP 403/);
    assert.match(failBody.detail, /direct: HTTP 401/);
  } finally {
    globalThis.fetch = origFetch;
  }
});

test('detectSoraneContentDir extracts build.content_dir from sorane.yaml', () => {
  assert.equal(
    detectSoraneContentDir('site:\n  title: Demo\nbuild:\n  content_dir: "docs/content"\n'),
    'docs/content',
  );
  assert.equal(
    detectSoraneContentDir('site:\n  title: Demo\nbuild:\n  out_dir: dist\n'),
    'content',
  );
  assert.equal(
    detectSoraneContentDir('build:\n  content_dir: ../escape\n'),
    'content',
  );
});

test('POST /api/github/vault auto-detects build.content_dir from sorane.yaml when rootPath is omitted', async () => {
  const sealed = await sealSession(
    { accessToken: 'ghu_tok', login: 'masanork', vault: null, iat: Date.now() },
    TEST_ENV.GITHUB_SESSION_SECRET,
  );
  const yaml = 'site:\n  title: Demo\nbuild:\n  content_dir: docs/pages\n';
  const origFetch = globalThis.fetch;
  globalThis.fetch = async (input) => {
    const url = String(input);
    if (url.endsWith('/repos/masanork/site')) {
      return new Response(JSON.stringify({ default_branch: 'main' }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    if (url.endsWith('/repos/masanork/site/contents/sorane.yaml?ref=main')) {
      return new Response(
        JSON.stringify({ encoding: 'base64', content: Buffer.from(yaml, 'utf8').toString('base64') }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      );
    }
    throw new Error(`Unexpected fetch: ${url}`);
  };
  try {
    const res = await dispatchGitHubVault(
      new Request('https://docs.sorane.dev/api/github/vault', {
        method: 'POST',
        headers: { Cookie: `sorane_gh_session=${sealed}`, 'Content-Type': 'application/json' },
        body: JSON.stringify({ owner: 'masanork', repo: 'site' }),
      }),
      TEST_ENV,
    );
    assert.equal(res.status, 200);
    const body = await res.json();
    assert.equal(body.ok, true);
    assert.equal(body.vault.rootPath, 'docs/pages');
    assert.equal(body.detectedSoraneContentDir, 'docs/pages');
  } finally {
    globalThis.fetch = origFetch;
  }
});

test('POST /api/github/sync-help commits localized help files under rootPath', async () => {
  const unauthVault = await sealSession(
    { accessToken: 'ghu_tok', login: 'masanork', vault: null, iat: Date.now() },
    TEST_ENV.GITHUB_SESSION_SECRET,
  );
  const noVaultRes = await dispatchGitHubVault(
    new Request('https://docs.sorane.dev/api/github/sync-help', {
      method: 'POST',
      headers: { Cookie: `sorane_gh_session=${unauthVault}`, 'Content-Type': 'application/json' },
      body: JSON.stringify({ lang: 'en' }),
    }),
    TEST_ENV,
  );
  assert.equal(noVaultRes.status, 400);

  const sealed = await sealSession(
    {
      accessToken: 'ghu_tok',
      login: 'masanork',
      vault: { owner: 'masanork', repo: 'notes', branch: 'main', rootPath: 'docs' },
      iat: Date.now(),
    },
    TEST_ENV.GITHUB_SESSION_SECRET,
  );
  let capturedTree = null;
  const origFetch = globalThis.fetch;
  globalThis.fetch = async (input, init) => {
    const url = String(input);
    if (url.endsWith('/repos/masanork/notes/git/ref/heads/main')) {
      return new Response(JSON.stringify({ object: { sha: 'commit_1' } }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    if (url.endsWith('/repos/masanork/notes/git/commits/commit_1')) {
      return new Response(JSON.stringify({ tree: { sha: 'tree_1' } }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    if (url.endsWith('/repos/masanork/notes/git/trees')) {
      capturedTree = JSON.parse(String(init?.body || '{}'));
      return new Response(JSON.stringify({ sha: 'tree_2' }), {
        status: 201,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    if (url.endsWith('/repos/masanork/notes/git/commits')) {
      return new Response(JSON.stringify({ sha: 'commit_2' }), {
        status: 201,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    if (url.endsWith('/repos/masanork/notes/git/refs/heads/main') && init?.method === 'PATCH') {
      return new Response(JSON.stringify({ object: { sha: 'commit_2' } }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    throw new Error(`Unexpected fetch: ${url}`);
  };
  try {
    const res = await dispatchGitHubVault(
      new Request('https://docs.sorane.dev/api/github/sync-help', {
        method: 'POST',
        headers: { Cookie: `sorane_gh_session=${sealed}`, 'Content-Type': 'application/json' },
        body: JSON.stringify({ lang: 'en-US' }),
      }),
      TEST_ENV,
    );
    assert.equal(res.status, 200);
    const body = await res.json();
    assert.equal(body.ok, true);
    assert.equal(body.locale, 'en');
    assert.equal(body.count, 23);
    assert.equal(body.commitSha, 'commit_2');
    assert.ok(capturedTree);
    assert.equal(capturedTree.base_tree, 'tree_1');
    assert.equal(capturedTree.tree.length, 23);
    assert.ok(capturedTree.tree.some((item) => item.path === 'docs/help/index.md' && item.content.includes('Help Index')));
    assert.ok(capturedTree.tree.some((item) => item.path === 'docs/help/markdown-blocks.md'));
    assert.ok(capturedTree.tree.some((item) => item.path === 'docs/help/electronic-filing.md'));
    assert.ok(capturedTree.tree.some((item) => item.path === 'docs/help/ai-assistant-and-mcp.md'));
    assert.ok(capturedTree.tree.some((item) => item.path === 'docs/help/samples/index.md'));
    assert.ok(capturedTree.tree.some((item) => item.path === 'docs/help/samples/mynumber-act-ch1.xml'));
    assert.ok(capturedTree.tree.some((item) => item.path === 'docs/help/shortcuts.md'));
  } finally {
    globalThis.fetch = origFetch;
  }
});

test('expired GitHub accessToken automatically refreshes via refresh_token and updates Set-Cookie', async () => {
  const origFetch = globalThis.fetch;
  let refreshCalled = false;
  globalThis.fetch = async (url, init) => {
    if (String(url) === 'https://github.com/login/oauth/access_token') {
      const payload = JSON.parse(String(init?.body ?? '{}'));
      assert.equal(payload.grant_type, 'refresh_token');
      assert.equal(payload.refresh_token, 'ghr_old_refresh');
      refreshCalled = true;
      return new Response(
        JSON.stringify({
          access_token: 'ghu_new_access',
          refresh_token: 'ghr_new_refresh',
          expires_in: 28800,
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      );
    }
    throw new Error(`Unexpected fetch: ${url}`);
  };
  try {
    const expiredSealed = await sealSession(
      {
        accessToken: 'ghu_old_access',
        refreshToken: 'ghr_old_refresh',
        expiresAt: Date.now() - 10_000,
        login: 'masanork',
        vault: null,
        iat: Date.now() - 3600_000,
      },
      TEST_ENV.GITHUB_SESSION_SECRET,
    );
    const res = await dispatchGitHubVault(
      new Request('https://docs.sorane.dev/api/github/session', {
        headers: { Cookie: `sorane_gh_session=${expiredSealed}` },
      }),
      TEST_ENV,
    );
    assert.equal(res.status, 200);
    assert.equal(refreshCalled, true);
    const setCookie = res.headers.get('Set-Cookie') ?? '';
    const match = setCookie.match(/sorane_gh_session=([^;]+)/);
    assert.ok(match);
    const updated = await unsealSession(match[1], TEST_ENV.GITHUB_SESSION_SECRET);
    assert.equal(updated?.accessToken, 'ghu_new_access');
    assert.equal(updated?.refreshToken, 'ghr_new_refresh');
    assert.ok((updated?.expiresAt ?? 0) > Date.now());
  } finally {
    globalThis.fetch = origFetch;
  }
});

test('DELETE /api/github/file resolves blob SHA, deletes on GitHub, and handles missing files idempotently', async () => {
  const sealed = await sealSession(
    {
      accessToken: 'ghu_tok',
      login: 'masanork',
      vault: { owner: 'sorane-dev', repo: 'vault', branch: 'main', rootPath: '' },
      iat: Date.now(),
    },
    TEST_ENV.GITHUB_SESSION_SECRET,
  );

  // Reject path traversal
  const badPathRes = await dispatchGitHubVault(
    new Request('https://docs.sorane.dev/api/github/file?path=../secret.md', {
      method: 'DELETE',
      headers: { Cookie: `sorane_gh_session=${sealed}` },
    }),
    TEST_ENV,
  );
  assert.equal(badPathRes.status, 400);

  const origFetch = globalThis.fetch;
  const calls = [];
  let exists = true;
  globalThis.fetch = async (input, init = {}) => {
    const url = String(input);
    const method = (init.method || 'GET').toUpperCase();
    calls.push({ url, method, body: init.body ? JSON.parse(String(init.body)) : null });
    if (method === 'GET' && url.includes('/repos/sorane-dev/vault/contents/notes/old.md')) {
      if (!exists) {
        return new Response(JSON.stringify({ message: 'Not Found' }), { status: 404 });
      }
      return new Response(JSON.stringify({ sha: 'blob_sha_123' }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    }
    if (method === 'DELETE' && url.includes('/repos/sorane-dev/vault/contents/notes/old.md')) {
      return new Response(
        JSON.stringify({
          commit: { sha: 'commit_del_456', html_url: 'https://github.com/sorane-dev/vault/commit/commit_del_456' },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      );
    }
    throw new Error(`Unexpected fetch: ${method} ${url}`);
  };
  try {
    const res = await dispatchGitHubVault(
      new Request('https://docs.sorane.dev/api/github/file?path=notes/old.md', {
        method: 'DELETE',
        headers: {
          Cookie: `sorane_gh_session=${sealed}`,
          'X-Commit-Message': 'Move notes/old.md to .trash',
        },
      }),
      TEST_ENV,
    );
    assert.equal(res.status, 200);
    const data = await res.json();
    assert.equal(data.ok, true);
    assert.equal(data.deleted, true);
    assert.equal(data.commitSha, 'commit_del_456');
    assert.equal(calls.length, 2);
    assert.equal(calls[1].method, 'DELETE');
    assert.equal(calls[1].body.sha, 'blob_sha_123');
    assert.equal(calls[1].body.branch, 'main');
    assert.equal(calls[1].body.message, 'Move notes/old.md to .trash');

    // Second delete when already 404 returns idempotent { ok: true, deleted: false }
    exists = false;
    const resMissing = await dispatchGitHubVault(
      new Request('https://docs.sorane.dev/api/github/file?path=notes/old.md', {
        method: 'DELETE',
        headers: { Cookie: `sorane_gh_session=${sealed}` },
      }),
      TEST_ENV,
    );
    assert.equal(resMissing.status, 200);
    const missingBody = await resMissing.json();
    assert.deepEqual(missingBody, { ok: true, deleted: false });
  } finally {
    globalThis.fetch = origFetch;
  }
});


