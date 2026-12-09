// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import test from 'node:test';
import {
  AUTORECOVER_MAX_ENTRIES,
  deleteAutoRecoverSnapshot,
  getAutoRecoverSnapshot,
  listAutoRecoverSnapshots,
  putAutoRecoverSnapshot,
  renameAutoRecoverSnapshot,
} from '../../www/autorecover.js';

function createMockIdb() {
  const stores = new Map();
  const db = {
    objectStoreNames: {
      contains: (name) => stores.has(name),
    },
    createObjectStore: (name) => {
      const map = new Map();
      stores.set(name, map);
      return {};
    },
    transaction: (name) => {
      const map = stores.get(name) ?? new Map();
      const tx = {
        oncomplete: null,
        onerror: null,
        objectStore: () => ({
          put: (val) => {
            map.set(val.name, structuredClone(val));
            queueMicrotask(() => tx.oncomplete && tx.oncomplete());
            return {};
          },
          delete: (key) => {
            map.delete(key);
            queueMicrotask(() => tx.oncomplete && tx.oncomplete());
            return {};
          },
          get: (key) => {
            const req = { result: map.get(key), onsuccess: null, onerror: null };
            queueMicrotask(() => req.onsuccess && req.onsuccess());
            return req;
          },
          getAll: () => {
            const req = { result: [...map.values()], onsuccess: null, onerror: null };
            queueMicrotask(() => req.onsuccess && req.onsuccess());
            return req;
          },
        }),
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

test('autorecover IndexedDB stores cloned bytes, renames unsaved drafts, and enforces capacity limit', async () => {
  const idb = createMockIdb();
  const raw = new Uint8Array([0x50, 0x4b, 0x03, 0x04, 0xaa]);
  await putAutoRecoverSnapshot('report_autorecover_1.docx', raw, 1_700_000_000_000, idb);

  // Mutating caller buffer after put must not mutate stored snapshot.
  raw[4] = 0x00;
  const loaded = await getAutoRecoverSnapshot('report_autorecover_1.docx', idb);
  assert.deepEqual([...loaded], [0x50, 0x4b, 0x03, 0x04, 0xaa]);

  const listed = await listAutoRecoverSnapshots(idb);
  assert.equal(listed.length, 1);
  assert.equal(listed[0].name, 'report_autorecover_1.docx');
  assert.equal(listed[0].sizeBytes, 5);

  const renamed = await renameAutoRecoverSnapshot(
    'report_autorecover_1.docx',
    'Unsaved_report_1700000001000.docx',
    1_700_000_001_000,
    idb,
  );
  assert.equal(renamed, true);
  assert.equal(await getAutoRecoverSnapshot('report_autorecover_1.docx', idb), null);
  assert.deepEqual(
    [...(await getAutoRecoverSnapshot('Unsaved_report_1700000001000.docx', idb))],
    [0x50, 0x4b, 0x03, 0x04, 0xaa],
  );

  for (let i = 0; i < AUTORECOVER_MAX_ENTRIES + 4; i++) {
    await putAutoRecoverSnapshot(`sheet_${i}.xlsx`, new Uint8Array([i]), 1_800_000_000_000 + i, idb);
  }
  const capped = await listAutoRecoverSnapshots(idb);
  assert.equal(capped.length, AUTORECOVER_MAX_ENTRIES);
  assert.equal(capped[0].name, `sheet_${AUTORECOVER_MAX_ENTRIES + 3}.xlsx`);

  await deleteAutoRecoverSnapshot(capped[0].name, idb);
  assert.equal((await listAutoRecoverSnapshots(idb)).length, AUTORECOVER_MAX_ENTRIES - 1);
});
