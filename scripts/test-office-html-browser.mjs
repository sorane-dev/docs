// SPDX-License-Identifier: AGPL-3.0-only
// Run against a local repository-root server. See docs/browser-html-export.md.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { unzipSync } from 'fflate';
import { chromium } from 'playwright-core';
import { wasmVersion } from './browser-test-version.mjs';

const root = process.env.IBIS_HTML_TEST_ROOT ?? 'http://127.0.0.1:8795';
const executablePath = process.env.IBIS_CHROME_PATH ?? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
for (const ext of ['xlsx', 'pptx']) {
  const browser = await chromium.launch({ executablePath, headless: true, args: ['--enable-unsafe-webgpu', '--use-angle=swiftshader', '--disable-gpu-sandbox'] });
  try {
    const errors = [];
    const page = await browser.newPage({ viewport: { width: 1024, height: 768 }, deviceScaleFactor: 1, acceptDownloads: true });
    page.on('pageerror', error => errors.push(error.message));
    page.on('console', message => { if (message.type() === 'error' && /panicked|RuntimeError|RefCell already borrowed/.test(message.text())) errors.push(message.text()); });
    await page.addInitScript(version => {
      localStorage.setItem('ibisoffice-lang', 'ja');
      localStorage.setItem('ibisOffice.app.last-started-version', version);
      localStorage.setItem('ibisOffice.font-setup.checked-version', version);
      delete window.showSaveFilePicker;
      delete Window.prototype.showSaveFilePicker;
    }, wasmVersion);
    await page.goto(`${root}/www/editor.html?open=../test/web/fixtures/html-export.${ext}`);
    await page.waitForFunction(() => !document.querySelector('#status'), null, { timeout: 180_000 });
    await page.waitForTimeout(3000);
    console.log(`Editing and exporting ${ext}`);
    if (ext === 'xlsx') {
      await page.mouse.click(70, 194);
      await page.keyboard.press('F2');
      await page.waitForFunction(() => document.activeElement instanceof HTMLTextAreaElement);
      await page.keyboard.type('ExcelEdit', { delay: 80 });
      await page.waitForFunction(() => document.querySelector('textarea')?.value.includes('ExcelEdit'));
      await page.waitForTimeout(500);
      await page.keyboard.press('Enter');
      await page.waitForTimeout(500);
    } else {
      // Give the canvas a frame to select the shape before entering text mode.
      await page.mouse.click(470, 196);
      await page.waitForTimeout(800);
      await page.mouse.dblclick(470, 196, { delay: 90 });
      await page.waitForFunction(() => document.activeElement instanceof HTMLTextAreaElement);
      await page.waitForTimeout(500);
      await page.keyboard.insertText('Slide編集');
      await page.waitForFunction(() => document.querySelector('textarea')?.value.includes('Slide編集'));
    }

    // Search for the full command label to select the workbook export in Excel.
    const exportLabel = ext === 'xlsx' ? 'Web ページ (.html)' : 'Web ページ（.html）';
    await page.keyboard.press('Alt+/');
    await page.waitForFunction(() => document.activeElement instanceof HTMLTextAreaElement && document.activeElement.value === '');
    await page.mouse.click(60, 120, { delay: 80 }); // Focus the command search input.
    await page.waitForTimeout(250);
    await page.keyboard.insertText(exportLabel);
    await page.waitForFunction(label => document.activeElement?.value === label, exportLabel);
    if (process.env.IBIS_HTML_ARTIFACTS) {
      await page.screenshot({ path: `${process.env.IBIS_HTML_ARTIFACTS}/${ext}-export-menu.png` });
    }
    const [download] = await Promise.all([
      page.waitForEvent('download', { timeout: 15_000 }),
      page.keyboard.press('Enter'),
    ]);
    assert.equal(download.suggestedFilename(), 'html-export.html');
    assert.equal(await download.failure(), null);
    const html = await readFile(await download.path(), 'utf8');
    assert(html.startsWith('<!DOCTYPE html>'));
    if (ext === 'xlsx') {
      assert(html.includes('ExcelEdit') && html.includes('Second sheet'));
      assert(html.includes('colspan="2"') && html.includes('123.5'));
      assert(!html.includes('hidden sheet secret') && !html.includes('hidden row secret') && !html.includes('hidden column secret'));
    } else {
      assert(html.includes('Slide編集') && html.includes('Third slide'));
      assert(html.includes('data:image/png;base64,') && html.includes('Cell A') && html.includes('Cell B'));
      assert(!html.includes('hidden slide secret'));
    }
    if (ext === 'xlsx') {
      // An editable ?open= link must retain the workbook package for Save As.
      const saved = page.waitForEvent('download', { timeout: 15_000 });
      await page.keyboard.press('ControlOrMeta+Shift+s');
      const workbook = await saved;
      assert.equal(workbook.suggestedFilename(), 'html-export.xlsx');
      assert.equal(await workbook.failure(), null);
      const parts = unzipSync(await readFile(await workbook.path()));
      assert.ok(parts['xl/workbook.xml'] && parts['xl/worksheets/sheet2.xml']);
      const cellXml = ['xl/worksheets/sheet1.xml', 'xl/sharedStrings.xml']
        .map(name => new TextDecoder().decode(parts[name])).join('');
      assert.ok(cellXml.includes('ExcelEdit'), 'the XLSX copy contains the edit made through the link');
    }
    assert.deepEqual(errors, []);
    await page.close();
    const preview = await browser.newPage({ viewport: { width: 390, height: 844 }, deviceScaleFactor: 1, isMobile: true, hasTouch: true });
    await preview.setContent(html);
    assert((await preview.locator('body').innerText()).includes(ext === 'xlsx' ? 'ExcelEdit' : 'Slide編集'));
    if (ext === 'pptx') {
      assert.equal(await preview.locator('.slide').count(), 2);
      assert(await preview.evaluate(async () => {
        const shapes = document.querySelectorAll('.slide *');
        for (const shape of shapes) {
          const image = getComputedStyle(shape).backgroundImage;
          const png = image.match(/^url\("?(data:image\/png;base64,[^\")]+)"?\)$/)?.[1];
          if (png) {
            const probe = new Image();
            probe.src = png;
            await probe.decode();
            return probe.naturalWidth > 0;
          }
        }
        return false;
      }), 'the exported image layer must decode in the browser');
    } else {
      assert.equal(await preview.locator('table').count(), 2);
    }
    if (process.env.IBIS_HTML_ARTIFACTS) await preview.screenshot({ path: `${process.env.IBIS_HTML_ARTIFACTS}/${ext}-output.png`, fullPage: true });
    await preview.close();
    console.log(`PASS: ${ext} edited HTML download and mobile rendering`);
  } finally { await browser.close(); }
}
