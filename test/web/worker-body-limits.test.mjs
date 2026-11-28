// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import test from 'node:test';
import { dispatchGitHubVault } from '../../worker/github-vault.js';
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
