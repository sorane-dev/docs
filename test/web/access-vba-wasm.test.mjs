// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import { existsSync } from 'node:fs';
import { readFile } from 'node:fs/promises';
import { DatabaseSync } from 'node:sqlite';
import test from 'node:test';
import {
  AccessRuntime,
  fromAccessScalar,
  normalizeAccessSql,
  toAccessScalar,
} from '../../www/access-app/access-runtime.mjs';

const WASM_JS_URL = new URL('../../www/pkg/vba/ibis_vba_web.js', import.meta.url);
const WASM_BIN_URL = new URL('../../www/pkg/vba/ibis_vba_web_bg.wasm', import.meta.url);

let cachedVbaMod = null;
async function loadVbaWasm() {
  if (cachedVbaMod) return cachedVbaMod;
  if (!existsSync(WASM_JS_URL) || !existsSync(WASM_BIN_URL)) {
    return null;
  }
  const mod = await import(WASM_JS_URL.href);
  const wasmBytes = await readFile(WASM_BIN_URL);
  await mod.default({ module_or_path: wasmBytes });
  cachedVbaMod = mod;
  return mod;
}

function makeNodeSqliteCallbacks(db) {
  const queryCb = sql => {
    try {
      const stmt = db.prepare(sql);
      const rawRows = stmt.all();
      const columns = stmt.columns().map(c => c.name);
      const rows = rawRows.map(r => columns.map(c => toAccessScalar(r[c])));
      return JSON.stringify({ columns, rows });
    } catch (err) {
      return JSON.stringify({ error: err?.message ?? String(err) });
    }
  };
  const execCb = sql => {
    try {
      const res = db.prepare(sql).run();
      return JSON.stringify({ changes: Number(res.changes ?? 0) });
    } catch (err) {
      return JSON.stringify({ error: err?.message ?? String(err) });
    }
  };
  return { queryCb, execCb };
}

function makeWasmSqliteBridge(db, vbaSession) {
  const { queryCb, execCb } = makeNodeSqliteCallbacks(db);
  function findRel(name) {
    const row = db
      .prepare("SELECT name FROM sqlite_master WHERE type IN ('table','view') AND lower(name) = lower(?)")
      .get(name.replace(/^\[|\]$/g, ''));
    return row?.name ?? null;
  }
  return {
    async queryRecords(sourceName, whereSql, params = [], limit = 200, offset = 0) {
      const rel = findRel(sourceName);
      if (!rel) return { columns: [], rows: [], total: 0 };
      const where = whereSql?.trim() ? ` WHERE ${whereSql}` : '';
      const q = `SELECT * FROM "${rel.replaceAll('"', '""')}"${where} LIMIT ${limit} OFFSET ${offset}`;
      const rows = db.prepare(q).all(...params);
      const columns = rows.length
        ? Object.keys(rows[0])
        : db.prepare(`PRAGMA table_info("${rel.replaceAll('"', '""')}")`).all().map(c => c.name);
      const total = db.prepare(`SELECT COUNT(*) AS c FROM "${rel.replaceAll('"', '""')}"${where}`).get(...params).c;
      return { columns, rows: rows.map(r => columns.map(c => r[c])), total };
    },
    async execSql(sql, params = []) {
      const clean = normalizeAccessSql(sql).trim().replace(/;\s*$/, '');
      if (!clean) return { columns: [], rows: [], changes: 0 };
      if (/^(select|with|pragma)\b/i.test(clean)) {
        const stmt = db.prepare(clean);
        const rows = stmt.all(...params);
        const columns = stmt.columns().map(c => c.name);
        return { columns, rows: rows.map(r => columns.map(c => c[c])), changes: 0 };
      }
      const res = db.prepare(clean).run(...params);
      return { columns: [], rows: [], changes: Number(res.changes ?? 0) };
    },
    async dlookup(expr, domain, criteria) {
      const rel = findRel(domain);
      if (!rel) return null;
      const where = criteria?.trim() ? ` WHERE ${normalizeAccessSql(criteria)}` : '';
      const row = db
        .prepare(`SELECT ${normalizeAccessSql(expr)} AS _v FROM "${rel.replaceAll('"', '""')}"${where} LIMIT 1`)
        .get();
      return row ? row._v : null;
    },
    async dcount(expr, domain, criteria) {
      const rel = findRel(domain);
      if (!rel) return 0;
      const where = criteria?.trim() ? ` WHERE ${normalizeAccessSql(criteria)}` : '';
      const col = !expr || expr.trim() === '*' ? '*' : normalizeAccessSql(expr);
      const row = db
        .prepare(`SELECT COUNT(${col}) AS _c FROM "${rel.replaceAll('"', '""')}"${where}`)
        .get();
      return row ? row._c : 0;
    },
    async runVba(req) {
      const outJson = vbaSession.run_macro(JSON.stringify(req), queryCb, execCb);
      return JSON.parse(outJson);
    },
  };
}

test('toAccessScalar and fromAccessScalar round-trip primitive values', () => {
  assert.deepEqual(toAccessScalar(null), { t: 'Null' });
  assert.deepEqual(toAccessScalar(undefined), { t: 'Null' });
  assert.deepEqual(toAccessScalar(true), { t: 'Bool', v: true });
  assert.deepEqual(toAccessScalar(42), { t: 'Int', v: 42 });
  assert.deepEqual(toAccessScalar(3.5), { t: 'Float', v: 3.5 });
  assert.deepEqual(toAccessScalar('漢'), { t: 'Text', v: '漢' });
  assert.equal(fromAccessScalar({ t: 'Null' }), null);
  assert.equal(fromAccessScalar({ t: 'Empty' }), null);
  assert.equal(fromAccessScalar({ t: 'Int', v: 7 }), 7);
  assert.equal(fromAccessScalar({ t: 'Text', v: 'OK' }), 'OK');
});

test('ibis-vba-web WASM registers dynamic SQLite UDFs and runs AccessRuntime end-to-end', async t => {
  const vbaMod = await loadVbaWasm();
  if (!vbaMod) {
    t.skip('www/pkg/vba/ibis_vba_web_bg.wasm is not built in this environment');
    return;
  }

  assert.equal(
    vbaMod.normalize_access_sql_wasm('SELECT Nz([漢字]) FROM [辞書] WHERE [音読み] Like "カン*"'),
    `SELECT COALESCE("漢字", '') FROM "辞書" WHERE "音読み" LIKE 'カン%'`,
  );

  const db = new DatabaseSync(':memory:');
  const session = new vbaMod.WasmAccessVbaSession();
  try {
    db.exec(`
      CREATE TABLE chars (code TEXT PRIMARY KEY, glyph TEXT, yomi TEXT);
      INSERT INTO chars VALUES ('MJ001', '漢', 'カン'), ('MJ002', '字', 'ジ'), ('MJ003', '観', 'カン');
      CREATE TABLE settings (font1 TEXT);
      INSERT INTO settings VALUES ('IPAmjMincho');
    `);

    const design = {
      forms: [
        {
          name: 'Menu',
          object_type: 'Form',
          layout: { caption: 'メニュー', record_source: null, events: {} },
          controls: [
            { name: 'YomiIn', type: 'TextBox', layout: {} },
            { name: 'Out1', type: 'TextBox', layout: {} },
            { name: 'Code1', type: 'TextBox', layout: {} },
            { name: 'DateStamp', type: 'TextBox', layout: {} },
            { name: 'BtnSearch', type: 'CommandButton', layout: { events: { OnClick: 'RunSearch' } } },
            { name: 'BtnLookup', type: 'CommandButton', layout: { events: { OnClick: '[Event Procedure]' } } },
            { name: 'BtnCopyPrev', type: 'CommandButton', layout: { events: { OnClick: '[Event Procedure]' } } },
          ],
        },
        {
          name: 'Detail',
          object_type: 'Form',
          layout: { caption: '詳細', record_source: 'chars', events: { OnLoad: '[Event Procedure]' } },
          controls: [
            { name: 'code', type: 'TextBox', layout: { control_source: 'code' } },
            { name: 'glyph', type: 'TextBox', layout: { control_source: 'glyph' } },
            { name: 'FontBox', type: 'TextBox', layout: {} },
          ],
        },
      ],
      macros: [
        {
          name: 'RunSearch',
          statements: [{ type: 'action', name: 'RunCode', arguments: { FunctionName: 'do_search()' } }],
        },
      ],
      vba_modules: [
        {
          name: 'UdfMod',
          source: `
Option Compare Database
Public Function salogate(cd As Variant) As String
  If Nz(cd) = "" Then Exit Function
  Dim cp As Long, hi As Long, lo As Long
  cp = CLng("&H" & Trim(CStr(cd))) - &H10000
  hi = (cp \\ 1024) + CLng("&HD800")
  lo = (cp Mod 1024) + CLng("&HDC00")
  salogate = Hex(hi) & Hex(lo)
End Function
Public Function LookupFont() As String
  LookupFont = Nz(DLookup("font1", "settings"))
End Function
`,
        },
        {
          name: 'SearchMod',
          source: `
Option Compare Database
Public Function do_search()
  Dim rs As ADODB.Recordset
  Dim cmd As ADODB.Command
  Set rs = New ADODB.Recordset
  Set cmd = New ADODB.Command
  Set cmd.ActiveConnection = CurrentProject.Connection
  cmd.CommandText = "SELECT code, glyph FROM chars WHERE yomi LIKE '*" & Forms![Menu]![YomiIn] & "*' ORDER BY code"
  rs.Open cmd, , adOpenStatic, adLockOptimistic
  If Not rs.EOF Then
    Forms![Menu]![Out1] = rs![glyph].Value
    Forms![Menu]![Code1] = rs![code].Value
    Forms![Menu]![DateStamp] = Format(Date, "yyyy-mm-dd")
  End If
  rs.Close
  do_search = DCount("*", "chars", "yomi = 'カン'")
End Function
Public Sub TryWriteBlocked()
  DoCmd.RunSQL "DELETE FROM chars"
End Sub
`,
        },
        {
          name: 'Form_Menu',
          source: `
Option Compare Database
Private Sub BtnLookup_Click()
  Dim g As String
  g = Nz(DLookup("glyph", "chars", "code = '" & Me!Code1 & "'"))
  If g <> "" Then
    DoCmd.OpenForm "Detail", , , "[code]='" & Me!Code1 & "'"
  End If
End Sub
Private Sub BtnCopyPrev_Click()
  Screen.PreviousControl.SetFocus
  DoCmd.DoMenuItem acFormBar, acEditMenu, 10, , acMenuVer70
End Sub
`,
        },
        {
          name: 'Form_Detail',
          source: `
Option Compare Database
Private Sub Form_Load()
  Me!glyph.FontName = Nz(DLookup("font1", "settings"))
  Me!FontBox = Me!glyph.FontName
End Sub
`,
        },
      ],
    };

    // 1. Load VBA modules into WASM and dynamically bind every discovered UDF to SQLite.
    const summary = JSON.parse(session.load_modules(JSON.stringify(design.vba_modules)));
    assert.equal(summary.module_count, 4);
    assert.deepEqual(summary.skipped_modules, []);
    const udfNames = summary.udfs.map(u => u.name);
    assert.ok(udfNames.includes('salogate'));
    assert.ok(udfNames.includes('LookupFont'));

    const { queryCb } = makeNodeSqliteCallbacks(db);
    for (const udf of summary.udfs) {
      db.function(udf.name, { varargs: true }, (...args) => {
        const outJson = session.call_udf_with_db(udf.name, JSON.stringify(args.map(toAccessScalar)), queryCb);
        return fromAccessScalar(JSON.parse(outJson));
      });
    }
    const udfRow = db.prepare(`SELECT salogate('2000B') AS surr, LookupFont() AS fnt`).get();
    assert.equal(udfRow.surr, 'D840DC0B');
    assert.equal(udfRow.fnt, 'IPAmjMincho');

    // 2. Drive AccessRuntime through the real Rust WASM VBA engine.
    const copied = [];
    const rt = new AccessRuntime({
      design,
      dbBridge: makeWasmSqliteBridge(db, session),
      uiBridge: { onCopy: text => copied.push(text) },
      vbaReadOnly: true,
    });

    const menu = await rt.openForm('Menu');
    rt.setControlValue(menu, 'YomiIn', 'カン');
    await rt.fireControlEvent('Menu', 'BtnSearch', 'OnClick');
    assert.equal(rt.lastVbaEngine, 'wasm');
    assert.equal(rt.getControlValue(menu, 'Out1'), '漢');
    assert.equal(rt.getControlValue(menu, 'Code1'), 'MJ001');
    // Verifies chrono wasmbind Date() works in wasm32 without panicking.
    assert.match(String(rt.getControlValue(menu, 'DateStamp')), /^\d{4}-\d{2}-\d{2}$/);

    // 3. Form_Menu.BtnLookup_Click -> DoCmd.OpenForm("Detail") -> Form_Detail.Form_Load (FontName)
    await rt.fireControlEvent('Menu', 'BtnLookup', 'OnClick');
    const detail = rt.getFormInstance('Detail');
    assert.ok(detail);
    assert.equal(rt.getControlValue(detail, 'glyph'), '漢');
    assert.equal(rt.getControlValue(detail, 'FontBox'), 'IPAmjMincho');
    assert.equal(detail.styles.get('glyph')?.fontName, 'IPAmjMincho');

    // 4. Focus Out1 -> click BtnCopyPrev -> Screen.PreviousControl.SetFocus + DoMenuItem Copy
    rt.activeFormName = 'Menu';
    rt.setActiveControl('Out1');
    await rt.fireControlEvent('Menu', 'BtnCopyPrev', 'OnClick');
    assert.deepEqual(copied, ['漢']);

    // 5. Verify vbaReadOnly=true rejects DoCmd.RunSQL writes inside WASM sandbox.
    await assert.rejects(
      () => rt.tryRunVbaWasm('SearchMod.TryWriteBlocked', [], menu),
      /read-only/i,
    );
  } finally {
    session.free();
    db.close();
  }
});
