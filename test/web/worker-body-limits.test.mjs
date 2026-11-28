// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import test from 'node:test';
import { dispatchGitHubVault, sealSession } from '../../worker/github-vault.js';
import { BodyTooLargeError, readBody } from '../../worker/request-body.js';
import { dispatchSpotRelay } from '../../worker/spot-relay.js';
import { dispatchVcDirectPost } from '../../worker/vc-direct-post.js';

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

test('Spot, VC and Copilot return 413 before parsing or upstream access', async () => {
  const cases = [
    [dispatchSpotRelay, '/api/relay/v1/tenants', 4097],
    [dispatchVcDirectPost, '/api/vc/direct-post', 4 * 1024 * 1024],
    [
      request => dispatchGitHubVault(request, {
        GITHUB_APP_CLIENT_ID: 'test-id',
        GITHUB_APP_CLIENT_SECRET: 'test-secret',
        GITHUB_SESSION_SECRET: 'test-session-secret',
      }),
      '/api/ai/chat',
      1024 * 1024 + 1,
    ],
  ];
  for (const [dispatch, path, length] of cases) {
    const request = new Request('https://docs.example' + path, {
      method: 'POST',
      headers: { 'Content-Length': String(length), 'X-Sorane-Copilot-Token': 'test-token' },
      body: '{}',
    });
    assert.equal((await dispatch(request))?.status, 413, path);
  }
});

test('JSON with the wrong top-level shape returns 400', async () => {
  for (const [dispatch, path] of [
    [dispatchSpotRelay, '/api/relay/v1/submit'],
    [dispatchVcDirectPost, '/api/vc/direct-post'],
  ]) {
    const response = await dispatch(new Request('https://docs.example' + path, {
      method: 'POST', body: 'null',
    }));
    assert.equal(response?.status, 400, path);
  }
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

test('VC relay bounds the verifier response before decoding it', async t => {
  t.mock.method(globalThis, 'fetch', async () => new Response('response', {
    headers: { 'Content-Length': String(256 * 1024 + 1) },
  }));
  const response = await dispatchVcDirectPost(new Request('https://docs.example/api/vc/direct-post', {
    method: 'POST', body: JSON.stringify({ response_uri: 'https://verifier.example/callback', form_body: 'example=1' }),
  }));
  assert.equal(response?.status, 502);
  assert.deepEqual(await response.json(), { error: 'verifier_response_too_large' });
});
