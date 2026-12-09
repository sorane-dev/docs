// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
// Dedicated Web Worker reusing `@sqlite.org/sqlite-wasm` (`./access-app/generated/index.mjs`)
// for GeoPackage (`.gpkg`), SQLite (`.sqlite`/`.sqlite3`/`.db`), MDBX (`.mdbx`), and XLSX Get Data.

import {
  exportSqliteWorkbook,
  inspectGeoPackage,
  listSqliteTables,
  readSqliteTable,
  type SqliteWasmModule,
  type UnzipFn,
} from './sqlite-worker-logic.js';
import type { WorkerInboundMessage, WorkerOutboundMessage } from './worker-pool.js';

interface SqliteCallParams {
  bytes: Uint8Array;
  table?: string;
  isMdbx?: boolean;
}

interface SqliteWorkerDeps {
  sqlite: SqliteWasmModule;
  unzipSync: UnzipFn;
}

let depsPromise: Promise<SqliteWorkerDeps> | null = null;
let queue: Promise<void> = Promise.resolve();
const cancelledIds = new Set<number>();

function ensureDeps(): Promise<SqliteWorkerDeps> {
  if (!depsPromise) {
    const p: Promise<SqliteWorkerDeps> = (async () => {
      const sqliteUrl = new URL('./access-app/generated/index.mjs', import.meta.url).href;
      const fflateUrl = new URL('./access-app/generated/fflate.mjs', import.meta.url).href;
      const [sqliteMod, fflateMod] = (await Promise.all([
        import(sqliteUrl),
        import(fflateUrl),
      ])) as [
        { default: () => Promise<SqliteWasmModule> },
        { unzipSync: UnzipFn },
      ];
      const sqlite = await sqliteMod.default();
      return { sqlite, unzipSync: fflateMod.unzipSync };
    })();
    p.catch(() => {
      if (depsPromise === p) {
        depsPromise = null;
      }
    });
    depsPromise = p;
  }
  return depsPromise;
}

function send(msg: WorkerOutboundMessage): void {
  self.postMessage(msg);
}

self.onmessage = (event: MessageEvent<WorkerInboundMessage>) => {
  const msg = event.data;
  if (!msg || typeof msg !== 'object' || typeof msg.id !== 'number') return;
  if (msg.type === 'cancel') {
    cancelledIds.add(msg.id);
    return;
  }
  if (msg.type !== 'call') return;

  queue = queue.then(async () => {
    if (cancelledIds.has(msg.id)) {
      cancelledIds.delete(msg.id);
      return;
    }
    try {
      const params = msg.params as SqliteCallParams;
      if (!params || !(params.bytes instanceof Uint8Array)) {
        throw new Error('SQLite worker requires Uint8Array bytes');
      }
      const { sqlite, unzipSync } = await ensureDeps();
      let payload: unknown;
      switch (msg.method) {
        case 'listTables':
          payload = listSqliteTables(sqlite, params.bytes);
          break;
        case 'readTable':
          if (typeof params.table !== 'string') {
            throw new Error('readTable requires a table name');
          }
          payload = readSqliteTable(sqlite, params.bytes, params.table);
          break;
        case 'exportWorkbook':
          payload = exportSqliteWorkbook(sqlite, params.bytes, {
            isMdbx: Boolean(params.isMdbx),
            unzip: unzipSync,
          });
          break;
        case 'inspectGeoPackage':
          payload = inspectGeoPackage(sqlite, params.bytes);
          break;
        default:
          throw new Error(`Unknown SQLite worker method: ${msg.method}`);
      }
      cancelledIds.delete(msg.id);
      send({ id: msg.id, type: 'result', result: JSON.stringify(payload) });
    } catch (err) {
      cancelledIds.delete(msg.id);
      send({
        id: msg.id,
        type: 'error',
        error: err instanceof Error ? err.message : String(err),
      });
    }
  });
};
