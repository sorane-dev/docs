// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import test from 'node:test';
import { dispatchGitHubVault, sealSession } from '../../worker/github-vault.js';
import { BodyTooLargeError, readBody } from '../../worker/request-body.js';

test('body reader counts actual streamed bytes even with a misleading length', async () => {
  let cancelled = false;
  const body = new ReadableStream({
    pull(controller) { controller.enqueue(new Uint8Array(2)); },
    cancel() { cancelled = true; },
  });
  const request = new Request('https://docs.example/', {
    method: 'POST', headers: { 'Content-Length': '1' }, body, duplex: 'half',
  });
  await assert.rejects(readBody(request, 3), BodyTooLargeError);
  assert.equal(cancelled, true);
  assert.equal((await readBody(new Response('ab'), 2)).byteLength, 2);
});

test('Copilot returns 413 before parsing or upstream access', async () => {
  const request = new Request('https://docs.example/api/ai/chat', {
    method: 'POST',
    headers: {
      'Content-Length': String(1024 * 1024 + 1),
      'X-Sorane-Copilot-Token': 'test-token',
    },
    body: '{}',
  });
  const response = await dispatchGitHubVault(request, {
    GITHUB_APP_CLIENT_ID: 'test-id',
    GITHUB_APP_CLIENT_SECRET: 'test-secret',
    GITHUB_SESSION_SECRET: 'test-session-secret',
  });
  assert.equal(response?.status, 413, '/api/ai/chat');
});

test('Vault streams raw blob bytes with the original ETag and rejects oversized uploads', async t => {
  const env = {
    GITHUB_APP_CLIENT_ID: 'test-id',
    GITHUB_APP_CLIENT_SECRET: 'test-secret',
    GITHUB_SESSION_SECRET: 'test-session-secret',
  };
  const token = await sealSession({
    accessToken: 'test-token', login: 'tester', iat: Date.now(),
    vault: { owner: 'owner', repo: 'docs', branch: 'main', rootPath: '' },
  }, env.GITHUB_SESSION_SECRET);
  const cookie = `sorane_gh_session=${token}`;
  const upstream = new Response(new Uint8Array([0, 1, 255]));
  t.mock.method(globalThis, 'fetch', async url => {
    if (url.includes('/contents/')) return Response.json({ sha: 'blob-sha' });
    assert.match(url, /\/git\/blobs\/blob-sha$/);
    return upstream;
  });
  const url = 'https://docs.example/api/github/file?path=sample.xlsx';
  const download = await dispatchGitHubVault(new Request(url, { headers: { Cookie: cookie } }), env);
  assert.equal(download?.status, 200);
  assert.equal(download.headers.get('etag'), '"blob-sha"');
  assert.equal(upstream.bodyUsed, false);
  assert.deepEqual(new Uint8Array(await download.arrayBuffer()), new Uint8Array([0, 1, 255]));

  const upload = await dispatchGitHubVault(new Request(url, {
    method: 'PUT',
    headers: { Cookie: cookie, 'Content-Length': String(8 * 1024 * 1024 + 1) },
    body: new Uint8Array([0]),
  }), env);
  assert.equal(upload?.status, 413);
  assert.equal(globalThis.fetch.mock.callCount(), 2);
});
