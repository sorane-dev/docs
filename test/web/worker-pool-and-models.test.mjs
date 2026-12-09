// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import test from 'node:test';
import { WorkerPoolClient } from '../../www/worker-pool.js';
import {
  buildOcrModelUrls,
  checkStorageQuota,
  clearModels,
  computeSha256Hex,
  downloadAndStoreModel,
  listInstalledModels,
  loadModelBytes,
  storeVerifiedModelBytes,
} from '../../www/model-store.js';

function createCompoundKeyIdb() {
  const stores = new Map();
  const keyPaths = new Map();

  const keyString = (storeName, keyOrVal, isVal) => {
    const kp = keyPaths.get(storeName);
    if (Array.isArray(kp)) {
      const arr = isVal ? kp.map((f) => keyOrVal[f]) : keyOrVal;
      return JSON.stringify(arr);
    }
    return JSON.stringify(isVal ? keyOrVal[kp] : keyOrVal);
  };

  const db = {
    objectStoreNames: {
      contains: (name) => stores.has(name),
    },
    createObjectStore: (name, opts) => {
      stores.set(name, new Map());
      keyPaths.set(name, opts?.keyPath ?? 'id');
      return {};
    },
    transaction: (names) => {
      let completed = false;
      const tx = {
        oncomplete: null,
        onerror: null,
        objectStore: (name) => {
          const map = stores.get(name) ?? new Map();
          const scheduleComplete = () => {
            if (completed) return;
            completed = true;
            queueMicrotask(() => tx.oncomplete && tx.oncomplete());
          };
          return {
            put: (val) => {
              map.set(keyString(name, val, true), structuredClone(val));
              scheduleComplete();
              return {};
            },
            delete: (key) => {
              map.delete(keyString(name, key, false));
              scheduleComplete();
              return {};
            },
            get: (key) => {
              const req = { result: map.get(keyString(name, key, false)), onsuccess: null, onerror: null };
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
      void names;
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

test('WorkerPoolClient multiplexes RPC calls, forwards progress, aborts, and auto-terminates on idle TTL', async () => {
  let spawnCount = 0;
  let terminateCount = 0;
  let lastWorker = null;

  const pool = new WorkerPoolClient({
    idleTtlMs: 30,
    createWorker: () => {
      spawnCount++;
      const worker = {
        onmessage: null,
        onerror: null,
        postMessage(msg) {
          if (msg.type === 'call' && msg.method === 'echo') {
            queueMicrotask(() => {
              worker.onmessage?.({ data: { id: msg.id, type: 'progress', progress: 50 } });
              worker.onmessage?.({ data: { id: msg.id, type: 'result', result: msg.params.value * 2 } });
            });
          }
          // 'hang' method intentionally never responds to test AbortSignal termination.
        },
        terminate() {
          terminateCount++;
        },
      };
      lastWorker = worker;
      return worker;
    },
  });

  const seenProgress = [];
  const res = await pool.call('echo', { value: 21 }, { onProgress: (p) => seenProgress.push(p) });
  assert.equal(res, 42);
  assert.deepEqual(seenProgress, [50]);
  assert.equal(spawnCount, 1);
  assert.equal(pool.isRunning, true);

  // Wait for idle TTL auto-termination.
  await new Promise((r) => setTimeout(r, 60));
  assert.equal(pool.isRunning, false);
  assert.equal(terminateCount, 1);

  // Next call spawns a fresh worker; aborting terminates it immediately.
  const ac = new AbortController();
  const pendingPromise = pool.call('hang', {}, { signal: ac.signal });
  assert.equal(spawnCount, 2);
  assert.ok(lastWorker);
  ac.abort();
  await assert.rejects(pendingPromise, /cancelled/i);
  assert.equal(pool.isRunning, false);
  assert.equal(terminateCount, 2);
});

test('model-store chunks bytes, verifies SHA-256, checks quota, falls back across URLs, and clears namespaces', async () => {
  const idb = createCompoundKeyIdb();
  const sample = new Uint8Array(25);
  for (let i = 0; i < sample.length; i++) sample[i] = i + 1;
  const sha = await computeSha256Hex(sample);

  await assert.rejects(
    storeVerifiedModelBytes('ocr', 'bad.onnx', sample, '0'.repeat(64), { api: idb, chunkBytes: 8 }),
    /SHA-256 mismatch/,
  );

  await storeVerifiedModelBytes('ocr', 'sample.onnx', sample, sha, { api: idb, chunkBytes: 8 });
  const installed = await listInstalledModels('ocr', idb);
  assert.equal(installed.length, 1);
  assert.equal(installed[0].chunks, 4);
  assert.equal(installed[0].size, 25);

  const reassembled = await loadModelBytes('ocr', 'sample.onnx', idb);
  assert.deepEqual([...reassembled], [...sample]);

  // Quota check rejects when available < required.
  await assert.rejects(
    checkStorageQuota(200 * 1024 * 1024, {
      estimate: async () => ({ usage: 950 * 1024 * 1024, quota: 1000 * 1024 * 1024 }),
    }),
    /Insufficient browser storage quota/,
  );

  // Streaming download falls back from 404 proxy URL to direct URL and reports progress.
  const progressEvents = [];
  const urls = buildOcrModelUrls('streamed.onnx');
  assert.equal(urls[0], '/api/ocr-models/streamed.onnx');
  const meta = await downloadAndStoreModel({
    namespace: 'ocr',
    file: 'streamed.onnx',
    urls,
    expectedSha256: sha,
    api: idb,
    chunkBytes: 10,
    onProgress: (rec) => progressEvents.push(rec),
    fetchSource: async (url) => {
      if (String(url).startsWith('/api/')) {
        return new Response(null, { status: 404 });
      }
      const stream = new ReadableStream({
        start(controller) {
          controller.enqueue(sample.slice(0, 12));
          controller.enqueue(sample.slice(12));
          controller.close();
        },
      });
      return new Response(stream, {
        status: 200,
        headers: { 'Content-Length': String(sample.byteLength) },
      });
    },
  });
  assert.equal(meta.size, 25);
  assert.deepEqual(progressEvents, [12, 25]);
  assert.deepEqual([...(await loadModelBytes('ocr', 'streamed.onnx', idb))], [...sample]);

  await clearModels('ocr', idb);
  assert.equal((await listInstalledModels('ocr', idb)).length, 0);
  assert.equal(await loadModelBytes('ocr', 'streamed.onnx', idb), null);
});
