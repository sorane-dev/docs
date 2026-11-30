// SPDX-License-Identifier: AGPL-3.0-only
const byId = id => document.getElementById(id);
const worker = new Worker('./db-worker.mjs', { type: 'module' });
const pending = new Map();
let sequence = 0;
let workerError;
let tables = [];
let selected;
let listing;
let editing;
let filter;
let offset = 0;
let filename;
let busy = false;
let searchTimer;

worker.onmessage = ({ data }) => {
  const entry = pending.get(data.id);
  pending.delete(data.id);
  if (data.error) entry?.reject(new Error(data.error));
  else entry?.resolve(data.value);
};
worker.onerror = () => {
  workerError = new Error('SQLite Wasmを起動できませんでした。');
  for (const entry of pending.values()) entry.reject(workerError);
  pending.clear();
};
function query(op, params = {}, transfer = []) {
  if (workerError) return Promise.reject(workerError);
  return new Promise((resolve, reject) => {
    const id = ++sequence;
    pending.set(id, { resolve, reject });
    worker.postMessage({ id, op, ...params }, transfer);
  });
}
function status(message, error = false) {
  byId('status').textContent = message;
  byId('status').classList.toggle('error', error);
}
function node(tag, text) {
  const element = document.createElement(tag);
  if (text !== undefined) element.textContent = text;
  return element;
}
function renderForm(row) {
  editing = row;
  byId('form-title').textContent = selected.caption;
  const fields = selected.fields.filter(field => !row || !field.pk);
  byId('fields').replaceChildren(...fields.map(field => {
    const label = node('label', field.label);
    const options = Object.hasOwn(listing.choices, field.name) ? listing.choices[field.name] : null;
    const input = node(options ? 'select' : 'input');
    input.name = field.name;
    input.required = Boolean(field.notnull && (row || field.dflt_value === null));
    if (options) {
      const empty = node('option', '選択してください');
      empty.value = '';
      input.append(empty, ...options.map(({ value, label }) => {
        const option = node('option', String(label ?? value));
        option.value = String(value);
        return option;
      }));
    }
    input.value = String(row?.[field.name] ?? (!row && filter?.column === field.name ? filter.value : ''));
    label.append(input);
    return label;
  }));
  byId('save').disabled = !fields.length;
}
function relatedTables(table) {
  return tables.flatMap(child => child.foreign.filter(link =>
    link.table.toLowerCase() === table.name.toLowerCase() &&
    child.foreign.filter(other => other.id === link.id).length === 1
  ).map(link => ({ table: child, column: link.from, parentColumn: link.to ?? table.key }))
    .filter(link => table.columns.some(column => column.name === link.parentColumn && !column.hidden)));
}

async function requery(reset = true) {
  const search = byId('search').value;
  listing = await query('list', { table: selected.name, search, offset, filter });
  byId('table-title').textContent = selected.name;
  const visible = selected.columns.filter(column => !column.hidden);
  const headings = node('tr');
  for (const field of visible) headings.append(node('th', field.name));
  const related = relatedTables(selected);
  if (selected.key || related.length) headings.append(node('th', '操作'));
  const head = node('thead');
  head.append(headings);
  const body = node('tbody');
  for (const row of listing.rows) {
    const tr = node('tr');
    for (const field of visible) {
      const value = row[field.name];
      tr.append(node('td', value instanceof Uint8Array ? `BLOB (${value.length} bytes)` : String(value ?? '')));
    }
    if (selected.key || related.length) {
      const cell = node('td');
      if (selected.key) {
        const button = node('button', '編集');
        button.disabled = row[selected.key] == null;
        button.onclick = () => {
          renderForm(row);
          byId('fields').querySelector('input,select')?.focus();
        };
        cell.append(button);
      }
      for (const link of related) {
        const value = row[link.parentColumn];
        if (value == null) continue;
        const button = node('button', `${link.table.name}を表示`);
        button.onclick = () => run(() => openForm(link.table, {
          column: link.column, value, label: `${selected.name} · ${link.parentColumn} = ${value}`,
        }));
        cell.append(button);
      }
      tr.append(cell);
    }
    body.append(tr);
  }
  const table = node('table');
  table.append(head, body);
  byId('data').replaceChildren(table);
  byId('range').textContent = listing.rows.length ? `${offset + 1}–${offset + listing.rows.length}` : '0件';
  byId('prev').disabled = offset === 0;
  byId('next').disabled = !listing.more;
  if (reset) renderForm();
}
async function run(action) {
  if (busy) return;
  busy = true;
  try { await action(); }
  catch (error) { status(error.message, true); }
  finally { busy = false; }
}
async function openForm(table, scope) {
  selected = table;
  filter = scope;
  byId('clear-filter').hidden = !scope;
  byId('filter-label').textContent = scope?.label ?? '';
  clearTimeout(searchTimer);
  byId('search').value = '';
  offset = 0;
  for (const button of byId('tables').children) button.setAttribute('aria-pressed', String(button.textContent === table.name));
  await requery();
}
async function open(bytes, name) {
  const result = await query('open', { bytes }, [bytes]);
  filename = name;
  tables = result.tables;
  byId('title').textContent = result.title ?? name;
  byId('tables').replaceChildren(...tables.map(table => {
    const button = node('button', table.name);
    button.onclick = () => run(() => openForm(table));
    return button;
  }));
  await openForm(tables.find(table => table.caption !== table.name) ?? tables[0]);
  byId('workspace').hidden = false;
  byId('export').disabled = false;
  status('変更はこのブラウザーに保存されます。');
}
byId('file').onchange = event => run(async () => {
  const file = event.target.files[0];
  event.target.value = '';
  if (!file) return;
  if (file.size > 32 * 1024 * 1024) throw new Error('パッケージは32 MiBまで開けます。');
  await open(await file.arrayBuffer(), file.name);
});
function searchChanged() {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(() => {
    if (busy) {
      searchChanged();
      return;
    }
    void run(async () => {
      offset = 0;
      await requery(false);
    });
  }, 150);
}
byId('search').oninput = searchChanged;
byId('prev').onclick = () => run(async () => { offset = Math.max(0, offset - 50); await requery(false); });
byId('next').onclick = () => run(async () => { offset += 50; await requery(false); });
byId('clear-filter').onclick = () => run(() => openForm(selected));
byId('add').onclick = () => renderForm();
byId('form').onsubmit = event => {
  event.preventDefault();
  return run(async () => {
    const values = Object.fromEntries(new FormData(event.target));
    for (const field of selected.fields) {
      if (values[field.name] !== '') continue;
      if (!editing && field.dflt_value !== null) delete values[field.name];
      else if (Object.hasOwn(listing.choices, field.name) || !/TEXT|CHAR|CLOB/i.test(field.type)) values[field.name] = null;
    }
    const rowKey = editing?.[selected.key];
    await query('save', { table: selected.name, values, rowKey });
    status('変更をこのブラウザーに保存しました。');
    await requery();
  });
};
byId('export').onclick = () => run(async () => {
  const bytes = await query('export');
  const url = URL.createObjectURL(new Blob([bytes], { type: 'application/zip' }));
  const a = node('a');
  a.href = url;
  a.download = filename.replace(/\.mdbx$/i, '') + '-edited.mdbx';
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
});

await run(async () => {
  const url = new URL(new URLSearchParams(location.search).get('file') ?? './generated/orders.mdbx', location.href);
  if (url.origin !== location.origin || !url.pathname.toLowerCase().endsWith('.mdbx')) throw new Error('同じサイトにあるMDBXを指定してください。');
  const response = await fetch(url, { redirect: 'error' });
  if (!response.ok || !response.body) throw new Error('MDBXを読み込めませんでした。');
  const limit = 32 * 1024 * 1024;
  let length = 0;
  const stream = response.body.pipeThrough(new TransformStream({
    transform(chunk, controller) {
      length += chunk.byteLength;
      if (length > limit) throw new Error('パッケージは32 MiBまで開けます。');
      controller.enqueue(chunk);
    },
  }));
  await open(await new Response(stream).arrayBuffer(), url.pathname.split('/').pop());
});
