// SPDX-License-Identifier: AGPL-3.0-only
// Real Chromium E2E test for /spot/#delivery DID name resolution, TOFU Vault cache,
// and SQLite-backed /api/delivery/v1/aliases/* relay API.

import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { extname, join, resolve } from 'node:path';
import { chromium } from 'playwright-core';
import { dispatchDeliveryRelay } from '../worker/delivery-relay.js';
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
};

const store = createSqliteDeliveryRelayStore(':memory:');
const alice = await generateSigningKeyPair();
const aliceEnc = await generateEncryptionKeyPair('#enc-1');
const nowSec = Math.floor(Date.now() / 1000);
const aliceManifest = await createSignedManifest({
  rootPrivateJwk: alice.privateJwk,
  rootPublicJwk: alice.publicJwk,
  seq: 1,
  encryptionKeys: [{ id: aliceEnc.id, publicKeyJwk: aliceEnc.publicJwk }],
  relays: [{ priority: 1, url: 'http://127.0.0.1/api/delivery/v1', provider: 'cloudflare' }],
});

const relayOptions = {
  nowMs: () => nowSec * 1000,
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
  if (process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH && existsSync(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH)) {
    return process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH;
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

  // 1. Generate key-based DID in browser
  await page.click('#btn-delivery-gen-id');
  await page.waitForFunction(() => {
    const t = document.getElementById('delivery-my-did')?.textContent ?? '';
    return t.startsWith('did:jwk:');
  });
  const myDid = await page.textContent('#delivery-my-did');
  assert.ok(myDid.startsWith('did:jwk:'));

  // 2. Resolve github:sorane-e2e via Relay API and pin to TOFU Vault
  await page.fill('#delivery-recipient-lookup', '@sorane-e2e');
  await page.click('#btn-delivery-resolve-recipient');
  await page.waitForFunction(() => {
    const t = document.getElementById('delivery-send-status')?.textContent ?? '';
    return t.includes('宛先解決完了') && t.includes('IdP検証済');
  });

  const docVal = await page.inputValue('#delivery-doc-text');
  assert.ok(docVal.includes(alice.did));

  // 3. Reload page and verify TOFU Vault address book persists in localStorage
  await page.reload({ waitUntil: 'networkidle' });
  await page.click('#tab-delivery');
  const vaultText = await page.textContent('#delivery-vault-list');
  assert.ok(vaultText.includes('github:sorane-e2e'));
  assert.ok(vaultText.includes('IdP検証済'));

  assert.deepEqual(errors, []);
  console.log('E2E PASS: /spot/#delivery DID generation, alias resolve, and TOFU Vault persistence');
} finally {
  await browser.close();
  server.close();
  store.close();
}
