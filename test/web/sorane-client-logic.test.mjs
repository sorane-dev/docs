// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import test from 'node:test';
import { createGoogleVaultClient } from '../../www/sorane-google-vault.js';
import {
  base64ToBytes,
  buildLiveAudioChunkMessage,
  buildLiveTextTurnMessage,
  buildLiveToolResponseMessage,
  bytesToBase64,
  createLiveDocumentController,
  selectPreferredLiveModel,
} from '../../www/sorane-gemini-live.js';
import {
  clearKey,
  computeJwkThumbprintShort,
  pollCrossDeviceRelayOnce,
  signEs256,
  submitOid4vpDirectPost,
  verifyEs256,
} from '../../www/sorane-webcrypto-vc.js';

test('createGoogleVaultClient handles login URLs, CRUD, Gemini SSE streaming, and HTTP errors', async () => {
  const seen = [];
  const mockFetch = async (url, init) => {
    seen.push({ url, init });
    if (url === '/api/google/auth/session') {
      return new Response(JSON.stringify({ authenticated: true, email: 'a@example.com' }), { status: 200 });
    }
    if (url === '/api/google/auth/logout') {
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    }
    if (url === '/api/google/drive/vault/init') {
      return new Response(JSON.stringify({ folder_id: 'fld-1' }), { status: 200 });
    }
    if (url.startsWith('/api/google/drive/files')) {
      return new Response(JSON.stringify({ files: [{ id: 'f1', name: 'doc.md' }] }), { status: 200 });
    }
    if (url === '/api/google/drive/file?id=f1') {
      return new Response('# Hello', { status: 200 });
    }
    if (url === '/api/google/drive/file?id=missing') {
      return new Response('nope', { status: 404 });
    }
    if (url.startsWith('/api/google/drive/file?')) {
      return new Response(JSON.stringify({ id: 'f2', name: 'saved.md' }), { status: 200 });
    }
    if (url === '/api/google/gemini/generate') {
      return new Response(JSON.stringify({ error: 'quota_exceeded', detail: 'limit' }), { status: 429 });
    }
    if (url === '/api/google/gemini/models') {
      return new Response(JSON.stringify({ error: 'google_login_required', detail: 'reauth' }), { status: 401 });
    }
    if (url === '/api/google/gemini/stream') {
      const encoder = new TextEncoder();
      const stream = new ReadableStream({
        start(controller) {
          controller.enqueue(encoder.encode('data: {"a":1}\r\ndata: {"b":'));
          controller.enqueue(encoder.encode('2}\ndata: [DONE]'));
          controller.close();
        },
      });
      return new Response(stream, { status: 200 });
    }
    return new Response('{}', { status: 500 });
  };

  const client = createGoogleVaultClient(mockFetch);
  assert.equal(
    client.buildLoginUrl({ includeGemini: true, hostedDomain: 'city.jp', redirect: '/editor' }),
    '/api/google/auth/login?include_gemini=1&hd=city.jp&redirect=%2Feditor',
  );
  assert.equal((await client.getSession()).email, 'a@example.com');
  assert.equal((await client.initVault('Notes')).folder_id, 'fld-1');
  assert.equal((await client.listFiles('fld-1')).files.length, 1);
  assert.equal(await client.readFileText('f1'), '# Hello');
  await assert.rejects(() => client.readFileText('missing'), /HTTP 404/);
  assert.equal((await client.saveFile({ name: 'saved.md', content: 'hi', folderId: 'fld-1' })).id, 'f2');
  await assert.rejects(
    () => client.generateWithGemini('hello'),
    (err) => err.message === 'quota_exceeded' && err.status === 429 && err.detail === 'limit',
  );
  await assert.rejects(() => client.getGeminiModels(), /google_login_required: reauth/);

  const lines = [];
  await client.streamGeminiChat('{"messages":[]}', (line) => lines.push(line));
  assert.deepEqual(lines, ['data: {"a":1}', 'data: {"b":2}', 'data: [DONE]']);
  assert.equal((await client.logout()).ok, true);
  assert.ok(seen.length >= 9);
});

test('sorane-gemini-live.ts pure message builders and document controller error/edge paths', async () => {
  const bytes = new Uint8Array([0, 1, 2, 254, 255]);
  assert.deepEqual(base64ToBytes(bytesToBase64(bytes)), bytes);

  const audioMsg = buildLiveAudioChunkMessage('AAAA', 24000);
  assert.equal(audioMsg.realtimeInput.mediaChunks[0].mimeType, 'audio/pcm;rate=24000');

  const textMsg = buildLiveTextTurnMessage('こんにちは', false);
  assert.equal(textMsg.clientContent.turnComplete, false);
  assert.equal(textMsg.clientContent.turns[0].parts[0].text, 'こんにちは');

  const toolMsg = buildLiveToolResponseMessage([{ id: '1', name: 'read_active_document', response: { ok: true } }]);
  assert.equal(toolMsg.toolResponse.functionResponses[0].name, 'read_active_document');

  assert.equal(selectPreferredLiveModel([], undefined), 'gemini-2.5-flash-native-audio-preview-12-2025');

  // Empty document & error branches in createLiveDocumentController
  let docText = 'dup\ndup\n';
  let activeFile = { id: 'f1', name: 'dup.md' };
  const ctrl = createLiveDocumentController({
    getOpenedFile: () => activeFile,
    readFileText: async () => docText,
    saveFileText: async ({ content }) => {
      docText = content;
    },
  });

  // Undo when empty
  assert.equal((await ctrl.executeToolCall({ name: 'undo_last_document_edit', args: {} })).error, 'nothing_to_undo');

  // Duplicate match rejected
  assert.equal(
    (await ctrl.executeToolCall({ name: 'replace_document_text', args: { expected: 'dup', replacement: 'x' } })).error,
    'expected_not_unique',
  );

  // Empty expected on non-empty doc rejected
  assert.equal(
    (await ctrl.executeToolCall({ name: 'replace_document_text', args: { expected: '', replacement: 'x' } })).error,
    'expected_required',
  );

  // Unknown tool rejected
  assert.equal((await ctrl.executeToolCall({ name: 'unknown_tool', args: {} })).error, 'unknown_tool');

  // Empty doc replacement & append
  docText = '';
  activeFile = { id: 'f2', name: 'empty.md' };
  assert.equal(
    (await ctrl.executeToolCall({ name: 'replace_document_text', args: { expected: '', replacement: 'first' } })).ok,
    true,
  );
  assert.equal(docText, 'first');

  // No active document
  activeFile = null;
  assert.equal(
    (await ctrl.executeToolCall({ name: 'read_active_document', args: {} })).error,
    'no_active_google_drive_document',
  );
});

test('sorane-webcrypto-vc.ts rejects invalid JWKs, auto-initializes keys, rejects bad signatures, and handles direct post / relay errors', async () => {
  await assert.rejects(() => computeJwkThumbprintShort({ kty: 'RSA' }), /EC P-256/);
  await clearKey('auto-init-role');
  const autoSig = await signEs256('auto-init-role', new Uint8Array([1, 2, 3]));
  assert.equal(autoSig.length, 64);
  await clearKey('auto-init-role');
  await assert.rejects(() => verifyEs256({ kty: 'EC', crv: 'P-256', x: 'a', y: 'b' }, 'x', new Uint8Array(10)));

  const origFetch = globalThis.fetch;
  try {
    globalThis.fetch = async () =>
      new Response(JSON.stringify({ redirect_uri: 'https://verifier.example.jp/ok' }), { status: 200 });
    const direct = await submitOid4vpDirectPost('https://verifier.example.jp/post', 'vp_token=1');
    assert.equal(direct.relayed, false);
    assert.equal(direct.redirect_uri, 'https://verifier.example.jp/ok');

    const { generateSpotSigningKey } = await import('../../www/spot/relay-auth.js');
    const signingKey = await generateSpotSigningKey('ES256');
    globalThis.fetch = async () => new Response('fail', { status: 500 });
    await assert.rejects(
      () =>
        pollCrossDeviceRelayOnce({
          relayBase: 'https://docs.sorane.dev',
          tenantId: 't-1',
          signingKey,
          session: /** @type {any} */ ({ sessionId: 's-1' }),
          fetchImpl: globalThis.fetch,
        }),
      /500/,
    );
  } finally {
    globalThis.fetch = origFetch;
  }
});
