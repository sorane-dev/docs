import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import test from 'node:test';
import { runInNewContext } from 'node:vm';

function openCrud(table) {
  const source = readFileSync(new URL('../../crates/ibis-doc-model/src/query/db_workbook.rs', import.meta.url), 'utf8');
  const template = source.split('<script>\nconst INITIAL = {data_json};')[1].split('</script>')[0];
  const script = 'const INITIAL = ' + JSON.stringify({ title: 'sample', tables: [table] }) + ';'
    + template.replaceAll('{{', '{').replaceAll('}}', '}');
  const createElement = tag => ({
    tag,
    children: [],
    style: {},
    value: '',
    append(...nodes) { this.children.push(...nodes); },
    appendChild(node) { this.append(node); },
    set innerHTML(value) {
      assert.equal(value, '', 'database names must never be interpreted as HTML');
      this.children = [];
    },
    showModal() {},
  });
  const elements = new Map();
  function getElementById(id) {
    if (!elements.has(id)) elements.set(id, createElement(id));
    return elements.get(id);
  }
  runInNewContext(script, { document: { createElement, getElementById } });
  const rows = () => getElementById('view-root').children[0].children[1].children;
  function edit(row, column, value) {
    const input = rows()[row].children[column].children[0];
    assert.equal(input.disabled, false);
    input.value = value;
    input.onchange();
  }
  return {
    edit,
    remove: row => rows()[row].children.at(-1).children.at(-1).onclick(),
    add: () => getElementById('add-row').onclick(),
    patch() {
      getElementById('export-sql').onclick();
      return getElementById('sql-out').textContent;
    },
  };
}

test('SQL changes only edited rows of a bounded snapshot and preserves empty text', () => {
  const db = new DatabaseSync(':memory:');
  try {
    db.exec(`CREATE TABLE "<items>" (id INTEGER PRIMARY KEY, "la""bel" TEXT);
      INSERT INTO "<items>" VALUES (1,'shown'), (2,'remove'), (3,'outside snapshot'), (4,NULL);`);
    const crud = openCrud({
      name: '<items>', columns: ['id', 'la"bel'], primaryKeys: ['id'],
      usesRowid: false, rows: [[1, 'shown'], [2, 'remove'], [4, null]],
    });
    crud.edit(0, 1, '');
    crud.remove(1);
    crud.add();
    crud.edit(2, 0, '5');
    crud.edit(2, 1, "owner's label");
    db.exec(crud.patch());
    assert.deepEqual(db.prepare('SELECT * FROM "<items>" ORDER BY id').all().map(Object.values),
      [[1, ''], [3, 'outside snapshot'], [4, null], [5, "owner's label"]]);
  } finally {
    db.close();
  }
});

test('an existing row without a usable key cannot generate a destructive patch', () => {
  const crud = openCrud({ name: 'items', columns: ['label'], primaryKeys: [], usesRowid: false, rows: [['same']] });
  crud.remove(0);
  assert.match(crud.patch(), /一意に指定できない/);
});
