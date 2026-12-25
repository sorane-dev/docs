// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import { DatabaseSync } from 'node:sqlite';
import test from 'node:test';
import {
  AccessRuntime,
  bgrToCssColor,
  evaluateAccessLike,
  normalizeAccessSql,
  repairCp932FormName,
} from '../../www/access-app/access-runtime.mjs';

function makeSqliteBridge(db) {
  function findRel(name) {
    const row = db.prepare("SELECT name FROM sqlite_master WHERE type IN ('table','view') AND lower(name) = lower(?)").get(name.replace(/^\[|\]$/g, ''));
    return row?.name ?? null;
  }
  return {
    async queryRecords(sourceName, whereSql, params = [], limit = 200, offset = 0) {
      const rel = findRel(sourceName);
      if (!rel) return { columns: [], rows: [], total: 0 };
      const where = whereSql?.trim() ? ` WHERE ${whereSql}` : '';
      const q = `SELECT * FROM "${rel.replaceAll('"', '""')}"${where} LIMIT ${limit} OFFSET ${offset}`;
      const rows = db.prepare(q).all(...params);
      const columns = rows.length ? Object.keys(rows[0]) : db.prepare(`PRAGMA table_info("${rel.replaceAll('"', '""')}")`).all().map(c => c.name);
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
        return { columns, rows: rows.map(r => columns.map(c => r[c])), changes: 0 };
      }
      const res = db.prepare(clean).run(...params);
      return { columns: [], rows: [], changes: Number(res.changes ?? 0) };
    },
    async dlookup(expr, domain, criteria) {
      const rel = findRel(domain);
      if (!rel) return null;
      const where = criteria?.trim() ? ` WHERE ${normalizeAccessSql(criteria)}` : '';
      const row = db.prepare(`SELECT ${normalizeAccessSql(expr)} AS _v FROM "${rel.replaceAll('"', '""')}"${where} LIMIT 1`).get();
      return row ? row._v : null;
    },
    async dcount(expr, domain, criteria) {
      const rel = findRel(domain);
      if (!rel) return 0;
      const where = criteria?.trim() ? ` WHERE ${normalizeAccessSql(criteria)}` : '';
      const col = !expr || expr.trim() === '*' ? '*' : normalizeAccessSql(expr);
      const row = db.prepare(`SELECT COUNT(${col}) AS _c FROM "${rel.replaceAll('"', '""')}"${where}`).get();
      return row ? row._c : 0;
    },
  };
}

test('normalizeAccessSql converts quotes, brackets, LIKE wildcards, concatenation, and Nz', () => {
  const out = normalizeAccessSql('SELECT Nz([漢字]), Nz([別名], "無") FROM [辞書] WHERE [読] Like "あ*" AND [A] = "x" & "y"');
  assert.equal(out, `SELECT COALESCE("漢字", ''), COALESCE("別名", '無') FROM "辞書" WHERE "読" LIKE 'あ%' AND "A" = 'x' || 'y'`);
});

test('repairCp932FormName recovers Access 97 mojibake form name', () => {
  assert.equal(repairCp932FormName('뾊骎龌\uf58d\u3000ⴀ10', ['漢字検索', 'メインメニュー']), '漢字検索');
  assert.equal(repairCp932FormName('メインメニュー', ['漢字検索', 'メインメニュー']), 'メインメニュー');
});

test('evaluateAccessLike and bgrToCssColor behave as expected', () => {
  assert.equal(evaluateAccessLike('MJ000123', 'MJ*'), true);
  assert.equal(evaluateAccessLike('MJ000123', 'mj??????'), true);
  assert.equal(evaluateAccessLike('GJ0001', 'MJ*'), false);
  assert.equal(evaluateAccessLike('b', '[a-c]'), true);
  assert.equal(evaluateAccessLike('B', '[a-c]'), true);
  assert.equal(evaluateAccessLike('d', '[!a-c]'), true);
  // Repeated wildcards must not backtrack exponentially.
  const started = Date.now();
  assert.equal(evaluateAccessLike('a'.repeat(36) + '!', '*a'.repeat(12) + 'b'), false);
  assert.equal(evaluateAccessLike('a'.repeat(40), '*a'.repeat(20)), true);
  assert.ok(Date.now() - started < 500, 'Like matching took too long');
  assert.equal(bgrToCssColor(0x0000ff), 'rgb(255, 0, 0)');
  assert.equal(bgrToCssColor(13408767), 'rgb(255, 153, 204)');
});

test('AccessRuntime executes macros, parameterized queries, ADODB loops, DLookup, and Form_Load', async () => {
  const db = new DatabaseSync(':memory:');
  try {
    db.exec(`
      CREATE TABLE chars (code TEXT PRIMARY KEY, glyph TEXT, yomi TEXT);
      INSERT INTO chars VALUES ('MJ001', '漢', 'カン'), ('MJ002', '字', 'ジ'), ('MJ003', '観', 'カン');
      CREATE TABLE settings (font1 TEXT);
      INSERT INTO settings VALUES ('IPAmjMincho');
    `);
    const design = {
      queries: [
        {
          name: 'qSearch',
          parameters: [{ name: 'Forms!Menu!Kanji', jet_type: 'FormControl' }],
          sqlite_parameterized_sql: 'SELECT code, glyph, yomi FROM "chars" WHERE glyph = ?',
        },
      ],
      forms: [
        {
          name: 'Menu',
          object_type: 'Form',
          layout: { caption: 'メニュー', record_source: null, events: {} },
          controls: [
            { name: 'Kanji', type: 'TextBox', layout: {} },
            { name: 'YomiIn', type: 'TextBox', layout: {} },
            { name: 'Out1', type: 'TextBox', layout: {} },
            { name: 'Code1', type: 'TextBox', layout: {} },
            { name: 'BtnByKanji', type: 'CommandButton', layout: { events: { OnClick: 'OpenByKanjiMojibake' } } },
            { name: 'BtnSearch', type: 'CommandButton', layout: { events: { OnClick: 'RunSearch' } } },
            { name: 'BtnLookup', type: 'CommandButton', layout: { events: { OnClick: '[Event Procedure]' } } },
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
            { name: 'BtnCopy', type: 'CommandButton', layout: { events: { OnClick: '[Event Procedure]' } } },
          ],
        },
        {
          name: '漢字検索',
          object_type: 'Form',
          layout: { caption: '漢字結果', record_source: 'qSearch', events: {} },
          controls: [
            { name: 'glyph', type: 'TextBox', layout: { control_source: 'glyph' } },
          ],
        },
      ],
      macros: [
        {
          name: 'OpenByKanjiMojibake',
          statements: [{ type: 'action', name: 'OpenForm', arguments: { FormName: '뾊骎龌\uf58d\u3000ⴀ10' } }],
        },
        {
          name: 'RunSearch',
          statements: [{ type: 'action', name: 'RunCode', arguments: { FunctionName: 'do_search()' } }],
        },
      ],
      vba_modules: [
        {
          name: 'SearchMod',
          source: `
Function do_search()
  Dim rs As ADODB.Recordset
  Dim cmd As ADODB.Command
  Set rs = New ADODB.Recordset
  Set cmd = New ADODB.Command
  cmd.CommandText = "select code, glyph from chars where " & _
    "yomi like '%" & Forms![Menu]![YomiIn] & "%'"
  rs.Open cmd
  Forms![Menu]![Out1] = ""
  Forms![Menu]![Code1] = ""
  If Not rs.EOF Then
    Forms![Menu]![Out1] = rs![glyph].Value
    Forms![Menu]![Code1] = rs![code].Value
  End If
  rs.Close
End Function`,
        },
        {
          name: 'Form_Menu',
          source: `
Private Sub BtnLookup_Click()
  Dim g
  g = Nz(DLookup("glyph", "chars", "code = '" & Me!Code1 & "'"))
  If g <> "" Then
    DoCmd.OpenForm "Detail", , , "[code]='" & Me!Code1 & "'"
  Else
    MsgBox "not found"
  End If
End Sub`,
        },
        {
          name: 'Form_Detail',
          source: `
Private Sub Form_Load()
  Me!glyph.FontName = Nz(DLookup("font1", "settings"))
  Me!FontBox = Me!glyph.FontName
End Sub
Private Sub BtnCopy_Click()
  Me!glyph.SetFocus
  DoCmd.RunCommand acCmdCopy
End Sub`,
        },
      ],
    };

    const copied = [];
    const rt = new AccessRuntime({
      design,
      dbBridge: makeSqliteBridge(db),
      uiBridge: { onCopy: t => copied.push(t) },
    });

    const menu = await rt.openForm('Menu');
    rt.setControlValue(menu, 'YomiIn', 'カン');
    await rt.fireControlEvent('Menu', 'BtnSearch', 'OnClick');
    assert.equal(rt.getControlValue(menu, 'Out1'), '漢');
    assert.equal(rt.getControlValue(menu, 'Code1'), 'MJ001');

    // Fire lookup -> OpenForm Detail filtered to MJ001 -> Form_Load sets FontName
    await rt.fireControlEvent('Menu', 'BtnLookup', 'OnClick');
    const detail = rt.getFormInstance('Detail');
    assert.ok(detail);
    assert.equal(rt.getControlValue(detail, 'glyph'), '漢');
    assert.equal(rt.getControlValue(detail, 'FontBox'), 'IPAmjMincho');
    assert.equal(detail.styles.get('glyph')?.fontName, 'IPAmjMincho');

    await rt.fireControlEvent('Detail', 'BtnCopy', 'OnClick');
    assert.deepEqual(copied, ['漢']);

    // Repaired mojibake macro opens 漢字検索 bound to parameterized query qSearch
    rt.activeFormName = 'Menu';
    rt.setControlValue(menu, 'Kanji', '字');
    await rt.fireControlEvent('Menu', 'BtnByKanji', 'OnClick');
    const kanjiForm = rt.getFormInstance('漢字検索');
    assert.ok(kanjiForm);
    assert.equal(kanjiForm.records.length, 1);
    assert.equal(rt.getControlValue(kanjiForm, 'glyph'), '字');
  } finally {
    db.close();
  }
});

test('AccessRuntime evaluates calculated controls (=[col] and nested IIf/Nz)', async () => {
  const db = new DatabaseSync(':memory:');
  try {
    db.exec(`
      CREATE TABLE items (id INTEGER PRIMARY KEY, glyph TEXT, flag TEXT);
      INSERT INTO items VALUES (1, '漢', '0'), (2, '字', '1'), (3, '仮', NULL);
    `);
    const rt = new AccessRuntime({
      design: {
        forms: [{
          name: 'CalcForm',
          object_type: 'Form',
          layout: { record_source: 'items', events: {} },
          controls: [
            { name: 'disp', type: 'TextBox', layout: { control_source: '=[glyph]' } },
            { name: 'mark', type: 'TextBox', layout: { control_source: '=IIf(Nz([flag])="","",IIf(Nz([flag])<>0,"×","○"))' } },
          ],
        }],
      },
      dbBridge: makeSqliteBridge(db),
    });
    const f = await rt.openForm('CalcForm');
    assert.equal(rt.getControlValue(f, 'disp'), '漢');
    assert.equal(rt.getControlValue(f, 'mark'), '○');
    await rt.gotoRecord(f, 'next');
    assert.equal(rt.getControlValue(f, 'disp'), '字');
    assert.equal(rt.getControlValue(f, 'mark'), '×');
    await rt.gotoRecord(f, 'next');
    assert.equal(rt.getControlValue(f, 'disp'), '仮');
    assert.equal(rt.getControlValue(f, 'mark'), '');
  } finally {
    db.close();
  }
});
