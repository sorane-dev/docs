// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import { createHash, createPublicKey, verify } from 'node:crypto';
import { mkdir, readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { chromium } from 'playwright-core';
import { wasmVersion } from './browser-test-version.mjs';
import { startLocalBrowserWorker } from './local-browser-worker.mjs';

const credential = (await readFile(new URL('../test/fixtures/structured-preview/training.sd-jwt', import.meta.url), 'utf8')).trim();
const modal = '#sorane-vc-import-modal';
const challenge = 'sorane Web VC browser fixture';
const artifacts = process.env.IBIS_HTML_ARTIFACTS;
const audience = 'https://verifier.example.invalid';
const nonce = 'web-vc-browser';
const requestPath = 'requests/web-vc.req.md';
const requestNote = `---
type: presentation-request
title: Browser verifier
x-sorane-presentation-request:
  version: 1
  request_id: web-vc
  client_id: ${audience}
  nonce: ${nonce}
  claims: [研修名]
---
`;

async function openImport(page) {
  await page.evaluate(() => window.ibisOfficeOpenCrossDeviceVcModal());
  await page.locator(`${modal} [data-qr-box] svg`).waitFor();
  const uri = new URL(await page.locator(`${modal} input[readonly]`).inputValue());
  assert.equal(uri.origin, new URL(page.url()).origin);
  assert.equal(uri.pathname, '/');
  assert.ok(uri.searchParams.get('nonce'));
  assert.equal(uri.searchParams.get('relay'), null);
  return uri;
}

async function encryptFromWallet(wallet, uri) {
  const encrypted = await wallet.evaluate(async ({ publicKey, credentialText }) => {
    const { encryptCrossDevicePayload } = await import('/sorane-webcrypto-vc.js');
    return encryptCrossDevicePayload(publicKey, credentialText);
  }, { publicKey: JSON.parse(uri.searchParams.get('epk')), credentialText: credential });
  const envelope = JSON.stringify(encrypted);
  assert.ok(!envelope.includes(credential), 'The envelope must contain ciphertext');
  return envelope;
}

async function pasteEnvelope(page, envelope) {
  await page.locator(`${modal} [data-payload]`).fill(envelope);
  await page.locator(`${modal} [data-import]`).click();
}

async function copyPresentation(page) {
  await page.bringToFront();
  const [issuerJwt] = credential.split('~');
  await page.evaluate(() => navigator.clipboard.writeText(''));
  // GPUI draws its controls on a canvas. These are their positions in the
  // fixed workspace viewport below, with a single credential and request.
  for (const [x, y] of [
    [19, 816],   // Form Assist
    [1128, 185], // Submit
    [1090, 422], // Imported credential
    [1060, 548], // Browser verifier request
    [1115, 660], // Match disclosures to the request
    [1070, 754], // Copy vp_token
  ]) {
    await page.mouse.click(x, y);
    await page.evaluate(() => new Promise((resolve) => {
      requestAnimationFrame(() => requestAnimationFrame(resolve));
    }));
  }
  return page.evaluate(async (prefix) => {
    const deadline = Date.now() + 10_000;
    do {
      const text = await navigator.clipboard.readText();
      if (text.startsWith(prefix)) return text;
      await new Promise((resolve) => setTimeout(resolve, 100));
    } while (Date.now() < deadline);
    throw new Error('Form Assist did not copy a presentation of the imported credential');
  }, `${issuerJwt}~`);
}

async function checkPresentationAndHolderKey(page, presentation) {
  const first = JSON.parse(await page.evaluate(() => window.ibisOfficeWebCryptoHolderInfo()));
  assert.equal(first.backend, 'webcrypto_indexeddb');
  assert.equal(first.extractable, false);
  assert.equal(first.publicJwk.d, undefined);
  const holderKey = { key: createPublicKey({ key: first.publicJwk, format: 'jwk' }), dsaEncoding: 'ieee-p1363' };

  const parts = presentation.split('~');
  assert.equal(parts.length, 3, 'The presentation must carry exactly one disclosure');
  const [issuer, disclosure, kbJwt] = parts;
  assert.equal(issuer, credential.split('~')[0]);
  const [, field, value] = JSON.parse(Buffer.from(disclosure, 'base64url'));
  assert.deepEqual([field, value], ['研修名', '安全研修（サンプル）']);
  assert.ok(credential.split('~').includes(disclosure), 'The original SD-JWT disclosure must be preserved');
  const [header, payload, kbSignature] = kbJwt.split('.');
  const kbClaims = JSON.parse(Buffer.from(payload, 'base64url'));
  assert.equal(kbClaims.aud, audience);
  assert.equal(kbClaims.nonce, nonce);
  assert.equal(kbClaims.sd_hash, createHash('sha256').update(`${issuer}~${disclosure}~`).digest('base64url'));
  assert.ok(verify('sha256', Buffer.from(`${header}.${payload}`), holderKey, Buffer.from(kbSignature, 'base64url')));

  // A fresh JS realm cannot see a key held solely in the module's memory.
  await page.reload({ waitUntil: 'domcontentloaded' });
  await page.waitForFunction(() => typeof window.ibisOfficeWebCryptoHolderInfo === 'function');
  const reloaded = JSON.parse(await page.evaluate(() => window.ibisOfficeWebCryptoHolderInfo()));
  assert.deepEqual(reloaded, first);
  const signature = await page.evaluate((input) => window.ibisOfficeWebCryptoSignHolder(input), challenge);
  assert.ok(verify(
    'sha256',
    Buffer.from(challenge),
    holderKey,
    Buffer.from(signature, 'base64url'),
  ));
}

const worker = await startLocalBrowserWorker();
let browser;
let page;
try {
  browser = await chromium.launch({
    ...(process.env.IBIS_CHROME_PATH ? { executablePath: process.env.IBIS_CHROME_PATH } : { channel: 'chrome' }),
    args: ['--disable-webgpu', '--enable-unsafe-swiftshader', '--use-angle=swiftshader', '--disable-gpu-sandbox'],
  });
  page = await browser.newPage({
    viewport: { width: 1260, height: 900 },
    permissions: ['clipboard-read', 'clipboard-write'],
    serviceWorkers: 'block',
  });
  page.setDefaultTimeout(20_000);
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await page.addInitScript((version) => {
    localStorage.setItem('ibisoffice-lang', 'ja');
    localStorage.setItem('ibisOffice.app.last-started-version', version);
    localStorage.setItem('ibisOffice.font-setup.checked-version', version);
    window.vcImports = [];
    window.addEventListener('sorane:vc-imported', (event) => window.vcImports.push(event.detail));
  }, wasmVersion);
  await page.goto(new URL('/?start=1', worker.url).href, { waitUntil: 'domcontentloaded' });
  const ready = await page.evaluateHandle(async () => (await import('/pkg/ibis_office_app.js')).local_file_ready);
  await page.waitForFunction((localFileReady) => !document.querySelector('#status')
    && document.querySelector('body > canvas') && localFileReady(), ready, { timeout: 120_000 });
  await ready.dispose();
  await page.evaluate(async ({ path, text }) => {
    const { set_web_vault_tree, hydrate_web_vault_file } = await import('/pkg/ibis_office_app.js');
    set_web_vault_tree('VC browser fixture', path);
    hydrate_web_vault_file(path, text);
  }, { path: requestPath, text: requestNote });

  const wallet = await browser.newPage({ isMobile: true, hasTouch: true, serviceWorkers: 'block' });
  const walletUrl = new URL('/vc-wallet-browser-fixture', worker.url).href;
  await wallet.route(walletUrl, (route) => route.fulfill({ contentType: 'text/html', body: '<!doctype html><title>Wallet fixture</title>' }));
  await wallet.goto(walletUrl, { waitUntil: 'domcontentloaded' });

  const cancelled = await openImport(page);
  const staleEnvelope = await encryptFromWallet(wallet, cancelled);
  await page.locator(modal).getByRole('button', { name: '閉じる', exact: true }).click();
  await page.locator(modal).waitFor({ state: 'detached' });

  // A fresh session can decrypt only the envelope addressed to its QR key.
  const active = await openImport(page);
  assert.notEqual(active.searchParams.get('vc_session'), cancelled.searchParams.get('vc_session'));
  await pasteEnvelope(page, staleEnvelope);
  await page.locator(`${modal} [data-status][style*="rgb(185, 28, 28)"]`).waitFor();
  assert.deepEqual(await page.evaluate(() => window.vcImports), []);
  await pasteEnvelope(page, await encryptFromWallet(wallet, active));
  await page.locator(modal).getByText('取り込み完了', { exact: false }).waitFor();
  await page.locator(modal).waitFor({ state: 'detached' });
  const imported = await page.evaluate(() => window.vcImports);
  assert.equal(imported.length, 1, 'Only the active session may import a credential');
  assert.match(imported[0].relPath, /^credentials\/mobile-.+\.sd-jwt$/);
  assert.equal(imported[0].credentialText, credential);

  const presentation = await copyPresentation(page);
  await checkPresentationAndHolderKey(page, presentation);
  assert.deepEqual(errors, [], 'Unexpected Web VC page errors');
  console.log('Web VC browser E2E passed: encrypted envelope import, stale session rejection, selective presentation and persisted holder key');
} catch (error) {
  if (artifacts && page) {
    await mkdir(artifacts, { recursive: true });
    await page.screenshot({ path: join(artifacts, 'web-vc.png'), timeout: 5_000 }).catch(() => {});
  }
  throw error;
} finally {
  try {
    await browser?.close();
  } finally {
    await worker.stop();
  }
}
