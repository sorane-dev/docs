// SPDX-License-Identifier: AGPL-3.0-only
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import sqlite3InitModule from '@sqlite.org/sqlite-wasm';
import { strToU8, unzipSync, zipSync } from 'fflate';
import {
  exportSqliteWorkbook,
  inspectGeoPackage,
  isGeoPackageBytes,
  listSqliteTables,
  readSqliteTable,
} from '../../www/sqlite-worker-logic.js';

function makeTempSqliteBytes(setupSql) {
  const dir = mkdtempSync(join(tmpdir(), 'sorane-sqlite-worker-test-'));
  try {
    const file = join(dir, 'sample.sqlite');
    const db = new DatabaseSync(file);
    try {
      db.exec(setupSql);
    } finally {
      db.close();
    }
    return new Uint8Array(readFileSync(file));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test('sqlite-worker-logic lists tables, infers QTypes, guards precision/BLOBs, and exports SQLite/MDBX workbooks', async () => {
  const sqlite = await sqlite3InitModule();
  const dbBytes = makeTempSqliteBytes(`
    CREATE TABLE "sales ""2026""" (id INTEGER PRIMARY KEY, amount REAL, label TEXT);
    INSERT INTO "sales ""2026""" VALUES (1, 12.5, 'Alpha'), (2, NULL, 'Beta');
    CREATE TABLE raw_blobs (id INTEGER PRIMARY KEY, payload BLOB, big INT);
    INSERT INTO raw_blobs VALUES (1, X'CAFEBABE', 9007199254740993);
  `);

  const tables = listSqliteTables(sqlite, dbBytes);
  assert.deepEqual(tables, ['raw_blobs', 'sales "2026"']);

  const sales = readSqliteTable(sqlite, dbBytes, 'sales "2026"');
  assert.deepEqual(sales.columns, [
    { name: 'id', ty: 'whole' },
    { name: 'amount', ty: 'decimal' },
    { name: 'label', ty: 'text' },
  ]);
  assert.deepEqual(sales.rows, [
    [1, 12.5, 'Alpha'],
    [2, null, 'Beta'],
  ]);

  // Query editor readTable strictly rejects BLOB columns (matching desktop sqlite_source.rs).
  assert.throws(() => readSqliteTable(sqlite, dbBytes, 'raw_blobs'), /BLOB/);

  // Direct workbook preview gracefully formats BLOBs and >2^53 integers as text cells, including inside MDBX containers.
  const mdbxBytes = zipSync({
    '[Content_Types].xml': strToU8('<Types/>'),
    'db/manifest.json': strToU8(JSON.stringify({ format: 'mdbx', version: 1 })),
    'db/database.sqlite': dbBytes,
  });
  const wb = exportSqliteWorkbook(sqlite, mdbxBytes, { isMdbx: true, unzip: unzipSync });
  assert.equal(wb.sheets.length, 2);
  assert.equal(wb.sheets[0].name, 'raw_blobs');
  assert.deepEqual(wb.sheets[0].rows[0], [1, '(BLOB 4 bytes)', '9007199254740993']);
  assert.equal(wb.sheets[1].name, 'sales "2026"');
});

test('sqlite-worker-logic inspects preview.gpkg with untrusted schema and extracts WKB blobs', async () => {
  const sqlite = await sqlite3InitModule();
  const gpkgBytes = new Uint8Array(
    readFileSync(new URL('../../crates/ibis-formats/tests/data/preview.gpkg', import.meta.url)),
  );
  assert.equal(isGeoPackageBytes(gpkgBytes), true);
  const snapshot = inspectGeoPackage(sqlite, gpkgBytes);
  assert.equal(snapshot.contentsTruncated, false);
  assert.deepEqual(
    snapshot.contents.map((c) => [c.name, c.kind, c.authority, c.code]),
    [
      ['a "roads"', 'features', 'EPSG', 4326],
      ['notes', 'attributes', null, null],
      ['water', 'features', 'EPSG', 6668],
    ],
  );
  assert.equal(snapshot.layers.length, 2);
  assert.equal(snapshot.layers[0].name, 'a "roads"');
  assert.equal(snapshot.layers[0].geometryType, 'LINESTRING');
  assert.equal(snapshot.layers[0].error, false);
  assert.ok(snapshot.layers[0].blobs.some((b) => typeof b === 'string' && b.length > 0));
});
