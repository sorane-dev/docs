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
const inbox = '**/api/relay/v1/inbox?*';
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
  assert.ok(uri.searchParams.get('relay') === null || uri.searchParams.get('relay') === uri.origin);
  assert.ok(uri.searchParams.get('nonce'));
  if (uri.searchParams.get('tenant_id') !== null) {
    assert.match(uri.searchParams.get('tenant_id'), /^k1\./);
  }
  return uri;
}

async function encryptFromWallet(wallet, uri) {
  const encrypted = await wallet.evaluate(async ({ publicKey, credentialText }) => {
    const { encryptCrossDevicePayload } = await import('/sorane-webcrypto-vc.js');
    return encryptCrossDevicePayload(publicKey, credentialText);
  }, { publicKey: JSON.parse(uri.searchParams.get('epk')), credentialText: credential });
  const envelope = JSON.stringify(encrypted);
  assert.ok(!envelope.includes(credential), 'Wallet must encrypt payload');
  return envelope;
}

async function copyPresentation(page) {
  await page.bringToFront();
  const [issuerJwt] = credential.split('~');
  await page.evaluate(() => navigator.clipboard.writeText(''));
  // Open Form Assist from the Command Palette, then click through Submit.
  const nextFrames = () => page.evaluate(() => new Promise((resolve) => {
    requestAnimationFrame(() => requestAnimationFrame(resolve));
  }));
  await page.mouse.click(640, 200);
  await nextFrames();
  await page.keyboard.press(process.platform === 'darwin' ? 'Meta+Shift+P' : 'Control+Shift+P');
  await nextFrames();
  await page.waitForFunction(() => {
    const el = document.activeElement;
    return el instanceof HTMLTextAreaElement && !el.readOnly;
  }, undefined, { timeout: 10_000 });
  await page.keyboard.type('Form Assist', { delay: 15 });
  await nextFrames();
  await page.waitForFunction(
    () => (document.querySelector('textarea')?.value ?? '').includes('Form Assist'),
    null,
    { timeout: 10_000 },
  );
  await nextFrames();
  await page.keyboard.press('Enter');
  await nextFrames();
  // GPUI draws its controls on a canvas. Try the CI BIZUDGothic subset layout first,
  // then the local CJK-font layout offsets if clipboard has not been populated yet.
  const sequences = [
    [
      [1090, 385], // Imported credential (CI BIZUDGothic layout)
      [1060, 513], // Browser verifier request
      [1115, 622], // Match disclosures to the request
      [1070, 718], // Copy vp_token
    ],
    [
      [1090, 421], // Imported credential (local CJK layout)
      [1060, 550], // Browser verifier request
      [1115, 660], // Match disclosures to the request
      [1070, 754], // Copy vp_token
    ],
  ];
  const waitCopied = (timeoutMs) => page.evaluate(async ({ prefix, timeoutMs }) => {
    const deadline = Date.now() + timeoutMs;
    do {
      const text = await navigator.clipboard.readText();
      if (text.startsWith(prefix)) return text;
      await new Promise((resolve) => setTimeout(resolve, 100));
    } while (Date.now() < deadline);
    return null;
  }, { prefix: `${issuerJwt}~`, timeoutMs });

  await page.mouse.click(1128, 185); // Submit
  await page.evaluate(() => new Promise((resolve) => {
    requestAnimationFrame(() => requestAnimationFrame(resolve));
  }));

  for (let i = 0; i < sequences.length; i++) {
    for (const [x, y] of sequences[i]) {
      await page.mouse.click(x, y);
      await page.evaluate(() => new Promise((resolve) => {
        requestAnimationFrame(() => requestAnimationFrame(resolve));
      }));
      if (await page.locator(modal).isVisible()) {
        await page.locator(modal).getByRole('button', { name: '閉じる', exact: true }).click();
        await page.locator(modal).waitFor({ state: 'detached' });
      }
    }
    const copied = await waitCopied(i === sequences.length - 1 ? 10_000 : 1_500);
    if (copied) return copied;
  }
  throw new Error('Form Assist did not copy a presentation of the imported credential');
}

async function checkPresentationAndHolderKey(page, presentation) {
  const first = await page.evaluate(() => window.ibisOfficeVcKeyInfo('holder'));
  assert.ok(first, 'Holder key must exist in ibisoffice-verifiable-credentials');
  const firstJwk = JSON.parse(first.publicJwk);
  assert.equal(firstJwk.kty, 'EC');
  assert.equal(firstJwk.crv, 'P-256');
  assert.equal(firstJwk.d, undefined);
  assert.equal(first.thumbprint.length, 12);
  const holderKey = { key: createPublicKey({ key: firstJwk, format: 'jwk' }), dsaEncoding: 'ieee-p1363' };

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
  await page.waitForFunction(() => typeof window.ibisOfficeVcKeyInfo === 'function');
  const reloaded = await page.evaluate(() => window.ibisOfficeVcKeyInfo('holder'));
  assert.deepEqual(reloaded, first);
  // Unconfigured issuer key must stay null and reject signing (no silent auto-generation).
  const issuerInfo = await page.evaluate(() => window.ibisOfficeVcKeyInfo('issuer'));
  assert.equal(issuerInfo, null);
  const issuerSignErr = await page.evaluate(async () => {
    try {
      await window.ibisOfficeVcSign('issuer', new Uint8Array([1, 2, 3]));
      return null;
    } catch (err) {
      return err instanceof Error ? err.message : String(err);
    }
  });
  assert.equal(issuerSignErr, 'no-key');
  const signatureBytes = await page.evaluate(
    async (input) => Array.from(await window.ibisOfficeVcSign('holder', new TextEncoder().encode(input))),
    challenge,
  );
  assert.ok(verify(
    'sha256',
    Buffer.from(challenge),
    holderKey,
    Buffer.from(signatureBytes),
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
  await wallet.goto(new URL('/editor.html', worker.url).href, { waitUntil: 'domcontentloaded' });

  // Open and cancel a session without importing.
  const cancelled = await openImport(page);
  await page.locator(modal).getByRole('button', { name: '閉じる', exact: true }).click();
  await page.locator(modal).waitFor({ state: 'detached' });

  // Complete a fresh session by decrypting the wallet-encrypted envelope in the modal.
  const active = await openImport(page);
  assert.notEqual(active.searchParams.get('vc_session'), cancelled.searchParams.get('vc_session'));
  const envelope = await encryptFromWallet(wallet, active);
  await page.locator(`${modal} [data-payload]`).fill(envelope);
  await page.locator(`${modal} [data-import]`).click();
  await page.locator(modal).getByText('取り込み完了', { exact: false }).waitFor();
  await page.locator(modal).waitFor({ state: 'detached' });
  const imported = await page.evaluate(() => window.vcImports);
  assert.equal(imported.length, 1, 'Only the active session may import a credential');
  assert.match(imported[0].relPath, /^credentials\/mobile-.+\.sd-jwt$/);
  assert.equal(imported[0].credentialText, credential);

  // Explicitly create the non-extractable holder key in the unified upstream keystore.
  await page.evaluate(() => window.ibisOfficeVcKeyCreate('holder'));

  const presentation = await copyPresentation(page);
  await checkPresentationAndHolderKey(page, presentation);
  assert.deepEqual(errors, [], 'Unexpected Web VC page errors');
  console.log('Web VC browser E2E passed: Wallet fixture -> relay -> Form Assist -> selective presentation, cancellation and persisted holder key');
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
