// SPDX-License-Identifier: AGPL-3.0-only
import { AccessRuntime, bgrToCssColor } from './access-runtime.mjs';

const byId = id => document.getElementById(id);
const worker = new Worker('./db-worker.mjs', { type: 'module' });
const pending = new Map();
const PACKAGE_LIMIT = 64 * 1024 * 1024;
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
let runtime = null;
let appMode = false;
let currentDesign = null;
let currentStartupForm = null;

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

// ---------- Table / CRUD Workspace (default for orders.mdbx) ----------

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

// ---------- Form App Workspace (AccessRuntime) ----------

function applyControlStyle(el, layout, styleOverride = {}) {
  const left = typeof layout.left_px === 'number' ? layout.left_px : 8;
  const top = typeof layout.top_px === 'number' ? layout.top_px : 8;
  const width = typeof layout.width_px === 'number' && layout.width_px > 0 ? layout.width_px : null;
  const height = typeof layout.height_px === 'number' && layout.height_px > 0 ? layout.height_px : null;
  el.style.left = `${left}px`;
  el.style.top = `${top}px`;
  if (width !== null) el.style.width = `${width}px`;
  if (height !== null) el.style.height = `${height}px`;
  const fontName = styleOverride.fontName ?? layout.font_name;
  if (fontName) el.style.fontFamily = `"${String(fontName).replaceAll('"', '')}", system-ui, sans-serif`;
  const fontSize = styleOverride.fontSize ?? layout.font_size;
  if (typeof fontSize === 'number' && fontSize > 0) el.style.fontSize = `${fontSize}pt`;
  if (layout.font_bold) el.style.fontWeight = '700';
  const fore = bgrToCssColor(styleOverride.foreColor ?? layout.fore_color);
  if (fore) el.style.color = fore;
  const back = bgrToCssColor(styleOverride.backColor ?? layout.back_color);
  if (back) el.style.backgroundColor = back;
}

function renderActiveForm() {
  if (!runtime) return;
  const openTabs = byId('open-forms');
  const active = runtime.getActiveForm();
  openTabs.replaceChildren(...runtime.openForms.map(f => {
    const btn = node('button', f.formDef.layout?.caption || f.name);
    btn.type = 'button';
    btn.setAttribute('aria-pressed', String(active?.name === f.name));
    btn.onclick = () => {
      runtime.activeFormName = f.name;
      renderActiveForm();
    };
    return btn;
  }));

  const canvas = byId('form-canvas');
  if (!active) {
    byId('active-form-title').textContent = 'フォームを選択してください';
    byId('rec-nav').hidden = true;
    byId('close-form-btn').disabled = true;
    canvas.style.width = '400px';
    canvas.style.height = '180px';
    canvas.replaceChildren(node('p', '開いているフォームはありません。右上のドロップダウンから開いてください。'));
    return;
  }

  byId('close-form-btn').disabled = false;
  byId('active-form-title').textContent = active.formDef.layout?.caption || active.name;
  const hasRecords = active.records.length > 0;
  byId('rec-nav').hidden = !hasRecords;
  if (hasRecords) {
    byId('rec-pos').textContent = `${active.recordIndex + 1} / ${active.totalRecords}`;
    byId('rec-first').disabled = active.recordIndex <= 0;
    byId('rec-prev').disabled = active.recordIndex <= 0;
    byId('rec-next').disabled = active.recordIndex >= active.records.length - 1;
    byId('rec-last').disabled = active.recordIndex >= active.records.length - 1;
  }

  const controls = active.formDef.controls ?? [];
  const defaultView = Number(active.formDef.layout?.default_view ?? 0);
  const sectionOffsets = new Map();
  let yCursor = 0;
  for (const c of controls) {
    const ty = String(c.type ?? '').toLowerCase();
    if (['formheader', 'detail', 'formfooter', 'pageheader', 'pagefooter'].includes(ty)) {
      sectionOffsets.set(ty, yCursor);
      const h = typeof c.layout?.height_px === 'number' ? c.layout.height_px : 0;
      if (ty === 'detail' && c.layout?.back_color != null) {
        const bg = bgrToCssColor(c.layout.back_color);
        if (bg) canvas.style.backgroundColor = bg;
      }
      yCursor += h;
    }
  }
  if (!sectionOffsets.size) canvas.style.backgroundColor = '';

  const nodes = [];
  let maxW = Number(active.formDef.layout?.width_px) || 640;
  let maxH = Math.max(240, yCursor || 280);

  for (const c of controls) {
    const ty = String(c.type ?? '').toLowerCase();
    if (['formheader', 'detail', 'formfooter', 'pageheader', 'pagefooter'].includes(ty)) continue;
    const layout = c.layout ?? {};
    const override = active.styles.get(c.name.toLowerCase()) ?? {};
    const visible = override.visible ?? layout.visible;
    if (visible === false) continue;

    let el = null;
    if (ty === 'label') {
      el = node('div', override.caption ?? layout.caption ?? '');
      el.className = 'ac-ctrl ac-label';
    } else if (ty === 'commandbutton') {
      el = node('button', override.caption ?? layout.caption ?? c.name);
      el.type = 'button';
      el.className = 'ac-ctrl ac-btn';
      el.disabled = (override.enabled ?? layout.enabled) === false;
      el.onclick = () => run(() => runtime.fireControlEvent(active.name, c.name, 'OnClick'));
    } else if (ty === 'textbox' || ty === 'combobox') {
      el = node('input');
      el.type = 'text';
      el.className = 'ac-ctrl ac-input';
      el.setAttribute('data-control', c.name);
      el.setAttribute('aria-label', layout.caption || layout.control_source || c.name);
      const val = runtime.getControlValue(active, c.name);
      el.value = val === null || val === undefined ? '' : String(val);
      el.disabled = (override.enabled ?? layout.enabled) === false;
      el.readOnly = Boolean(layout.locked);
      el.oninput = () => {
        runtime.setControlValue(active, c.name, el.value);
      };
      el.onfocus = () => {
        runtime.setActiveControl(c.name);
      };
      if (layout.events?.AfterUpdate || c.named_properties?.AfterUpdate) {
        el.onchange = () => run(() => runtime.fireControlEvent(active.name, c.name, 'AfterUpdate'));
      }
      if (layout.events?.OnClick || c.named_properties?.OnClick) {
        el.classList.add('ac-clickable');
        el.onclick = () => run(() => runtime.fireControlEvent(active.name, c.name, 'OnClick'));
      }
    } else if (ty === 'line') {
      el = node('div');
      el.className = 'ac-ctrl ac-line';
    } else if (ty === 'rectangle') {
      el = node('div');
      el.className = 'ac-ctrl ac-rect';
    } else {
      continue;
    }

    applyControlStyle(el, layout, override);
    const right = (Number(layout.left_px) || 0) + (Number(layout.width_px) || 120);
    const bottom = (Number(layout.top_px) || 0) + (Number(layout.height_px) || 28);
    if (right + 16 > maxW) maxW = right + 16;
    if (bottom + 16 > maxH) maxH = bottom + 16;
    nodes.push(el);
  }

  canvas.style.width = `${Math.ceil(maxW)}px`;
  canvas.style.height = `${Math.ceil(maxH)}px`;
  canvas.replaceChildren(...nodes);

  // Continuous form record list underneath the canvas
  const existingCont = byId('form-canvas-wrap').querySelector('.ac-continuous');
  if (existingCont) existingCont.remove();
  if (defaultView === 1 && hasRecords) {
    const wrap = node('div');
    wrap.className = 'data ac-continuous';
    const tbl = node('table');
    const thead = node('thead');
    const hr = node('tr');
    const showCols = active.columns.slice(0, 10);
    for (const col of showCols) hr.append(node('th', col));
    thead.append(hr);
    const tbody = node('tbody');
    active.records.forEach((row, idx) => {
      const tr = node('tr');
      if (idx === active.recordIndex) tr.className = 'ac-active-row';
      for (const col of showCols) {
        const v = row[col];
        tr.append(node('td', v === null || v === undefined ? '' : String(v)));
      }
      tr.onclick = () => run(() => runtime.gotoRecord(active, idx));
      tbody.append(tr);
    });
    tbl.append(thead, tbody);
    wrap.append(tbl);
    byId('form-canvas-wrap').append(wrap);
  }
}

function setMode(useApp) {
  appMode = useApp;
  byId('app-workspace').hidden = !useApp;
  byId('workspace').hidden = useApp;
  byId('toggle-mode').textContent = useApp ? 'テーブル一覧' : 'フォームアプリ';
  if (useApp) renderActiveForm();
}

function initAccessRuntime(design) {
  const formDefs = (design?.forms ?? []).filter(f => f?.object_type === 'Form' || !f?.object_type);
  if (!formDefs.length) {
    runtime = null;
    byId('toggle-mode').hidden = true;
    byId('font-label').hidden = true;
    return false;
  }
  runtime = new AccessRuntime({
    design,
    dbBridge: {
      queryRecords: (sourceName, whereSql, params, limit, off) =>
        query('querySource', { sourceName, whereSql, params, limit, offset: off }),
      execSql: (sql, params) => query('execSql', { sql, params }),
      dlookup: (expr, domain, criteria) => query('dlookup', { expr, domain, criteria }),
      dcount: (expr, domain, criteria) => query('dcount', { expr, domain, criteria }),
      runVba: req => query('runVba', { req }),
    },
    uiBridge: {
      onStateChange: () => { if (appMode) renderActiveForm(); },
      onMessage: msg => status(msg),
      onCopy: async text => {
        try {
          await navigator.clipboard.writeText(text);
          status(`コピーしました: ${text}`);
        } catch {
          status(`コピー対象: ${text}`);
        }
      },
      onFocus: (_formName, ctrlName) => {
        const target = byId('form-canvas').querySelector(`[data-control="${CSS.escape(ctrlName)}"]`);
        target?.focus();
      },
    },
  });
  byId('form-picker').replaceChildren(...formDefs.map(f => {
    const opt = node('option', f.layout?.caption ? `${f.name}（${f.layout.caption}）` : f.name);
    opt.value = f.name;
    return opt;
  }));
  byId('toggle-mode').hidden = false;
  byId('font-label').hidden = false;
  return true;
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
  currentDesign = result.design ?? null;
  currentStartupForm = result.startupForm ?? null;
  byId('title').textContent = result.title ?? name;
  byId('tables').replaceChildren(...tables.map(table => {
    const button = node('button', table.name);
    button.onclick = () => run(() => openForm(table));
    return button;
  }));
  await openForm(tables.find(table => table.caption !== table.name) ?? tables[0]);
  const hasApp = initAccessRuntime(currentDesign);
  byId('export').disabled = false;
  if (hasApp && currentStartupForm) {
    setMode(true);
    await runtime.openForm(currentStartupForm);
    status('フォームアプリを起動しました。');
  } else {
    setMode(false);
    status('変更はこのブラウザーに保存されます。');
  }
}

byId('toggle-mode').onclick = () => run(async () => {
  if (!runtime) return;
  if (!appMode) {
    setMode(true);
    if (!runtime.openForms.length) {
      await runtime.openForm(currentStartupForm ?? byId('form-picker').value);
    }
  } else {
    setMode(false);
  }
});
byId('open-form-btn').onclick = () => run(async () => {
  const target = byId('form-picker').value;
  if (runtime && target) await runtime.openForm(target);
});
byId('close-form-btn').onclick = () => run(async () => {
  if (runtime) await runtime.closeForm();
});
byId('rec-first').onclick = () => run(() => runtime?.gotoRecord(runtime.getActiveForm(), 'first'));
byId('rec-prev').onclick = () => run(() => runtime?.gotoRecord(runtime.getActiveForm(), 'prev'));
byId('rec-next').onclick = () => run(() => runtime?.gotoRecord(runtime.getActiveForm(), 'next'));
byId('rec-last').onclick = () => run(() => runtime?.gotoRecord(runtime.getActiveForm(), 'last'));

byId('font-file').onchange = event => run(async () => {
  const files = [...(event.target.files ?? [])];
  event.target.value = '';
  const loaded = [];
  for (const file of files) {
    const family = file.name.replace(/\.(ttf|otf|ttc|woff2)$/i, '');
    const face = new FontFace(family, await file.arrayBuffer());
    await face.load();
    document.fonts.add(face);
    loaded.push(family);
  }
  if (loaded.length) {
    status(`フォントを読み込みました: ${loaded.join(', ')}`);
    if (appMode) renderActiveForm();
  }
});

byId('file').onchange = event => run(async () => {
  const file = event.target.files[0];
  event.target.value = '';
  if (!file) return;
  if (file.size > PACKAGE_LIMIT) throw new Error('パッケージは64 MiBまで開けます。');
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
    const saved = await query('save', { table: selected.name, values, rowKey });
    status(saved?.warning ?? '変更をこのブラウザーに保存しました。');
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
  let length = 0;
  const stream = response.body.pipeThrough(new TransformStream({
    transform(chunk, controller) {
      length += chunk.byteLength;
      if (length > PACKAGE_LIMIT) throw new Error('パッケージは64 MiBまで開けます。');
      controller.enqueue(chunk);
    },
  }));
  await open(await new Response(stream).arrayBuffer(), url.pathname.split('/').pop());
});
