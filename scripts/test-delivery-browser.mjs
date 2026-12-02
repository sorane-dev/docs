// SPDX-License-Identifier: AGPL-3.0-only
// Real Chromium E2E test for /spot/#delivery DID name resolution, TOFU Vault cache,
// and SQLite-backed /api/delivery/v1/aliases/* relay API.

import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { extname, join, resolve } from 'node:path';
import { chromium } from 'playwright-core';
import { createMemoryBlobStore, dispatchDeliveryRelay } from '../worker/delivery-relay.js';
import { createSqliteDeliveryRelayStore } from '../deploy/container/server.mjs';
import { createSignedManifest, generateEncryptionKeyPair, generateSigningKeyPair } from '../www/spot/delivery-envelope.js';

const ROOT = resolve(import.meta.dirname, '..');
const WWW_DIR = join(ROOT, 'www');
const MIME = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'application/javascript; charset=utf-8',
  '.mjs': 'application/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.webmanifest': 'application/manifest+json; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.wasm': 'application/wasm',
};

const store = createSqliteDeliveryRelayStore(':memory:');
const blobStore = createMemoryBlobStore();
const alice = await generateSigningKeyPair();
const aliceEnc = await generateEncryptionKeyPair('#enc-1');
const nowSec = Math.floor(Date.now() / 1000);
const aliceManifest = await createSignedManifest({
  rootPrivateJwk: alice.privateJwk,
  rootPublicJwk: alice.publicJwk,
  seq: 1,
  encryptionKeys: [{ id: aliceEnc.id, alg: aliceEnc.alg, publicKeyJwk: aliceEnc.publicJwk }],
  relays: [{ priority: 1, url: 'http://127.0.0.1/api/delivery/v1', provider: 'cloudflare' }],
});

const relayOptions = {
  nowMs: () => nowSec * 1000,
  blobStore,
  fetchImpl: async (url) => {
    if (url === 'https://api.github.com/user') {
      return new Response(JSON.stringify({ id: 7, login: 'sorane-e2e', name: 'Sorane E2E' }), {
        status: 200,
        headers: { 'content-type': 'application/json' },
      });
    }
    throw new Error(`Unexpected fetch: ${url}`);
  },
};

// Pre-bind alice's github alias via the real relay API
const preBindRes = await dispatchDeliveryRelay(
  new Request('http://127.0.0.1/api/delivery/v1/aliases/bind', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({
      provider: 'github',
      access_token: 'gho_e2e_token',
      manifest: aliceManifest,
    }),
  }),
  store,
  relayOptions,
);
assert.equal(preBindRes.status, 200);

const server = createServer(async (req, res) => {
  const urlPath = (req.url || '/').split('?')[0];
  if (urlPath.startsWith('/api/delivery/v1/')) {
    const chunks = [];
    for await (const c of req) chunks.push(c);
    const body = chunks.length > 0 ? Buffer.concat(chunks) : undefined;
    const webReq = new Request(`http://127.0.0.1${req.url}`, {
      method: req.method,
      headers: req.headers,
      body,
    });
    const webRes = await dispatchDeliveryRelay(webReq, store, relayOptions);
    res.writeHead(webRes.status, Object.fromEntries(webRes.headers.entries()));
    res.end(Buffer.from(await webRes.arrayBuffer()));
    return;
  }

  let rel = urlPath === '/' ? '/index.html' : urlPath;
  if (rel.endsWith('/')) rel += 'index.html';
  const filePath = resolve(WWW_DIR, '.' + rel);
  if (!filePath.startsWith(WWW_DIR)) {
    res.writeHead(403).end('Forbidden');
    return;
  }
  try {
    const bytes = await readFile(filePath);
    res.writeHead(200, { 'content-type': MIME[extname(filePath)] || 'application/octet-stream' });
    res.end(bytes);
  } catch {
    console.error('404:', req.url);
    res.writeHead(404).end('Not found');
  }
});

await new Promise((r) => server.listen(0, '127.0.0.1', r));
const { port } = server.address();
const baseUrl = `http://127.0.0.1:${port}`;

import { existsSync, readdirSync } from 'node:fs';

function findBrowserExecutable() {
  const envPath = process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH || process.env.IBIS_CHROME_PATH;
  if (envPath && existsSync(envPath)) {
    return envPath;
  }
  const defaultPath = chromium.executablePath();
  if (existsSync(defaultPath)) return defaultPath;
  if (existsSync('/usr/bin/google-chrome')) return '/usr/bin/google-chrome';
  if (existsSync('/opt/ms-playwright')) {
    for (const entry of readdirSync('/opt/ms-playwright')) {
      if (entry.startsWith('chromium-')) {
        const candidate = join('/opt/ms-playwright', entry, 'chrome-linux64', 'chrome');
        if (existsSync(candidate)) return candidate;
      }
    }
  }
  return undefined;
}

const executablePath = findBrowserExecutable();
const browser = await chromium.launch({
  headless: true,
  args: ['--no-sandbox', '--disable-dev-shm-usage', '--disable-gpu'],
  ...(executablePath ? { executablePath } : {}),
});
try {
  const context = await browser.newContext();
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', (err) => {
    console.error('PAGEERROR:', err.message);
    errors.push(err.message);
  });
  page.on('console', (msg) => {
    if (msg.type() === 'error') console.error('CONSOLE ERROR:', msg.text());
  });

  await page.goto(`${baseUrl}/spot/#delivery`, { waitUntil: 'networkidle' });
  await page.click('#tab-delivery');

  // 1. Generate key-based DID in browser & publish signed Manifest
  await page.click('#btn-delivery-gen-id');
  await page.waitForFunction(() => {
    const t = document.getElementById('delivery-my-did')?.textContent ?? '';
    return t.startsWith('did:jwk:');
  });
  const myDid = (await page.textContent('#delivery-my-did')).trim();
  assert.ok(myDid.startsWith('did:jwk:'));

  await page.click('#btn-delivery-publish-manifest');
  await page.waitForFunction(() => {
    const t = document.getElementById('delivery-id-status')?.textContent ?? '';
    return t.includes('1/1 ノードへ登録しました');
  });

  // 2. Resolve github:sorane-e2e via Relay API and pin to TOFU Vault
  await page.fill('#delivery-doc-text', '宛先エイリアス: github:sorane-e2e\n本文は保持します。');
  await page.click('#btn-delivery-read-recipient');
  await page.waitForFunction(() => {
    const t = document.getElementById('delivery-send-status')?.textContent ?? '';
    return t.includes('文書の宛先候補');
  });
  assert.equal(await page.inputValue('#delivery-recipient-lookup'), 'github:sorane-e2e');
  await page.click('#btn-delivery-resolve-recipient');
  await page.waitForFunction(() => {
    const t = document.getElementById('delivery-send-status')?.textContent ?? '';
    return t.includes('宛先解決完了') && t.includes('IdP検証済');
  });

  const docVal = await page.inputValue('#delivery-doc-text');
  assert.ok(docVal.includes(alice.did));
  assert.ok(docVal.includes('本文は保持します。'));

  // 3. Reload page and verify TOFU Vault address book persists in localStorage
  await page.reload({ waitUntil: 'networkidle' });
  await page.click('#tab-delivery');
  const vaultText = await page.textContent('#delivery-vault-list');
  assert.ok(vaultText.includes('github:sorane-e2e'));
  assert.ok(vaultText.includes('IdP検証済'));

  // 4. Resolve own DID, attach encrypted blob, send, receive, and verify inbox/ack
  await page.fill('#delivery-recipient-lookup', myDid);
  await page.click('#btn-delivery-resolve-recipient');
  await page.waitForFunction(() => {
    const t = document.getElementById('delivery-send-status')?.textContent ?? '';
    return t.includes('宛先解決完了');
  });

  await page.setInputFiles('#delivery-attachment-file', {
    name: 'e2e-doc.pdf',
    mimeType: 'application/pdf',
    buffer: Buffer.from('E2E-BLOB-DATA'),
  });
  await page.click('#btn-delivery-send');
  await page.waitForFunction(() => {
    const t = document.getElementById('delivery-send-status')?.textContent ?? '';
    return t.includes('extension_mismatch');
  });

  await page.setInputFiles('#delivery-attachment-file', {
    name: 'e2e-doc.txt',
    mimeType: 'text/plain',
    buffer: Buffer.from('E2E-BLOB-DATA'),
  });
  await page.click('#btn-delivery-send');
  await page.waitForFunction(() => {
    const t = document.getElementById('delivery-send-status')?.textContent ?? '';
    return t.includes('送信完了') && t.includes('添付Blob(e2e-doc.txt)');
  });

  await page.click('#btn-delivery-fetch-inbox');
  await page.waitForFunction(() => {
    const t = document.getElementById('delivery-inbox-list')?.textContent ?? '';
    return t.includes('添付あり 1 件: 添付の復号保存後にリレーから削除されます');
  });
  const actionsText = await page.textContent('#delivery-inbox-actions');
  assert.ok(actionsText.includes('Markdown 保存'));
  assert.ok(actionsText.includes('soraneDocs で開く'));
  assert.ok(actionsText.includes('添付を復号保存 (e2e-doc.txt)'));

  // Downloading and decrypting the attachment triggers inbox/ack + encrypted blob deletion
  await page.click('#delivery-inbox-actions button:has-text("添付を復号保存 (e2e-doc.txt)")');
  await page.waitForFunction(() => {
    const t = document.getElementById('delivery-inbox-actions')?.textContent ?? '';
    return t.includes('保存・リレー削除済み (e2e-doc.txt)');
  });

  // Second fetch must show empty inbox because ack deleted the envelope
  await page.click('#btn-delivery-fetch-inbox');
  await page.waitForFunction(() => {
    const t = document.getElementById('delivery-inbox-list')?.textContent ?? '';
    return t.includes('新着文書はありません');
  });

  assert.deepEqual(errors, []);
  console.log('E2E PASS: /spot/#delivery DID, alias resolve, TOFU Vault, blob_ref send/receive, and inbox ack');
} finally {
  await browser.close();
  server.close();
  store.close();
}
