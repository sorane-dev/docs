// SPDX-License-Identifier: AGPL-3.0-only
// Run against a local Web build. See docs/browser-html-export.md.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { chromium } from 'playwright-core';
import { wasmVersion } from './browser-test-version.mjs';

const url = process.env.IBIS_HTML_TEST_URL ?? 'http://127.0.0.1:8794/editor.html?open=./samples/sorane-welcome.docx';
const executablePath = process.env.IBIS_CHROME_PATH ?? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const browser = await chromium.launch({ executablePath, headless: true, args: ['--disable-webgpu', '--enable-unsafe-swiftshader', '--use-angle=swiftshader', '--disable-gpu-sandbox'] });
try {
  const page = await browser.newPage({ viewport: { width: 1024, height: 768 }, deviceScaleFactor: 1, locale: 'ja-JP', acceptDownloads: true });
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  page.on('console', message => {
    if (message.type() === 'error' && /panicked|RuntimeError|RefCell already borrowed/.test(message.text())) errors.push(message.text());
  });
  await page.addInitScript(version => {
    localStorage.setItem('ibisoffice-lang', 'ja');
    localStorage.setItem('ibisOffice.app.last-started-version', version);
    localStorage.setItem('ibisOffice.font-setup.checked-version', version);
    window.__ibisBlobTypes = [];
    const create = URL.createObjectURL.bind(URL);
    URL.createObjectURL = blob => { window.__ibisBlobTypes.push(blob.type); return create(blob); };
  }, wasmVersion);
  await page.goto(url);
  await page.waitForFunction(() => !document.querySelector('#status'), null, { timeout: 180_000 });
  await page.waitForTimeout(3000);
  // Wait for the editor's text input to pick up the title before typing.
  for (const [x, y] of [[260, 278], [265, 287], [290, 294]]) {
    await page.mouse.click(x, y, { delay: 80 });
    await page.waitForTimeout(500);
    if ((await page.locator('textarea').inputValue()).includes('へようこそ')) break;
  }
  await page.waitForFunction(() => document.activeElement?.value.includes('へようこそ'));
  await page.keyboard.insertText('HTML<&検証');
  await page.waitForTimeout(500);
  assert((await page.locator('textarea').inputValue()).includes('HTML<&検証'), 'test edit must reach the editor');

  await page.mouse.move(157, 50);
  await page.mouse.click(157, 50, { delay: 80 }); // File
  await page.mouse.move(230, 295); // Export submenu
  await page.waitForTimeout(700);
  if (process.env.IBIS_HTML_ARTIFACTS) {
    await page.screenshot({ path: `${process.env.IBIS_HTML_ARTIFACTS}/docx-export-menu.png` });
  }
  const downloadPromise = page.waitForEvent('download', { timeout: 15_000 });
  await page.mouse.click(520, 495); // Web page (.html)
  const download = await downloadPromise;
  assert.equal(download.suggestedFilename(), 'sorane-welcome.html');
  assert.equal(await download.failure(), null);
  const html = await readFile(await download.path(), 'utf8');
  assert(html.startsWith('<!DOCTYPE html>'), 'download must be HTML');
  assert(html.includes('name=\"viewport\"'), 'HTML must adapt to the device viewport');
  assert(html.includes('HTML&lt;&amp;検証'), 'download must contain the escaped edit');
  assert(html.includes('Docs は ibisOffice') && html.includes('<table>'), 'document text and table must be present');
  assert((await page.evaluate(() => window.__ibisBlobTypes)).includes('text/html;charset=utf-8'), 'HTML must use an HTML MIME type');
  await page.context().close();
  const preview = await browser.newPage({ viewport: { width: 390, height: 844 }, deviceScaleFactor: 1, isMobile: true, hasTouch: true });
  await preview.setContent(html);
  assert((await preview.locator('body').innerText()).includes('HTML<&検証'), 'the downloaded HTML must render the edit as text');
  assert.equal(await preview.locator('table').count(), 1, 'the downloaded table must render');
  assert(await preview.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth), 'the sample HTML must fit the phone viewport');
  assert.deepEqual(errors, []);
  console.log('PASS: browser downloads edited Word content as HTML');
} finally {
  await browser.close();
}
