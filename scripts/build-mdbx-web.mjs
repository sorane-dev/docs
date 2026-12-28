// SPDX-License-Identifier: AGPL-3.0-only
import { cp, mkdir, mkdtemp, readdir, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { zipSync, strToU8 } from 'fflate';

const out = new URL('../www/access-app/generated/', import.meta.url);
await mkdir(out, { recursive: true });
const sqliteDist = new URL('../node_modules/@sqlite.org/sqlite-wasm/dist/', import.meta.url);
// sqlite-wasm 3.55 splits the browser entry into hashed chunks that index.mjs imports.
for (const file of await readdir(sqliteDist)) {
  if (file === 'node.mjs' || !(file.endsWith('.mjs') || file === 'sqlite3.wasm')) continue;
  await cp(new URL(file, sqliteDist), new URL(file, out));
}
await cp(new URL('../node_modules/fflate/esm/browser.js', import.meta.url), new URL('fflate.mjs', out));
await cp(new URL('../node_modules/fflate/LICENSE', import.meta.url), new URL('fflate-LICENSE.txt', out));

const temp = await mkdtemp(join(tmpdir(), 'sorane-mdbx-demo-'));
let sqlite;
try {
  const file = join(temp, 'orders.sqlite');
  const db = new DatabaseSync(file);
  try {
    db.exec(`
  CREATE TABLE Customers (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
  CREATE TABLE Orders (
    id INTEGER PRIMARY KEY,
    customer_id INTEGER NOT NULL REFERENCES Customers(id),
    item TEXT NOT NULL CHECK(length(trim(item)) > 0),
    quantity INTEGER NOT NULL CHECK(quantity BETWEEN 1 AND 10000)
  );
  INSERT INTO Customers VALUES (1, '青葉商店'), (2, 'みなと文具');
  INSERT INTO Orders VALUES (1, 1, 'ノート', 12);
    `);
  } finally {
    db.close();
  }
  sqlite = await readFile(file);
} finally {
  await rm(temp, { recursive: true });
}
const contentTypes = '<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="sqlite" ContentType="application/vnd.sqlite3"/><Default Extension="json" ContentType="application/json"/></Types>';
const relationships = '<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' +
  [['database', 'db/database.sqlite'], ['manifest', 'db/manifest.json'], ['accessDesign', 'access/design.json']]
    .map(([name, target], index) => `<Relationship Id="rId${index + 1}" Type="http://schemas.sorane.dev/office/2026/relationships/${name}" Target="${target}"/>`).join('') +
  '</Relationships>';
const design = { forms: [{
  name: 'OrderEntry', object_type: 'Form', layout: { caption: '受注入力', record_source: 'Orders' },
  web_events: { before_update: [{
    action: 'require_integer_range', field: 'quantity', min: 1, max: 100,
    message: '受注数量は1〜100の整数で入力してください。',
  }] },
  controls: [['customer_id', '得意先', 'ComboBox'], ['item', '品目', 'TextBox'], ['quantity', '数量', 'TextBox']]
    .map(([control_source, caption, type]) => ({ name: control_source, type, layout: { control_source, caption } })),
}] };
await writeFile(new URL('orders.mdbx', out), zipSync({
  '[Content_Types].xml': strToU8(contentTypes),
  '_rels/.rels': strToU8(relationships),
  'db/manifest.json': strToU8(JSON.stringify({ format: 'mdbx', version: 1, title: '受注台帳', tables: ['Customers', 'Orders'], has_access_design: true, source_backend: 'sqlite', media_count: 0 })),
  'db/database.sqlite': sqlite,
  'access/design.json': strToU8(JSON.stringify(design)),
}));
