// SPDX-License-Identifier: AGPL-3.0-only
// Real Chromium E2E test for Sorane Spot:
// QR/URL issuance -> mobile form entry (name, birth_date, phone) -> COSE submit ->
// reception inbox decrypt -> .sheet.md roster workbook export.

import assert from 'node:assert/strict';
import { existsSync, readdirSync } from 'node:fs';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { extname, join, resolve } from 'node:path';
import { chromium } from 'playwright-core';
import { createMemoryRelayStore, dispatchSpotRelay } from '../worker/spot-relay.js';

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

function findBrowserExecutable() {
  const envPath = process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH || process.env.IBIS_CHROME_PATH;
  if (envPath && existsSync(envPath)) return envPath;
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

const store = createMemoryRelayStore();

const server = createServer(async (req, res) => {
  const urlPath = (req.url || '/').split('?')[0];
  if (urlPath.startsWith('/api/relay/v1/')) {
    const chunks = [];
    for await (const c of req) chunks.push(c);
    const body = chunks.length > 0 ? Buffer.concat(chunks) : undefined;
    const webReq = new Request(`http://127.0.0.1${req.url}`, {
      method: req.method,
      headers: req.headers,
      body,
    });
    const webRes = await dispatchSpotRelay(webReq, {}, store);
    if (webRes) {
      res.writeHead(webRes.status, Object.fromEntries(webRes.headers.entries()));
      res.end(Buffer.from(await webRes.arrayBuffer()));
      return;
    }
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
    res.writeHead(404).end('Not found');
  }
});

await new Promise((r) => server.listen(0, '127.0.0.1', r));
const { port } = server.address();
const baseUrl = `http://127.0.0.1:${port}`;

const executablePath = findBrowserExecutable();
const browser = await chromium.launch({
  headless: true,
  args: ['--no-sandbox', '--disable-dev-shm-usage', '--disable-gpu'],
  ...(executablePath ? { executablePath } : {}),
});

try {
  // 1. Organizer issues tenant keys, shareable ?mz= URL, and display QR.
  const orgContext = await browser.newContext({ acceptDownloads: true });
  const orgPage = await orgContext.newPage();
  const errors = [];
  orgPage.on('pageerror', (e) => errors.push(e.message));

  await orgPage.goto(`${baseUrl}/spot/`, { waitUntil: 'networkidle' });
  await orgPage.click('#tab-setup');
  await orgPage.fill('#setup-tenant', 'テスト避難所');
  await orgPage.click('#btn-issue-tenant');

  await orgPage.waitForSelector('#setup-output:not(.hidden)');
  await orgPage.waitForSelector('#setup-share-qr svg');
  const shareUrl = await orgPage.inputValue('#setup-share-url');
  assert.ok(shareUrl.includes('?mz='), `Expected ?mz= in shareUrl, got ${shareUrl}`);

  const [receiverDownload] = await Promise.all([
    orgPage.waitForEvent('download'),
    orgPage.click('#btn-download-receiver'),
  ]);
  const receiverPath = await receiverDownload.path();
  assert.ok(receiverPath, 'receiver.json download failed');

  // 2. Attendee opens the QR/URL on a mobile viewport and submits name, birth_date, phone.
  const mobileContext = await browser.newContext({
    viewport: { width: 390, height: 844 },
    isMobile: true,
    hasTouch: true,
  });
  const mobilePage = await mobileContext.newPage();
  mobilePage.on('pageerror', (e) => errors.push(e.message));

  await mobilePage.goto(shareUrl, { waitUntil: 'networkidle' });
  assert.equal(await mobilePage.getAttribute('#spot-form', 'autocomplete'), 'on');
  assert.equal(await mobilePage.getAttribute('#field-name', 'autocomplete'), 'name');
  assert.equal(await mobilePage.getAttribute('#field-birth_date', 'type'), 'date');
  assert.equal(await mobilePage.getAttribute('#field-birth_date', 'autocomplete'), 'bday');
  assert.equal(await mobilePage.getAttribute('#field-phone', 'type'), 'tel');
  assert.equal(await mobilePage.getAttribute('#field-phone', 'autocomplete'), 'tel');
  assert.equal(await mobilePage.getAttribute('#field-phone', 'inputmode'), 'tel');
  assert.equal(await mobilePage.getAttribute('#field-address', 'autocomplete'), 'street-address');
  const labelCounts = await mobilePage.evaluate(() =>
    ['field-name', 'field-birth_date', 'field-phone', 'field-address'].map(
      (id) => document.getElementById(id)?.labels?.length ?? 0,
    ),
  );
  assert.deepEqual(labelCounts, [1, 1, 1, 1]);

  await mobilePage.fill('#field-name', '山田 太郎');
  await mobilePage.fill('#field-birth_date', '1985-04-12');
  await mobilePage.fill('#field-phone', '090-1234-5678');
  await mobilePage.fill('#field-address', '東京都千代田区霞が関1-1-1');
  await mobilePage.fill('#field-shelter', '第一小学校');
  await mobilePage.click('#spot-form button[type="submit"]');

  await mobilePage.waitForFunction(() => {
    const el = document.getElementById('submit-status');
    return el && el.textContent && el.textContent.includes('提出完了');
  });
  await mobilePage.waitForSelector('#queue-list svg');

  // 3. Receptionist opens the same manifest URL, loads receiver.json, fetches inbox, and exports .sheet.md.
  const rxContext = await browser.newContext({ acceptDownloads: true });
  const rxPage = await rxContext.newPage();
  rxPage.on('pageerror', (e) => errors.push(e.message));

  await rxPage.goto(shareUrl, { waitUntil: 'networkidle' });
  await rxPage.click('#tab-receive');
  await rxPage.setInputFiles('#receiver-bundle-file', receiverPath);
  await rxPage.click('#btn-fetch-inbox');

  await rxPage.waitForSelector('#inbox-list table tbody tr');
  const rowText = await rxPage.textContent('#inbox-list table tbody');
  assert.ok(rowText?.includes('山田 太郎'), `Missing name in roster table: ${rowText}`);
  assert.ok(rowText?.includes('1985-04-12'), `Missing birth_date in roster table: ${rowText}`);
  assert.ok(rowText?.includes('090-1234-5678'), `Missing phone in roster table: ${rowText}`);
  assert.ok(rowText?.includes('第一小学校'), `Missing shelter in roster table: ${rowText}`);

  const [sheetDownload] = await Promise.all([
    rxPage.waitForEvent('download'),
    rxPage.click('#btn-download-sheet-md'),
  ]);
  const sheetPath = await sheetDownload.path();
  const sheetMd = await readFile(sheetPath, 'utf8');
  assert.ok(sheetMd.includes('<!-- ibis-sheet: Raw -->'));
  assert.ok(sheetMd.includes('<!-- ibis-sheet: 一覧 -->'));
  assert.ok(sheetMd.includes('=SORANE.JSONTABLE('));
  assert.ok(sheetMd.includes('090-1234-5678'));
  assert.ok(sheetMd.includes('山田 太郎'));

  assert.deepEqual(errors, [], `Unexpected page errors: ${errors.join('; ')}`);
  console.log('Spot roster browser E2E passed: QR -> mobile form -> COSE relay -> roster .sheet.md');
} finally {
  await browser.close();
  server.close();
}
