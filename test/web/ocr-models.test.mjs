// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import test from 'node:test';
import { ALLOWED_OCR_ASSETS, dispatchOcrModels } from '../../worker/ocr-models.js';

test('dispatchOcrModels ignores non-matching paths and rejects unsupported methods/queries/files', async () => {
  assert.equal(await dispatchOcrModels(new Request('https://docs.sorane.dev/api/egov-law/laws')), null);

  const postRes = await dispatchOcrModels(
    new Request('https://docs.sorane.dev/api/ocr-models/deim-s-1024x1024-261124.onnx', { method: 'POST' }),
  );
  assert.equal(postRes.status, 405);
  assert.equal(postRes.headers.get('allow'), 'GET, HEAD');

  const queryRes = await dispatchOcrModels(
    new Request('https://docs.sorane.dev/api/ocr-models/deim-s-1024x1024-261124.onnx?foo=1'),
  );
  assert.equal(queryRes.status, 400);

  const unknownRes = await dispatchOcrModels(
    new Request('https://docs.sorane.dev/api/ocr-models/evil.onnx'),
  );
  assert.equal(unknownRes.status, 404);

  const traversalRes = await dispatchOcrModels(
    new Request('https://docs.sorane.dev/api/ocr-models/sub/deim-s-1024x1024-261124.onnx'),
  );
  assert.equal(traversalRes.status, 404);
});

test('dispatchOcrModels streams allowlisted ONNX weights and licenses with immutable cache headers', async () => {
  const payload = new Uint8Array([0x08, 0x07, 0x12, 0x04, 0x6f, 0x6e, 0x6e, 0x78]);
  let requestedUrl = '';
  const fakeFetch = async (url, init) => {
    requestedUrl = String(url);
    return new Response(init?.method === 'HEAD' ? null : payload, {
      status: 200,
      headers: { 'Content-Length': String(payload.byteLength) },
    });
  };

  const getRes = await dispatchOcrModels(
    new Request('https://docs.sorane.dev/api/ocr-models/deim-s-1024x1024-261124.onnx'),
    fakeFetch,
  );
  assert.equal(getRes.status, 200);
  assert.equal(
    requestedUrl,
    ALLOWED_OCR_ASSETS['deim-s-1024x1024-261124.onnx'].upstreamUrl,
  );
  assert.equal(getRes.headers.get('cache-control'), 'public, max-age=31536000, immutable');
  assert.equal(getRes.headers.get('content-type'), 'application/octet-stream');
  assert.equal(getRes.headers.get('content-length'), '8');
  assert.equal(getRes.headers.get('x-content-type-options'), 'nosniff');
  const body = new Uint8Array(await getRes.arrayBuffer());
  assert.deepEqual([...body], [...payload]);

  const headRes = await dispatchOcrModels(
    new Request('https://docs.sorane.dev/api/ocr-models/LICENCE-NDLOCR.txt', { method: 'HEAD' }),
    fakeFetch,
  );
  assert.equal(headRes.status, 200);
  assert.equal(headRes.headers.get('cache-control'), 'public, max-age=86400');
  assert.equal((await headRes.arrayBuffer()).byteLength, 0);
});
