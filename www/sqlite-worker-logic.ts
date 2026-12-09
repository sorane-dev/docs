// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
// Read-only SQLite, MDBX, and GeoPackage inspection logic backed by `@sqlite.org/sqlite-wasm`.

export interface SqliteStatement {
  readonly pointer: number;
  readonly columnCount: number;
  getColumnNames(): string[];
  step(): boolean;
  get(index: number): unknown;
  finalize(): void;
}

export interface SqliteOo1Db {
  readonly pointer: number;
  checkRc(rc: number): number;
  exec(sql: string): void;
  prepare(sql: string): SqliteStatement;
  selectArrays(sql: string, bind?: unknown[]): unknown[][];
  close(): void;
}

export interface SqliteWasmModule {
  oo1: {
    DB: new () => SqliteOo1Db;
  };
  capi: {
    SQLITE_DESERIALIZE_FREEONCLOSE: number;
    SQLITE_DESERIALIZE_READONLY: number;
    sqlite3_malloc(n: number): number;
    sqlite3_deserialize(
      dbPtr: number,
      schema: string,
      dataPtr: number,
      dbSize: number,
      bufSize: number,
      flags: number,
    ): number;
    sqlite3_column_type(stmtPtr: number, col: number): number;
    sqlite3_column_int64(stmtPtr: number, col: number): bigint;
  };
  wasm: {
    heap8u(): Uint8Array;
  };
}

export type UnzipFn = (
  data: Uint8Array,
  opts?: {
    filter?: (file: {
      name: string;
      size: number;
      originalSize: number;
      compression: number;
    }) => boolean;
  },
) => Record<string, Uint8Array>;

export interface SqliteQColumn {
  name: string;
  ty: 'any' | 'whole' | 'decimal' | 'text';
}

export interface SqliteTablePayload {
  columns: SqliteQColumn[];
  rows: (number | string | null)[][];
}

export interface SqliteWorkbookSheet {
  name: string;
  columns: string[];
  rows: (number | string | null)[][];
}

export interface SqliteWorkbookPayload {
  sheets: SqliteWorkbookSheet[];
}

export interface GeoPackageContentEntry {
  name: string;
  kind: string;
  identifier: string | null;
  srsId: number | null;
  authority: string | null;
  code: number | null;
  bounds: [number | null, number | null, number | null, number | null];
}

export interface GeoPackageLayerPayload {
  name: string;
  srsId: number | null;
  geometryType: string | null;
  error: boolean;
  blobs: (string | null)[];
  truncated: boolean;
}

export interface GeoPackageSnapshotPayload {
  contents: GeoPackageContentEntry[];
  contentsTruncated: boolean;
  layers: GeoPackageLayerPayload[];
}

const SQLITE_MAGIC = 'SQLite format 3\0';
const MAX_SQLITE_BYTES = 256 * 1024 * 1024;
const MAX_MDBX_BYTES = 64 * 1024 * 1024;
const MAX_TABLES = 1024;
const MAX_QUERY_ROWS = 1_048_575;
const MAX_QUERY_CELLS = 5_000_000;
const MAX_TEXT_BYTES = 128 * 1024 * 1024;
const MAX_WORKBOOK_TABLES = 32;
const MAX_WORKBOOK_ROWS = 5_000;
const MAX_SAFE_INT_BIG = 9007199254740992n; // 2^53

const SQLITE_INTEGER = 1;
const SQLITE_FLOAT = 2;
const SQLITE_TEXT = 3;
const SQLITE_BLOB = 4;
const SQLITE_NULL = 5;

const GPKG_MAX_LAYERS = 128;
const GPKG_MAX_DRAW_LAYERS = 8;
const GPKG_MAX_ROWS = 128;
const GPKG_MAX_BLOB_BYTES = 512 * 1024;

const TABLE_FILTER =
  "type = 'table' AND rootpage > 0 AND lower(substr(name,1,7)) <> 'sqlite_'";

function hasSqliteHeader(bytes: Uint8Array): boolean {
  if (bytes.byteLength < 16) return false;
  for (let i = 0; i < 16; i += 1) {
    if (bytes[i] !== SQLITE_MAGIC.charCodeAt(i)) return false;
  }
  return true;
}

export function isGeoPackageBytes(bytes: Uint8Array): boolean {
  if (!hasSqliteHeader(bytes) || bytes.byteLength < 72) return false;
  const appId = String.fromCharCode(bytes[68], bytes[69], bytes[70], bytes[71]);
  return appId === 'GPKG' || appId === 'GP10' || appId === 'GP11';
}

function sqlIdent(name: string): string {
  return `"${name.replaceAll('"', '""')}"`;
}

function bytesToBase64(bytes: Uint8Array): string {
  let binary = '';
  const chunk = 0x8000;
  for (let offset = 0; offset < bytes.byteLength; offset += chunk) {
    const slice = bytes.subarray(offset, Math.min(offset + chunk, bytes.byteLength));
    binary += String.fromCharCode(...slice);
  }
  return btoa(binary);
}

function utf16LenExceedsExcelCell(text: string): boolean {
  return text.length > 32_767;
}

function openReadOnlySqlite(sqlite: SqliteWasmModule, bytes: Uint8Array): SqliteOo1Db {
  if (!bytes || bytes.byteLength === 0) {
    throw new Error('The selected file is empty');
  }
  if (bytes.byteLength > MAX_SQLITE_BYTES) {
    throw new Error('SQLite file exceeds the 256 MiB browser limit');
  }
  if (!hasSqliteHeader(bytes)) {
    throw new Error('The selected file is not a SQLite 3 database');
  }
  const db = new sqlite.oo1.DB();
  try {
    const ptr = sqlite.capi.sqlite3_malloc(bytes.byteLength);
    if (!ptr) {
      throw new Error('Could not allocate memory for SQLite database');
    }
    sqlite.wasm.heap8u().set(bytes, ptr);
    const flags =
      sqlite.capi.SQLITE_DESERIALIZE_FREEONCLOSE |
      sqlite.capi.SQLITE_DESERIALIZE_READONLY;
    db.checkRc(
      sqlite.capi.sqlite3_deserialize(
        db.pointer,
        'main',
        ptr,
        bytes.byteLength,
        bytes.byteLength,
        flags,
      ),
    );
    db.exec('PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;');
    return db;
  } catch (err) {
    db.close();
    throw err;
  }
}

function queryTableList(db: SqliteOo1Db): string[] {
  const rows = db.selectArrays(
    `SELECT name FROM main.sqlite_schema WHERE ${TABLE_FILTER} ORDER BY name LIMIT ${MAX_TABLES + 1}`,
  );
  if (rows.length > MAX_TABLES) {
    throw new Error('SQLite database has too many tables to list');
  }
  return rows.map((row) => {
    if (typeof row[0] !== 'string') {
      throw new Error('Invalid table name in SQLite schema');
    }
    return row[0];
  });
}

export function listSqliteTables(sqlite: SqliteWasmModule, bytes: Uint8Array): string[] {
  const db = openReadOnlySqlite(sqlite, bytes);
  try {
    return queryTableList(db);
  } finally {
    db.close();
  }
}

function scanTableFromOpenDb(
  sqlite: SqliteWasmModule,
  db: SqliteOo1Db,
  table: string,
  opts: { maxRows: number; maxCells: number; stringifyBlobs: boolean },
): SqliteTablePayload {
  const exists = db.selectArrays(
    `SELECT 1 FROM main.sqlite_schema WHERE ${TABLE_FILTER} AND name = ? LIMIT 1`,
    [table],
  );
  if (exists.length === 0) {
    throw new Error(`SQLite table does not exist: ${table}`);
  }
  const stmt = db.prepare(`SELECT * FROM main.${sqlIdent(table)}`);
  try {
    const width = stmt.columnCount;
    if (width <= 0 || width > 16_384) {
      throw new Error('SQLite table has an unsupported number of columns');
    }
    const names = stmt.getColumnNames();
    const inferred: ('whole' | 'decimal' | 'text' | 'any' | null)[] = new Array(width).fill(null);
    const rows: (number | string | null)[][] = [];
    let textBudget = MAX_TEXT_BYTES;
    let height = 0;
    const utf8Encoder = new TextEncoder();

    while (stmt.step()) {
      height += 1;
      if (height > opts.maxRows || height * width > opts.maxCells) {
        if (opts.stringifyBlobs) {
          break;
        }
        throw new Error("SQLite table exceeds the query editor's table size limit");
      }
      const values: (number | string | null)[] = new Array(width);
      for (let col = 0; col < width; col += 1) {
        const colType = sqlite.capi.sqlite3_column_type(stmt.pointer, col);
        if (colType === SQLITE_NULL) {
          values[col] = null;
          continue;
        }
        let kind: 'whole' | 'decimal' | 'text' = 'text';
        if (colType === SQLITE_INTEGER) {
          const big = sqlite.capi.sqlite3_column_int64(stmt.pointer, col);
          const abs = big < 0n ? -big : big;
          if (abs >= MAX_SAFE_INT_BIG) {
            if (opts.stringifyBlobs) {
              const s = big.toString();
              values[col] = s;
              kind = 'text';
            } else {
              throw new Error(`Row ${height}, ${names[col]}: Integer exceeds spreadsheet precision`);
            }
          } else {
            values[col] = Number(big);
            kind = 'whole';
          }
        } else if (colType === SQLITE_FLOAT) {
          const num = Number(stmt.get(col));
          if (!Number.isFinite(num)) {
            throw new Error(`Row ${height}, ${names[col]}: Non-finite SQLite number`);
          }
          values[col] = num;
          kind = 'decimal';
        } else if (colType === SQLITE_TEXT) {
          const text = String(stmt.get(col) ?? '');
          if (utf16LenExceedsExcelCell(text)) {
            if (opts.stringifyBlobs) {
              values[col] = text.slice(0, 32_764) + '...';
            } else {
              throw new Error(`Row ${height}, ${names[col]}: Text exceeds the spreadsheet cell limit`);
            }
          } else {
            const byteLen = utf8Encoder.encode(text).byteLength;
            if (byteLen > textBudget) {
              throw new Error(`Row ${height}, ${names[col]}: SQLite text exceeds the import limit`);
            }
            textBudget -= byteLen;
            values[col] = text;
          }
          kind = 'text';
        } else if (colType === SQLITE_BLOB) {
          if (!opts.stringifyBlobs) {
            throw new Error(
              `Row ${height}, ${names[col]}: SQLite BLOB values cannot be loaded as spreadsheet cells`,
            );
          }
          const raw = stmt.get(col);
          const len = raw instanceof Uint8Array ? raw.byteLength : 0;
          values[col] = `(BLOB ${len} bytes)`;
          kind = 'text';
        } else {
          values[col] = null;
          continue;
        }

        const prev = inferred[col];
        if (prev === null) {
          inferred[col] = kind;
        } else if (prev === kind) {
          inferred[col] = kind;
        } else if (
          (prev === 'whole' && kind === 'decimal') ||
          (prev === 'decimal' && kind === 'whole')
        ) {
          inferred[col] = 'decimal';
        } else {
          inferred[col] = 'any';
        }
      }
      rows.push(values);
    }

    const columns: SqliteQColumn[] = names.map((name, idx) => ({
      name,
      ty: inferred[idx] ?? 'any',
    }));
    return { columns, rows };
  } finally {
    stmt.finalize();
  }
}

export function readSqliteTable(
  sqlite: SqliteWasmModule,
  bytes: Uint8Array,
  table: string,
  maxRows = MAX_QUERY_ROWS,
  maxCells = MAX_QUERY_CELLS,
): SqliteTablePayload {
  const db = openReadOnlySqlite(sqlite, bytes);
  try {
    return scanTableFromOpenDb(sqlite, db, table, {
      maxRows,
      maxCells,
      stringifyBlobs: false,
    });
  } finally {
    db.close();
  }
}

export function extractSqliteFromMdbx(bytes: Uint8Array, unzip: UnzipFn): Uint8Array {
  if (bytes.byteLength < 22 || bytes.byteLength > MAX_MDBX_BYTES) {
    throw new Error('MDBX package exceeds the 64 MiB browser limit');
  }
  let expanded = 0;
  let count = 0;
  const parts = unzip(bytes, {
    filter: ({ name, size, originalSize, compression }) => {
      count += 1;
      if (count > 512) {
        throw new Error('MDBX package contains too many entries');
      }
      if (compression === 0 && size !== originalSize) {
        throw new Error('Corrupt MDBX stored entry header');
      }
      if (
        name.includes('\\') ||
        name.split('/').some((seg) => !seg || seg === '.' || seg === '..' || seg === '__proto__')
      ) {
        throw new Error('Invalid entry path in MDBX package');
      }
      if (name !== 'db/database.sqlite' && name !== 'db/manifest.json' && name !== '[Content_Types].xml') {
        return false;
      }
      expanded += originalSize;
      if (expanded > MAX_SQLITE_BYTES) {
        throw new Error('MDBX database exceeds the 256 MiB expansion limit');
      }
      return true;
    },
  });
  const sqlitePart = parts['db/database.sqlite'];
  if (!sqlitePart) {
    throw new Error('MDBX package is missing db/database.sqlite');
  }
  return sqlitePart;
}

export function exportSqliteWorkbook(
  sqlite: SqliteWasmModule,
  bytes: Uint8Array,
  opts: { isMdbx?: boolean; unzip?: UnzipFn; maxRowsPerTable?: number } = {},
): SqliteWorkbookPayload {
  let dbBytes = bytes;
  const looksLikeZip =
    bytes.byteLength >= 4 &&
    bytes[0] === 0x50 &&
    bytes[1] === 0x4b &&
    (bytes[2] === 0x03 || bytes[2] === 0x05);
  if (opts.isMdbx || looksLikeZip) {
    if (!opts.unzip) {
      throw new Error('MDBX unzip helper is unavailable');
    }
    dbBytes = extractSqliteFromMdbx(bytes, opts.unzip);
  }
  const db = openReadOnlySqlite(sqlite, dbBytes);
  try {
    const tables = queryTableList(db).slice(0, MAX_WORKBOOK_TABLES);
    if (tables.length === 0) {
      return {
        sheets: [
          {
            name: 'Empty',
            columns: ['(no user tables)'],
            rows: [],
          },
        ],
      };
    }
    const maxRows = opts.maxRowsPerTable ?? MAX_WORKBOOK_ROWS;
    const sheets: SqliteWorkbookSheet[] = [];
    for (const table of tables) {
      const scanned = scanTableFromOpenDb(sqlite, db, table, {
        maxRows,
        maxCells: MAX_QUERY_CELLS,
        stringifyBlobs: true,
      });
      sheets.push({
        name: table,
        columns: scanned.columns.map((c) => c.name),
        rows: scanned.rows,
      });
    }
    return { sheets };
  } finally {
    db.close();
  }
}

function asFiniteNumberOrNull(value: unknown): number | null {
  if (typeof value === 'number' && Number.isFinite(value)) return value;
  if (typeof value === 'bigint') return Number(value);
  return null;
}

export function inspectGeoPackage(
  sqlite: SqliteWasmModule,
  bytes: Uint8Array,
): GeoPackageSnapshotPayload {
  if (!isGeoPackageBytes(bytes)) {
    throw new Error('GeoPackage: invalid SQLite header or application ID');
  }
  const db = openReadOnlySqlite(sqlite, bytes);
  try {
    const contentRows = db.selectArrays(
      `SELECT c.table_name, c.data_type, substr(c.identifier, 1, 160), c.srs_id,
              substr(s.organization, 1, 160), s.organization_coordsys_id,
              c.min_x, c.min_y, c.max_x, c.max_y
       FROM gpkg_contents AS c LEFT JOIN gpkg_spatial_ref_sys AS s ON s.srs_id = c.srs_id
       ORDER BY c.table_name LIMIT ${GPKG_MAX_LAYERS + 1}`,
    );
    const contentsTruncated = contentRows.length > GPKG_MAX_LAYERS;
    const contents: GeoPackageContentEntry[] = [];
    const candidateLayers: { name: string; srsId: number | null }[] = [];

    for (const row of contentRows.slice(0, GPKG_MAX_LAYERS)) {
      if (typeof row[0] !== 'string' || typeof row[1] !== 'string') {
        throw new Error('GeoPackage: invalid gpkg_contents table_name or data_type');
      }
      const name = row[0];
      const kind = row[1];
      const identifier = typeof row[2] === 'string' ? row[2] : null;
      const srsId = asFiniteNumberOrNull(row[3]);
      const authority = typeof row[4] === 'string' ? row[4] : null;
      const code = asFiniteNumberOrNull(row[5]);
      const bounds: [number | null, number | null, number | null, number | null] = [
        asFiniteNumberOrNull(row[6]),
        asFiniteNumberOrNull(row[7]),
        asFiniteNumberOrNull(row[8]),
        asFiniteNumberOrNull(row[9]),
      ];
      contents.push({
        name,
        kind,
        identifier,
        srsId: srsId !== null ? Math.trunc(srsId) : null,
        authority,
        code: code !== null ? Math.trunc(code) : null,
        bounds,
      });
      if (
        kind === 'features' &&
        candidateLayers.length < GPKG_MAX_DRAW_LAYERS &&
        name.length <= 1024
      ) {
        candidateLayers.push({
          name,
          srsId: srsId !== null ? Math.trunc(srsId) : null,
        });
      }
    }

    const layers: GeoPackageLayerPayload[] = [];
    for (const candidate of candidateLayers) {
      try {
        const metaRows = db.selectArrays(
          `SELECT substr(column_name, 1, 1025), substr(geometry_type_name, 1, 160)
           FROM gpkg_geometry_columns WHERE table_name = ? LIMIT 1`,
          [candidate.name],
        );
        if (
          metaRows.length === 0 ||
          typeof metaRows[0][0] !== 'string' ||
          typeof metaRows[0][1] !== 'string'
        ) {
          throw new Error('missing gpkg_geometry_columns row');
        }
        const geomCol = metaRows[0][0];
        const geometryType = metaRows[0][1];
        if (geomCol.length > 1024) {
          throw new Error('geometry column name exceeds the preview limit');
        }
        const colRef = `feature.${sqlIdent(geomCol)}`;
        const tblRef = sqlIdent(candidate.name);
        const featureRows = db.selectArrays(
          `SELECT CASE WHEN typeof(${colRef}) = 'blob' AND length(${colRef}) <= ${GPKG_MAX_BLOB_BYTES}
                  THEN ${colRef} END FROM main.${tblRef} AS feature
           WHERE ${colRef} IS NOT NULL LIMIT ${GPKG_MAX_ROWS + 1}`,
        );
        const truncated = featureRows.length > GPKG_MAX_ROWS;
        const blobs = featureRows.slice(0, GPKG_MAX_ROWS).map((r) => {
          const val = r[0];
          return val instanceof Uint8Array ? bytesToBase64(val) : null;
        });
        layers.push({
          name: candidate.name,
          srsId: candidate.srsId,
          geometryType,
          error: false,
          blobs,
          truncated,
        });
      } catch {
        layers.push({
          name: candidate.name,
          srsId: candidate.srsId,
          geometryType: null,
          error: true,
          blobs: [],
          truncated: false,
        });
      }
    }

    return { contents, contentsTruncated, layers };
  } finally {
    db.close();
  }
}
