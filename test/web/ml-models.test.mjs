// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  ASR_PROXY_PREFIX,
  CORE_ASR_LICENSES,
  CORE_ASR_MODELS,
  CORE_OCR_LICENSES,
  CORE_OCR_MODELS,
  NDL_DIRECT_BASE_URL,
  OCR_PROXY_PREFIX,
  buildAsrModelUrls,
  buildOcrModelUrls,
  computeSha256Hex,
  importLocalAsrModel,
  importLocalModel,
  importLocalOcrModel,
  loadModelBytes,
} from '../../www/model-store.js';
import { ALLOWED_OCR_ASSETS } from '../../worker/ocr-models.js';
import { ALLOWED_ASR_ASSETS } from '../../worker/asr-models.js';

function createFakeIdb() {
  const stores = new Map();
  const keyPaths = new Map();
  const keyString = (name, kOrV, isVal) => {
    const kp = keyPaths.get(name);
    const arr = Array.isArray(kp) ? (isVal ? kp.map((f) => kOrV[f]) : kOrV) : [isVal ? kOrV[kp] : kOrV];
    return JSON.stringify(arr);
  };
  const db = {
    objectStoreNames: { contains: (name) => stores.has(name) },
    createObjectStore: (name, opts) => {
      stores.set(name, new Map());
      keyPaths.set(name, opts?.keyPath ?? 'id');
      return {};
    },
    transaction: () => {
      let done = false;
      const tx = {
        oncomplete: null,
        onerror: null,
        objectStore: (name) => {
          const map = stores.get(name) ?? new Map();
          const complete = () => {
            if (!done) {
              done = true;
              queueMicrotask(() => tx.oncomplete && tx.oncomplete());
            }
          };
          return {
            put: (v) => {
              map.set(keyString(name, v, true), structuredClone(v));
              complete();
              return {};
            },
            delete: (k) => {
              map.delete(keyString(name, k, false));
              complete();
              return {};
            },
            get: (k) => {
              const req = { result: map.get(keyString(name, k, false)), onsuccess: null, onerror: null };
              queueMicrotask(() => req.onsuccess && req.onsuccess());
              return req;
            },
            getAll: () => {
              const req = { result: [...map.values()], onsuccess: null, onerror: null };
              queueMicrotask(() => req.onsuccess && req.onsuccess());
              return req;
            },
          };
        },
      };
      return tx;
    },
  };
  return {
    open: () => {
      const req = { result: db, onupgradeneeded: null, onsuccess: null, onerror: null };
      queueMicrotask(() => {
        if (req.onupgradeneeded) req.onupgradeneeded();
        if (req.onsuccess) req.onsuccess();
      });
      return req;
    },
  };
}

test('ML model manifest stays aligned across data/ml-models.json, model-store, and Worker allowlists', () => {
  const root = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
  const json = JSON.parse(readFileSync(join(root, 'data/ml-models.json'), 'utf8'));

  assert.equal(NDL_DIRECT_BASE_URL, json.ocr.baseUrl);
  assert.equal(OCR_PROXY_PREFIX, json.ocr.proxyPrefix);
  assert.equal(ASR_PROXY_PREFIX, json.asr.proxyPrefix);

  assert.equal(CORE_OCR_MODELS.length, json.ocr.models.length);
  for (let i = 0; i < json.ocr.models.length; i++) {
    assert.equal(CORE_OCR_MODELS[i].id, json.ocr.models[i].id);
    assert.equal(CORE_OCR_MODELS[i].filename, json.ocr.models[i].filename);
    assert.equal(CORE_OCR_MODELS[i].sha256, json.ocr.models[i].sha256);
    assert.equal(ALLOWED_OCR_ASSETS[json.ocr.models[i].filename]?.upstreamUrl, json.ocr.models[i].url);
    assert.equal(ALLOWED_OCR_ASSETS[json.ocr.models[i].filename]?.immutable, true);
  }
  for (const lic of json.ocr.licenses) {
    assert.equal(ALLOWED_OCR_ASSETS[lic.filename]?.upstreamUrl, lic.upstreamUrl);
    assert.equal(ALLOWED_OCR_ASSETS[lic.filename]?.immutable, false);
  }

  assert.equal(CORE_ASR_MODELS.length, json.asr.models.length);
  for (let i = 0; i < json.asr.models.length; i++) {
    assert.equal(CORE_ASR_MODELS[i].id, json.asr.models[i].id);
    assert.equal(CORE_ASR_MODELS[i].filename, json.asr.models[i].filename);
    assert.equal(CORE_ASR_MODELS[i].sha256, json.asr.models[i].sha256);
    assert.equal(ALLOWED_ASR_ASSETS[json.asr.models[i].filename]?.upstreamUrl, json.asr.models[i].url);
    assert.equal(ALLOWED_ASR_ASSETS[json.asr.models[i].filename]?.immutable, true);
  }
  for (const lic of json.asr.licenses) {
    assert.equal(ALLOWED_ASR_ASSETS[lic.filename]?.upstreamUrl, lic.upstreamUrl);
    assert.equal(ALLOWED_ASR_ASSETS[lic.filename]?.immutable, false);
  }
});

test('buildOcrModelUrls and buildAsrModelUrls use raw license upstreamUrl fallbacks', () => {
  for (const lic of CORE_OCR_LICENSES) {
    assert.deepEqual(buildOcrModelUrls(lic.filename), [
      `${OCR_PROXY_PREFIX}${lic.filename}`,
      lic.upstreamUrl,
    ]);
  }
  for (const lic of CORE_ASR_LICENSES) {
    assert.deepEqual(buildAsrModelUrls(lic.filename), [
      `${ASR_PROXY_PREFIX}${lic.filename}`,
      lic.upstreamUrl,
    ]);
  }
  assert.deepEqual(buildOcrModelUrls('LICENCE-NDLOCR.txt', 'https://mirror.example/ocr/'), [
    'https://mirror.example/ocr/LICENCE-NDLOCR.txt',
  ]);
  assert.deepEqual(buildAsrModelUrls('LICENCE-WHISPER.txt', 'https://mirror.example/asr/'), [
    'https://mirror.example/asr/LICENCE-WHISPER.txt',
  ]);
});

test('importLocalModel matches by filename or SHA-256 and rejects mismatched bytes', async () => {
  const idb = createFakeIdb();
  const payload = new Uint8Array([10, 20, 30, 40]);
  const sha = await computeSha256Hex(payload);
  const fakeSpecs = [
    {
      id: 'fake-model',
      filename: 'expected-model.onnx',
      sha256: sha,
      approxSizeBytes: payload.byteLength,
      directUrl: 'https://example.invalid/expected-model.onnx',
      contentType: 'application/octet-stream',
    },
  ];

  // Renamed local file matches via SHA-256 and stores under canonical filename.
  const meta = await importLocalModel('ocr', fakeSpecs, 'Test', 'C:\\tmp\\renamed.onnx', payload, { api: idb });
  assert.equal(meta.file, 'expected-model.onnx');
  assert.deepEqual([...(await loadModelBytes('ocr', 'expected-model.onnx', idb))], [...payload]);

  // Corrupted file with canonical or unknown filename rejects.
  await assert.rejects(
    importLocalOcrModel('deim-s-1024x1024-261124.onnx', payload, { api: idb }),
    /SHA-256 mismatch/,
  );
  await assert.rejects(
    importLocalAsrModel('unknown.bin', payload, { api: idb }),
    /Unrecognized Whisper-tiny model file/,
  );
});
