// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { strFromU8, strToU8, unzipSync, zipSync } from 'fflate';
import { chromium } from 'playwright-core';
import { wasmVersion } from './browser-test-version.mjs';

const root = process.env.IBIS_HTML_TEST_ROOT ?? 'http://127.0.0.1:8795';
const fontPath = /\/math-font\/STIXTwoMath-Regular\.[a-f\d]+\.otf$/;
const marp = [
  '---', 'marp: true', 'theme: dads', '---', '',
  '# Numerical model', '',
  'Inline math $E = mc^2$ and an update rule.', '',
  '$$', String.raw`\theta_{t+1} = \theta_t - \eta \nabla_\theta J(\theta_t)`, '$$', '',
].join('\n');
const docxParts = unzipSync(await readFile(new URL('../www/samples/sorane-welcome.docx', import.meta.url)));
const original = strFromU8(docxParts['word/document.xml']);
const equation = '<w:p><m:oMath><m:r><m:t>E = m</m:t></m:r>'
  + '<m:sSup><m:e><m:r><m:t>c</m:t></m:r></m:e>'
  + '<m:sup><m:r><m:t>2</m:t></m:r></m:sup></m:sSup></m:oMath></w:p>';
assert.match(original, /<w:body>[\s\S]*?<w:sectPr\b/);
docxParts['word/document.xml'] = strToU8(original.replace(/<w:body>[\s\S]*?(?=<w:sectPr\b)/, `<w:body>${equation}`));
const docx = Buffer.from(zipSync(docxParts));

const browser = await chromium.launch({
  executablePath: process.env.IBIS_CHROME_PATH ?? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  args: ['--disable-webgpu', '--enable-unsafe-swiftshader', '--use-angle=swiftshader', '--disable-gpu-sandbox'],
});
try {
  async function open({ name, body, contentType, font, screenshot }) {
    const page = await browser.newPage({ viewport: { width: 1280, height: 850 }, serviceWorkers: 'block', locale: 'ja-JP' });
    try {
      const errors = [];
      await page.addInitScript(version => {
        localStorage.setItem('ibisoffice-lang', 'ja');
        localStorage.setItem('ibisOffice.app.last-started-version', version);
        localStorage.setItem('ibisOffice.font-setup.checked-version', version);
        window.addEventListener('ibisoffice:open-error', event => { throw Error(JSON.stringify(event.detail)); });
      }, wasmVersion);
      page.on('pageerror', error => errors.push(error.message));
      const requests = [];
      page.on('request', request => {
        if (fontPath.test(request.url())) requests.push(request.url());
      });
      if (font === 'blocked') await page.route(fontPath, route => route.abort());
      const requestedDocument = `${root}/www/${name}`;
      await page.route(requestedDocument, route => route.fulfill({ contentType, body }));
      const documentRequest = page.waitForResponse(
        response => response.url() === requestedDocument && response.ok(), { timeout: 180_000 },
      );
      const fontResponse = font === 'loaded'
        ? page.waitForResponse(response => fontPath.test(response.url()) && response.ok(), { timeout: 180_000 })
        : null;
      await page.goto(`${root}/www/editor.html?${new URLSearchParams({ open: name })}`, { waitUntil: 'domcontentloaded' });
      await documentRequest;
      await page.waitForFunction(() => !document.querySelector('#status'), null, { timeout: 180_000 });
      await page.locator('canvas').first().waitFor({ state: 'visible', timeout: 180_000 });
      await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
      if (fontResponse) {
        const response = await fontResponse;
        assert.equal(new URL(response.url()).origin, new URL(root).origin);
        assert.equal((await response.body()).subarray(0, 4).toString(), 'OTTO');
      }
      if (font === 'unneeded') assert.deepEqual(requests, []);
      else if (font === 'loaded') assert.equal(requests.length, 1);
      else assert.ok(requests.length > 0);
      assert.deepEqual(errors, []);
      if (process.env.IBIS_HTML_ARTIFACTS) {
        await page.screenshot({ path: `${process.env.IBIS_HTML_ARTIFACTS}/math-${font}-${name}.png` });
      }
      if (screenshot) {
        // Only the slide preview's formula area, excluding the app and source editor.
        return await page.screenshot({ clip: { x: 834, y: 405, width: 403, height: 100 } });
      }
    } finally {
      await page.close();
    }
  }

  const markdown = 'text/markdown; charset=utf-8';
  await open({ name: 'plain.marp.md', body: '---\nmarp: true\n---\n\n# Plain slide\n', contentType: markdown, font: 'unneeded' });
  const slide = { name: 'formula.marp.md', body: marp, contentType: markdown, screenshot: true };
  const loaded = await open({ ...slide, font: 'loaded' });
  const blocked = await open({ ...slide, font: 'blocked' });
  assert.notDeepEqual(loaded, blocked, 'registering the bundled font changes the painted formula');
  await open({
    name: 'formula.docx',
    body: docx,
    contentType: 'application/vnd.openxmlformats-officedocument.wordprocessingml.document',
    font: 'loaded',
  });
  console.log('Bundled math font rendered Markdown slides and loaded for DOCX; plain slides made no font request');
} finally {
  await browser.close();
}
