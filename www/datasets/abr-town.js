const urls = new URL('./abr-town-v1/', import.meta.url);
const register = document.querySelector('#register');
const remove = document.querySelector('#remove');
const search = document.querySelector('#search');
const status = document.querySelector('#status');
const result = document.querySelector('#result');
const storageKey = new URL('./abr-town-registration', import.meta.url);
let current;
let busy = false;

function show(message) {
  status.textContent = message;
  register.disabled = busy;
  remove.disabled = busy || !current;
  search.disabled = busy || !current;
}

async function verify(buffer, expected) {
  if (!expected || buffer.byteLength !== expected.bytes) throw new Error('ファイルサイズが一致しません');
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', buffer));
  const hash = Array.from(digest, byte => byte.toString(16).padStart(2, '0')).join('');
  if (hash !== expected.sha256) throw new Error('ファイルの SHA-256 が一致しません');
}

function describe(manifest) {
  return `登録済み · ${manifest.snapshot_date} · ${manifest.rows.toLocaleString('ja-JP')}行`;
}

function validateManifest(manifest) {
  if (manifest?.dataset !== 'abr-town' || manifest.format_version !== 1 ||
      manifest.asset?.compression !== 'gzip' || manifest.asset.filename !== 'town.csv.gz' ||
      !Number.isSafeInteger(manifest.rows) || manifest.rows <= 0 ||
      !/^\d{4}-\d{2}-\d{2}$/.test(manifest.snapshot_date) ||
      !Number.isSafeInteger(manifest.asset.bytes) || manifest.asset.bytes <= 0 ||
      manifest.asset.bytes > 16 * 1024 * 1024 ||
      !Number.isSafeInteger(manifest.csv?.bytes) || manifest.csv.bytes <= 0 ||
      manifest.csv.bytes > 80 * 1024 * 1024) {
    throw new Error('対応していない町字データセットです');
  }
}

async function fetchResource(name) {
  const response = await fetch(new URL(name, urls), { cache: 'no-cache' });
  if (!response.ok) throw new Error(`配布ファイルを取得できません（${response.status}）`);
  return response;
}

async function action(working, task) {
  if (busy) return;
  busy = true;
  show(working);
  let message;
  try {
    await task();
    message = current ? describe(current) : '未登録';
  } catch (error) {
    message = `${error.message}${current ? ` · ${describe(current)}` : ''}`;
  } finally {
    busy = false;
    show(message);
  }
}

register.addEventListener('click', () => action('全国版を取得中…', async () => {
  const manifest = await (await fetchResource('manifest.json')).json();
  validateManifest(manifest);
  const buffer = await (await fetchResource('town.csv.gz')).arrayBuffer();
  await verify(buffer, manifest.asset);
  const cache = await caches.open('sorane-abr-town-v1');
  await cache.put(storageKey, new Response(buffer, {
    headers: { 'X-ABR-Manifest': encodeURIComponent(JSON.stringify(manifest)) },
  }));
  current = manifest;
  result.textContent = '';
}));

remove.addEventListener('click', () => action('登録解除中…', async () => {
  await (await caches.open('sorane-abr-town-v1')).delete(storageKey);
  current = undefined;
  result.textContent = '';
}));

// The importer fixes the column order. Parse quoting and embedded line breaks
// before reading the field positions.
function* csvRows(text) {
  const token = /("(?:[^"]|"")*"|[^",\n]*)(,|\n|$)/gy;
  let row = [];
  while (token.lastIndex < text.length) {
    const match = token.exec(text);
    if (!match || !match[0]) throw new Error('不正な町字CSVです');
    row.push(match[1].startsWith('"') ? match[1].slice(1, -1).replaceAll('""', '"') : match[1]);
    if (match[2] !== ',') {
      yield row;
      row = [];
    }
  }
  if (row.length) yield [...row, ''];
}

const normalize = value => value.normalize('NFKC').replace(/\s+/g, '');

async function lookup(input) {
  const stored = await (await caches.open('sorane-abr-town-v1')).match(storageKey);
  if (!stored) throw new Error('先に全国版を登録してください');
  const manifest = JSON.parse(decodeURIComponent(stored.headers.get('X-ABR-Manifest')));
  validateManifest(manifest);
  const stream = stored.body.pipeThrough(new DecompressionStream('gzip'));
  const chunks = [];
  let size = 0;
  for await (const chunk of stream) {
    size += chunk.byteLength;
    if (size > manifest.csv.bytes) throw new Error('展開後のサイズが一致しません');
    chunks.push(chunk);
  }
  const data = await new Blob(chunks).arrayBuffer();
  await verify(data, manifest.csv);
  const rows = csvRows(new TextDecoder('utf-8', { fatal: true }).decode(data));
  const columns = rows.next().value;
  if (columns?.join(',') !== manifest.columns.join(',')) throw new Error('町字CSVの列が一致しません');
  const codes = input.normalize('NFKC').match(/^\s*(\d{6})[\s,:/-]*(\d{7})\s*$/);
  const address = normalize(input);
  let length = 0;
  let matches = [];
  for (const row of rows) {
    const label = row.slice(3, 10).join('');
    if (codes) {
      if (row[0] === codes[1] && row[1] === codes[2]) matches.push({ row, label });
      continue;
    }
    const key = normalize(label);
    if (!key || key.length < length || !address.startsWith(key)) continue;
    if (key.length > length) matches = [];
    length = key.length;
    matches.push({ row, label });
  }
  return matches.length ? matches.slice(0, 20).map(({ row, label }) => {
    const residual = !codes && address.slice(length);
    return `${label} · ${row[0]} / ${row[1]} · 状態 ${row[11]}${row[13] ? ` · 廃止日 ${row[13]}` : ''}${residual ? ` · 町字以降 ${residual}` : ''}`;
  }).join('\n') : '該当する町字が見つかりませんでした';
}

document.querySelector('#lookup').addEventListener('submit', async event => {
  event.preventDefault();
  if (busy || !current) return;
  const input = document.querySelector('#address').value;
  result.style.whiteSpace = 'pre-line';
  result.textContent = '照会中…';
  await action(describe(current), async () => {
    try {
      result.textContent = await lookup(input);
    } catch (error) {
      result.textContent = error.message;
    }
  });
});

await action('登録状態を確認中…', async () => {
  const stored = await (await caches.open('sorane-abr-town-v1')).match(storageKey);
  if (!stored) return;
  const manifest = JSON.parse(decodeURIComponent(stored.headers.get('X-ABR-Manifest')));
  validateManifest(manifest);
  current = manifest;
});
