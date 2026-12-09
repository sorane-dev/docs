// SPDX-License-Identifier: AGPL-3.0-only
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { ALLOWED_ASR_ASSETS, dispatchAsrModels } from '../../worker/asr-models.js';
import { CORE_ASR_MODELS, buildAsrModelUrls } from '../../www/model-store.js';

test('dispatchAsrModels ignores unrelated paths and rejects invalid methods/queries/files', async () => {
  assert.equal(await dispatchAsrModels(new Request('https://docs.sorane.dev/api/ocr-models/foo')), null);

  const post = await dispatchAsrModels(new Request('https://docs.sorane.dev/api/asr-models/tokenizer.json', { method: 'POST' }));
  assert.equal(post.status, 405);

  const query = await dispatchAsrModels(new Request('https://docs.sorane.dev/api/asr-models/tokenizer.json?v=1'));
  assert.equal(query.status, 400);

  const unknown = await dispatchAsrModels(new Request('https://docs.sorane.dev/api/asr-models/evil.onnx'));
  assert.equal(unknown.status, 404);

  const traversal = await dispatchAsrModels(new Request('https://docs.sorane.dev/api/asr-models/sub/tokenizer.json'));
  assert.equal(traversal.status, 404);
});

test('dispatchAsrModels streams allowed Whisper-tiny assets with nosniff and immutable cache', async () => {
  for (const spec of CORE_ASR_MODELS) {
    assert.ok(Object.prototype.hasOwnProperty.call(ALLOWED_ASR_ASSETS, spec.filename));
    const urls = buildAsrModelUrls(spec.filename);
    assert.equal(urls[0], `/api/asr-models/${spec.filename}`);
    assert.equal(urls[1], spec.directUrl);
  }

  let fetchedUrl = '';
  const res = await dispatchAsrModels(
    new Request('https://docs.sorane.dev/api/asr-models/whisper_tiny_encoder.onnx'),
    async (url) => {
      fetchedUrl = String(url);
      return new Response(new Uint8Array([1, 2, 3, 4]), {
        status: 200,
        headers: { 'content-length': '4' },
      });
    },
  );
  assert.equal(fetchedUrl, ALLOWED_ASR_ASSETS['whisper_tiny_encoder.onnx'].upstreamUrl);
  assert.equal(res.status, 200);
  assert.equal(res.headers.get('X-Content-Type-Options'), 'nosniff');
  assert.equal(res.headers.get('Content-Length'), '4');
  assert.match(res.headers.get('Cache-Control'), /immutable/);
  const body = new Uint8Array(await res.arrayBuffer());
  assert.deepEqual(body, new Uint8Array([1, 2, 3, 4]));
});
