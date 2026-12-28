// SPDX-License-Identifier: AGPL-3.0-only
import sqlite3InitModule from './generated/index.mjs';
import { unzipSync, zipSync } from './generated/fflate.mjs';
import { fromAccessScalar, normalizeAccessSql, toAccessScalar } from './access-runtime.mjs';

const SQLITE_PART = 'db/database.sqlite';
const PACKAGE_LIMIT = 64 * 1024 * 1024;
const EXPANDED_LIMIT = 160 * 1024 * 1024;
const DESIGN_LIMIT = 8 * 1024 * 1024;
let sqlite, capi, wasm, storage;
let vbaMod = null;

async function initVbaWasm() {
  for (const relPath of ['../pkg/vba/ibis_vba_web.js', './generated/vba/ibis_vba_web.js']) {
    try {
      const mod = await import(new URL(relPath, import.meta.url).href);
      await mod.default();
      vbaMod = mod;
      return;
    } catch {
      // Try next path or fall back to JS interpreter when WASM is not built.
    }
  }
  vbaMod = null;
}

const ready = Promise.all([
  sqlite3InitModule(),
  new Promise((resolve, reject) => {
    const request = indexedDB.open('sorane-mdbx', 1);
    request.onupgradeneeded = () => request.result.createObjectStore('copies');
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  }),
  initVbaWasm(),
]).then(([module, database]) => {
  sqlite = module;
  ({ capi, wasm } = module);
  storage = database;
});
ready.catch(() => {});
let current;

function snapshot(key, next, expected) {
  return new Promise((resolve, reject) => {
    const tx = storage.transaction('copies', next ? 'readwrite' : 'readonly');
    const copies = tx.objectStore('copies');
    const request = copies.get(key);
    let conflict = false;
    request.onsuccess = () => {
      if (!next) return;
      if ((request.result?.revision ?? 0) !== expected) {
        conflict = true;
        tx.abort();
      } else {
        copies.put(next, key);
      }
    };
    tx.oncomplete = () => resolve(request.result);
    tx.onabort = () => reject(conflict ? new Error('別のタブで変更されました。再読み込みしてください。') : tx.error);
  });
}

function makeSyncQueryBridge(db) {
  return sql => {
    try {
      const columnNames = [];
      const rows = db.exec({
        sql,
        rowMode: 'array',
        columnNames,
        returnValue: 'resultRows',
      }) ?? [];
      return JSON.stringify({
        columns: columnNames,
        rows: rows.map(row => row.map(toAccessScalar)),
      });
    } catch (err) {
      return JSON.stringify({ error: err?.message ?? String(err) });
    }
  };
}

function makeSyncExecBridge(db) {
  return sql => {
    try {
      db.exec('BEGIN');
      try {
        db.exec({ sql });
        const changes = db.changes();
        db.exec('COMMIT');
        return JSON.stringify({ changes });
      } catch (inner) {
        try { db.exec('ROLLBACK'); } catch { /* ignore */ }
        throw inner;
      }
    } catch (err) {
      return JSON.stringify({ error: err?.message ?? String(err) });
    }
  };
}

function registerBuiltinUdfs(db) {
  try {
    db.createFunction({
      name: 'Nz',
      arity: -1,
      xFunc: (_ctx, ...args) => {
        const val = args[0];
        const fallback = args.length > 1 ? args[1] : '';
        return val === null || val === undefined ? fallback : val;
      },
    });
  } catch {
    // UDF registration is best-effort
  }
}

function initVbaSessionForDb(db, design) {
  if (!vbaMod || !Array.isArray(design?.vba_modules) || !design.vba_modules.length) {
    return { vbaSession: null, vbaUdfs: [] };
  }
  const vbaSession = new vbaMod.WasmAccessVbaSession();
  try {
    const summary = JSON.parse(vbaSession.load_modules(JSON.stringify(design.vba_modules)));
    const udfs = Array.isArray(summary?.udfs) ? summary.udfs : [];
    const syncQuery = makeSyncQueryBridge(db);
    for (const udf of udfs) {
      if (!udf?.name) continue;
      try {
        db.createFunction({
          name: udf.name,
          arity: -1,
          xFunc: (_ctx, ...args) => {
            const argJson = JSON.stringify(args.map(toAccessScalar));
            const outJson = vbaSession.call_udf_with_db(udf.name, argJson, syncQuery);
            return fromAccessScalar(JSON.parse(outJson));
          },
        });
      } catch {
        // Ignore individual UDF registration conflicts
      }
    }
    return { vbaSession, vbaUdfs: udfs.map(u => u.name) };
  } catch {
    vbaSession.free?.();
    return { vbaSession: null, vbaUdfs: [] };
  }
}

function openDatabase(bytes) {
  if (!bytes?.length || bytes.length > EXPANDED_LIMIT) throw new Error('SQLiteのサイズが対応範囲外です。');
  const db = new sqlite.oo1.DB();
  try {
    const pointer = capi.sqlite3_malloc(bytes.length);
    if (!pointer) throw new Error('SQLite用メモリーを確保できませんでした。');
    wasm.heap8u().set(bytes, pointer);
    const flags = capi.SQLITE_DESERIALIZE_FREEONCLOSE | capi.SQLITE_DESERIALIZE_RESIZEABLE;
    db.checkRc(capi.sqlite3_deserialize(db.pointer, 'main', pointer, bytes.length, bytes.length, flags));
    db.exec('PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA journal_mode=MEMORY;');
    registerBuiltinUdfs(db);
    return db;
  } catch (error) {
    db.close();
    throw error;
  }
}

function jsonPart(parts, name, optional = false) {
  if (!Object.hasOwn(parts, name) && optional) return null;
  const bytes = parts[name];
  if (!bytes || bytes.length > DESIGN_LIMIT) throw new Error('パッケージの設計情報が対応範囲外です。');
  return JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes));
}

function packageParts(bytes) {
  if (bytes.byteLength < 22 || bytes.byteLength > PACKAGE_LIMIT) throw new Error('パッケージのサイズが対応範囲外です（上限64 MiB）。');
  let expanded = 0;
  const names = new Set();
  const parts = unzipSync(new Uint8Array(bytes), { filter: ({ name, originalSize, size, compression }) => {
    expanded += originalSize;
    if (names.size >= 512 || expanded > EXPANDED_LIMIT || names.has(name) ||
      (compression === 0 && size !== originalSize) ||
      name.split('/').some(part => !part || part === '.' || part === '..' || part === '__proto__') ||
      name.includes('\\')) throw new Error('パッケージの構造が対応範囲外です。');
    names.add(name);
    return true;
  } });
  const manifest = jsonPart(parts, 'db/manifest.json');
  if (manifest?.format !== 'mdbx' || manifest.version !== 1 || !Object.hasOwn(parts, '[Content_Types].xml') ||
      !Object.hasOwn(parts, SQLITE_PART)) throw new Error('soraneDocsのMDBX v1を選んでください。');
  return { parts, manifest, design: jsonPart(parts, 'access/design.json', true) };
}

const ident = name => '"' + String(name).replaceAll('"', '""') + '"';
const looseIdentifier = name => typeof name === 'string' ? name.replace(/^\[([^\]]+)\]$/, '$1').toLowerCase() : '';

function inspect(db, design) {
  const tables = db.selectObjects("SELECT name, wr FROM pragma_table_list WHERE schema = 'main' AND type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY name LIMIT 65");
  if (!tables.length || tables.length > 64) throw new Error('テーブル数が対応範囲外です。');
  for (const table of tables) {
    table.columns = db.selectObjects('SELECT * FROM pragma_table_xinfo(?) ORDER BY cid', [table.name]);
    const primary = table.columns.filter(column => column.pk);
    table.key = primary.length === 1 ? primary[0].name : null;
    const binding = Array.isArray(design?.forms) && design.forms.find(form =>
      form?.object_type === 'Form' && looseIdentifier(form.layout?.record_source) === looseIdentifier(table.name) &&
      Array.isArray(form.controls));
    const controls = binding ? binding.controls.filter(control =>
      ['textbox', 'combobox', 'checkbox'].includes(String(control?.type).toLowerCase()) && control.layout?.visible !== false) : [];
    table.caption = typeof binding?.layout?.caption === 'string' ? binding.layout.caption : table.name;
    table.fields = table.columns.filter(column => !column.hidden && !/blob/i.test(column.type) &&
      !(primary.length === 1 && column.pk && !table.wr && /^integer$/i.test(column.type)))
      .map(column => ({ ...column, label: column.name }));
    const order = new Map(controls.map((control, index) => [looseIdentifier(control.layout?.control_source), { control, index }]));
    for (const field of table.fields) {
      const bound = order.get(looseIdentifier(field.name))?.control;
      if (typeof bound?.layout?.caption === 'string' && bound.layout.caption) field.label = bound.layout.caption;
    }
    table.fields.sort((a, b) => (order.get(looseIdentifier(a.name))?.index ?? Infinity) - (order.get(looseIdentifier(b.name))?.index ?? Infinity));
    table.foreign = db.selectObjects('SELECT * FROM pragma_foreign_key_list(?)', [table.name]);
    table.beforeUpdate = binding?.web_events?.before_update ?? [];
  }
  return tables;
}

// Package actions are data. Each supported action is dispatched explicitly.
function beforeUpdate(table, values) {
  const actions = table.beforeUpdate;
  if (!Array.isArray(actions) || actions.length > 32) throw new Error('保存前イベントの定義が不正です。');
  for (const action of actions) {
    if (action?.action !== 'require_integer_range' ||
        !table.fields.some(field => field.name === action.field) ||
        !Number.isSafeInteger(action.min) || !Number.isSafeInteger(action.max) || action.min > action.max) {
      throw new Error('未対応の保存前イベントがあるため保存できません。');
    }
    const raw = Object.hasOwn(values, action.field) ? values[action.field] : null;
    const number = typeof raw === 'string' && /^[+-]?\d+$/.test(raw.trim()) ? Number(raw) : NaN;
    if (!Number.isSafeInteger(number) || number < action.min || number > action.max) {
      throw new Error(typeof action.message === 'string' && action.message
        ? action.message : `${action.field} には ${action.min}〜${action.max} の整数を入力してください。`);
    }
  }
}

function findRelationName(db, name) {
  const rows = db.selectObjects("SELECT name FROM sqlite_master WHERE type IN ('table','view')");
  const target = looseIdentifier(name);
  const hit = rows.find(r => looseIdentifier(r.name) === target);
  return hit ? hit.name : null;
}

function execSqlInternal(db, rawSql, params = []) {
  const sql = normalizeAccessSql(rawSql).trim().replace(/;\s*$/, '');
  if (!sql) return { columns: [], rows: [], changes: 0 };
  const isQuery = /^(select|with|pragma|explain)\b/i.test(sql);
  if (isQuery) {
    const columnNames = [];
    const rows = db.exec({
      sql,
      bind: params,
      rowMode: 'array',
      columnNames,
      returnValue: 'resultRows',
    });
    return { columns: columnNames, rows: rows ?? [], changes: 0 };
  }
  db.exec('BEGIN');
  try {
    db.exec({ sql, bind: params });
    const changes = db.changes();
    db.exec('COMMIT');
    return { columns: [], rows: [], changes };
  } catch (err) {
    try { db.exec('ROLLBACK'); } catch { /* ignore */ }
    throw err;
  }
}

async function persistSnapshot(key, edited, revision) {
  try {
    await snapshot(key, { revision: revision + 1, bytes: edited }, revision);
    return { saved: true, warning: null };
  } catch (err) {
    if (err?.name === 'QuotaExceededError') {
      return { saved: false, warning: 'ブラウザーの保存容量上限を超えたためメモリ上で保持しています。「MDBXを保存」で書き出してください。' };
    }
    throw err;
  }
}

async function handle({ op, bytes, table: tableName, search, offset, filter, values, rowKey, sql, params, sourceName, whereSql, limit, expr, domain, criteria, mediaName, req }) {
  if (op === 'open') {
    const key = Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes)), byte => byte.toString(16).padStart(2, '0')).join('');
    const { parts, manifest, design } = packageParts(bytes);
    const saved = await snapshot(key);
    const db = openDatabase(saved?.bytes ?? parts[SQLITE_PART]);
    let vbaSession = null;
    try {
      const init = initVbaSessionForDb(db, design);
      vbaSession = init.vbaSession;
      const vbaUdfs = init.vbaUdfs;
      const tables = inspect(db, design);
      const mediaFiles = Object.keys(parts).filter(n => n.startsWith('media/') && !n.endsWith('manifest.json'));
      current?.vbaSession?.free?.();
      current?.db.close();
      current = { key, db, parts, tables, design, manifest, revision: saved?.revision ?? 0, vbaSession, vbaUdfs };
      return {
        title: typeof manifest.title === 'string' ? manifest.title : null,
        startupForm: typeof manifest.startup_form === 'string' && manifest.startup_form ? manifest.startup_form : null,
        tables,
        design,
        mediaFiles,
        vbaEngine: vbaSession ? 'wasm' : 'js',
        vbaUdfs,
      };
    } catch (error) {
      vbaSession?.free?.();
      db.close();
      throw error;
    }
  }
  if (!current) throw new Error('先にMDBXを開いてください。');
  const { db, key, tables, parts, revision } = current;
  if (op === 'runVba') {
    if (!current.vbaSession) return { fallback: true };
    const outJson = current.vbaSession.run_macro(
      JSON.stringify(req ?? {}),
      makeSyncQueryBridge(db),
      makeSyncExecBridge(db),
    );
    return JSON.parse(outJson);
  }
  if (op === 'export') return zipSync({ ...parts, [SQLITE_PART]: capi.sqlite3_js_db_export(db) });
  if (op === 'getMedia') {
    if (!mediaName || !Object.hasOwn(parts, mediaName)) return null;
    return { name: mediaName, bytes: parts[mediaName] };
  }
  if (op === 'execSql') {
    return execSqlInternal(db, sql, params ?? []);
  }
  if (op === 'querySource') {
    const rel = findRelationName(db, sourceName);
    if (!rel) return { columns: [], rows: [], total: 0 };
    const whereClause = whereSql && whereSql.trim() ? ` WHERE ${whereSql}` : '';
    const lim = Math.max(1, Math.min(Number(limit) || 200, 1000));
    const off = Math.max(0, Number(offset) || 0);
    const q = `SELECT * FROM ${ident(rel)}${whereClause} LIMIT ${lim} OFFSET ${off}`;
    const res = execSqlInternal(db, q, params ?? []);
    const cntRes = execSqlInternal(db, `SELECT COUNT(*) FROM ${ident(rel)}${whereClause}`, params ?? []);
    return { columns: res.columns, rows: res.rows, total: cntRes.rows?.[0]?.[0] ?? res.rows.length };
  }
  if (op === 'dlookup') {
    const rel = findRelationName(db, domain);
    if (!rel) return null;
    const colExpr = normalizeAccessSql(expr || '*');
    const whereClause = criteria && criteria.trim() ? ` WHERE ${normalizeAccessSql(criteria)}` : '';
    const res = execSqlInternal(db, `SELECT ${colExpr} FROM ${ident(rel)}${whereClause} LIMIT 1`, []);
    return res.rows?.[0]?.[0] ?? null;
  }
  if (op === 'dcount') {
    const rel = findRelationName(db, domain);
    if (!rel) return 0;
    const colExpr = !expr || expr.trim() === '*' ? '*' : normalizeAccessSql(expr);
    const whereClause = criteria && criteria.trim() ? ` WHERE ${normalizeAccessSql(criteria)}` : '';
    const res = execSqlInternal(db, `SELECT COUNT(${colExpr}) FROM ${ident(rel)}${whereClause}`, []);
    return res.rows?.[0]?.[0] ?? 0;
  }

  const table = tables.find(entry => entry.name === tableName);
  if (!table) throw new Error('テーブルが見つかりません。');
  const target = ident(table.name);
  if (op === 'list') {
    const visible = table.columns.filter(column => !column.hidden);
    const columns = visible.map(column => ident(column.name));
    const terms = [];
    const paramsList = [];
    if (filter) {
      if (!table.foreign.some(link => link.from === filter.column) || filter.value == null) {
        throw new Error('関連レコードを絞り込めません。');
      }
      terms.push(`${ident(filter.column)} = ?`);
      paramsList.push(filter.value);
    }
    if (search && columns.length) {
      terms.push('(' + columns.map(column => `instr(CAST(${column} AS TEXT), ?) > 0`).join(' OR ') + ')');
      paramsList.push(...columns.map(() => search));
    }
    const where = terms.length ? ' WHERE ' + terms.join(' AND ') : '';
    const rows = db.selectArrays(`SELECT ${columns.join(',')} FROM ${target}${where} ORDER BY ${table.key ? ident(table.key) : '1'} LIMIT 51 OFFSET ?`, [...paramsList, offset])
      .map(values => Object.fromEntries(visible.map((column, index) => [column.name, values[index]])));
    const choices = {};
    for (const field of table.fields) {
      const link = table.foreign.find(relation => relation.from === field.name && table.foreign.filter(other => other.id === relation.id).length === 1);
      const parent = link && tables.find(candidate => looseIdentifier(candidate.name) === looseIdentifier(link.table));
      const parentKey = parent?.columns.find(column => looseIdentifier(column.name) === looseIdentifier(link.to ?? parent.key));
      if (!parentKey) continue;
      const label = parent.columns.find(column => !column.hidden && /text|char|clob/i.test(column.type)) ?? parentKey;
      const options = db.selectObjects(`SELECT ${ident(parentKey.name)} AS value, ${ident(label.name)} AS label FROM ${ident(parent.name)} ORDER BY 2 LIMIT 501`);
      if (options.length <= 500) Object.defineProperty(choices, field.name, { value: options, enumerable: true });
    }
    return { rows: rows.slice(0, 50), more: rows.length > 50, choices };
  }
  if (op !== 'save') throw new Error('未対応の操作です。');
  const edit = rowKey !== undefined;
  const fields = table.fields.filter(field => Object.hasOwn(values, field.name) && (!edit || !field.pk));
  if (!fields.length || (edit && !table.key)) throw new Error('この行には保存できません。');
  beforeUpdate(table, values);
  const previous = capi.sqlite3_js_db_export(db);
  const saveParams = fields.map(field => values[field.name]);
  db.exec('BEGIN');
  try {
    if (edit) {
      db.exec({ sql: `UPDATE ${target} SET ${fields.map(field => ident(field.name) + '=?').join(',')} WHERE ${ident(table.key)}=?`,
        bind: [...saveParams, rowKey] });
      if (db.changes() !== 1) throw new Error('更新する行が見つかりません。');
    } else {
      db.exec({ sql: `INSERT INTO ${target} (${fields.map(field => ident(field.name)).join(',')}) VALUES (${fields.map(() => '?').join(',')})`, bind: saveParams });
    }
    db.exec('COMMIT');
    const edited = capi.sqlite3_js_db_export(db);
    if (edited.length + Object.entries(parts).reduce((sum, [name, data]) => sum + (name === SQLITE_PART ? 0 : data.length), 0) > EXPANDED_LIMIT) {
      throw new Error('編集後のパッケージが上限（160 MiB）を超えます。');
    }
    const persisted = await persistSnapshot(key, edited, revision);
    if (persisted.saved) current.revision++;
    return persisted;
  } catch (error) {
    db.close();
    current.db = openDatabase(previous);
    current.vbaSession?.free?.();
    const { vbaSession, vbaUdfs } = initVbaSessionForDb(current.db, current.design);
    current.vbaSession = vbaSession;
    current.vbaUdfs = vbaUdfs;
    throw error;
  }
}

let queue = Promise.resolve();
self.onmessage = ({ data }) => {
  queue = queue.then(async () => {
    try {
      await ready;
      self.postMessage({ id: data.id, value: await handle(data) });
    }
    catch (error) { self.postMessage({ id: data.id, error: error.message }); }
  });
};
