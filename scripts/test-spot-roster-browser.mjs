// SPDX-License-Identifier: AGPL-3.0-only
// Real Chromium E2E test for Sorane Spot:
// QR/URL issuance -> mobile form entry (name, birth_date, phone) -> COSE submit ->
// reception inbox decrypt -> .sheet.md roster workbook export.

import assert from 'node:assert/strict';
import { existsSync, readdirSync } from 'node:fs';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { chromium } from 'playwright-core';
import { startLocalBrowserWorker } from './local-browser-worker.mjs';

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

const persist = await mkdtemp(join(tmpdir(), 'sorane-spot-e2e-'));
let worker;
let browser;
try {
  worker = await startLocalBrowserWorker({ persist });
  const baseUrl = worker.url.origin;
  const submitUrl = `${baseUrl}/api/relay/v1/submit`;
  const executablePath = findBrowserExecutable();
  browser = await chromium.launch({
    headless: true,
    args: ['--no-sandbox', '--disable-dev-shm-usage', '--disable-gpu'],
    ...(executablePath ? { executablePath } : {}),
  });

  // 1. Organizer issues tenant keys, shareable ?mz= URL, and display QR.
  const orgContext = await browser.newContext({ acceptDownloads: true, serviceWorkers: 'block' });
  orgContext.setDefaultTimeout(15_000);
  const orgPage = await orgContext.newPage();
  const errors = [];
  orgPage.on('pageerror', (e) => errors.push(e.message));

  await orgPage.goto(`${baseUrl}/spot/`, { waitUntil: 'domcontentloaded' });
  await orgPage.click('#tab-setup');
  await orgPage.fill('#setup-tenant', 'テスト避難所');
  await orgPage.click('#btn-issue-tenant');

  await orgPage.waitForSelector('#setup-output:not(.hidden)');
  await orgPage.waitForSelector('#setup-share-qr svg');
  const shareUrl = await orgPage.inputValue('#setup-share-url');
  assert.equal(new URL(shareUrl).origin, baseUrl);
  assert.ok(new URL(shareUrl).searchParams.get('mz'), 'Missing compressed manifest in share URL');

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
    serviceWorkers: 'block',
  });
  mobileContext.setDefaultTimeout(15_000);
  const mobilePage = await mobileContext.newPage();
  mobilePage.on('pageerror', (e) => errors.push(e.message));

  await mobilePage.goto(shareUrl, { waitUntil: 'domcontentloaded' });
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
  // The relay commits the envelope, but the attendee loses the acknowledgment.
  let firstSubmit;
  await mobilePage.route(submitUrl, async (route) => {
    const response = await route.fetch({ timeout: 10_000 });
    firstSubmit = {
      status: response.status(),
      body: await response.json(),
      request: route.request().postDataJSON(),
    };
    await route.abort('connectionreset');
  }, { times: 1 });
  await mobilePage.click('#spot-form button[type="submit"]');
  await mobilePage.getByText('オフライン待機中', { exact: false }).waitFor();
  await mobilePage.waitForSelector('#queue-list svg');
  const [envelope] = firstSubmit.request.items;
  assert.equal(firstSubmit.request.items.length, 1);
  assert.match(envelope.envelope, /^spot1:/);
  assert.equal(firstSubmit.status, 200);
  assert.deepEqual(firstSubmit.body.accepted, [envelope.envelope_id]);
  assert.deepEqual(firstSubmit.body.duplicates, []);

  // Load the persisted mobile queue and retry against a new Worker process.
  const port = Number(worker.url.port);
  await worker.stop();
  worker = undefined;
  worker = await startLocalBrowserWorker({ persist, port });
  await mobilePage.reload({ waitUntil: 'domcontentloaded' });
  await mobilePage.locator('#queue-list').getByText('未送信（待機中）').waitFor();
  let retrySubmit;
  await mobilePage.route(submitUrl, async (route) => {
    const response = await route.fetch({ timeout: 10_000 });
    retrySubmit = {
      status: response.status(),
      body: await response.json(),
      request: route.request().postDataJSON(),
    };
    await route.fulfill({ response });
  }, { times: 1 });
  await mobilePage.click('#btn-flush');
  await mobilePage.locator('#queue-list').getByText('送信済み', { exact: true }).waitFor();
  assert.equal(retrySubmit.status, 200);
  assert.deepEqual(retrySubmit.request, firstSubmit.request);
  assert.deepEqual(retrySubmit.body.accepted, []);
  assert.deepEqual(retrySubmit.body.duplicates, [envelope.envelope_id]);

  // 3. Receptionist opens the same manifest URL, loads receiver.json, fetches inbox, and exports .sheet.md.
  const rxContext = await browser.newContext({ acceptDownloads: true, serviceWorkers: 'block' });
  rxContext.setDefaultTimeout(15_000);
  const rxPage = await rxContext.newPage();
  rxPage.on('pageerror', (e) => errors.push(e.message));

  await rxPage.goto(shareUrl, { waitUntil: 'domcontentloaded' });
  await rxPage.click('#tab-receive');
  await rxPage.setInputFiles('#receiver-bundle-file', receiverPath);
  await rxPage.waitForFunction((tenantId) =>
    localStorage.getItem(`sorane.spot.signing-key.${tenantId}`) !== null, firstSubmit.request.tenant_id);
  const [inbox] = await Promise.all([
    rxPage.waitForResponse((response) => new URL(response.url()).pathname === '/api/relay/v1/inbox'),
    rxPage.click('#btn-fetch-inbox'),
  ]);
  assert.equal(inbox.status(), 200);
  const { items } = await inbox.json();
  assert.equal(items.length, 1);
  assert.equal(items[0].envelope_id, envelope.envelope_id);
  assert.equal(items[0].envelope, envelope.envelope);

  await rxPage.waitForSelector('#inbox-list table tbody tr');
  assert.equal(await rxPage.locator('#inbox-list table tbody tr').count(), 1);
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
  console.log('Spot roster browser E2E passed: QR -> mobile form -> Durable Object restart and retry -> roster .sheet.md');
} finally {
  try {
    await browser?.close();
  } finally {
    try {
      await worker?.stop();
    } finally {
      await rm(persist, { recursive: true, force: true });
    }
  }
}
