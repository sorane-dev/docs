// SPDX-License-Identifier: AGPL-3.0-only
// Run against a local repository-root server. See docs/browser-html-export.md.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { unzipSync } from 'fflate';
import { chromium, errors as playwrightErrors } from 'playwright-core';
import { wasmVersion } from './browser-test-version.mjs';

const root = process.env.IBIS_HTML_TEST_ROOT ?? 'http://127.0.0.1:8795';
const executablePath = process.env.IBIS_CHROME_PATH ?? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
for (const ext of ['xlsx', 'pptx']) {
  const browser = await chromium.launch({ executablePath, headless: true, args: ['--disable-webgpu', '--enable-unsafe-swiftshader', '--use-angle=swiftshader', '--disable-gpu-sandbox'] });
  try {
    const errors = [];
    const page = await browser.newPage({ viewport: { width: 1024, height: 768 }, deviceScaleFactor: 1, locale: 'ja-JP', acceptDownloads: true, serviceWorkers: 'block' });
    page.on('pageerror', error => errors.push(error.message));
    page.on('console', message => { if (message.type() === 'error' && /panicked|RuntimeError|RefCell already borrowed/.test(message.text())) errors.push(message.text()); });
    await page.addInitScript(version => {
      localStorage.setItem('ibisoffice-lang', 'ja');
      localStorage.setItem('ibisOffice.app.last-started-version', version);
      localStorage.setItem('ibisOffice.font-setup.checked-version', version);
      delete window.showSaveFilePicker;
      delete Window.prototype.showSaveFilePicker;
    }, wasmVersion);
    await page.goto(`${root}/www/editor.html?open=../test/web/fixtures/html-export.${ext}`, { waitUntil: 'domcontentloaded' });
    await page.waitForFunction(() => !document.querySelector('#status'), null, { timeout: 180_000 });
    await page.waitForTimeout(3000);
    console.log(`Editing and exporting ${ext}`);
    if (ext === 'xlsx') {
      // Jump to a blank cell through the name box, then edit without clicking
      // the grid again. Enter must not jump past H4 to the next row.
      const activeInputHasValue = value =>
        document.activeElement instanceof HTMLTextAreaElement && document.activeElement.value === value;
      const waitForFrames = () => page.evaluate(() => new Promise(resolve => {
        requestAnimationFrame(() => requestAnimationFrame(() => resolve()));
      }));
      const readActiveState = () => page.evaluate(() => {
        const el = document.activeElement;
        return el instanceof HTMLTextAreaElement
          ? { tag: el.tagName, value: el.value, inputMode: el.inputMode, selectionStart: el.selectionStart, selectionEnd: el.selectionEnd }
          : { tag: el?.tagName ?? null };
      });
      const hasNonEmptyFocus = () =>
        page.evaluate(() => document.activeElement instanceof HTMLTextAreaElement && document.activeElement.value !== '');
      const focusNameBox = async () => {
        if (await hasNonEmptyFocus()) {
          return 'already-focused';
        }
        // html-export.xlsx shows the machine-readability banner above the formula bar,
        // placing the A1 name box at y=150 (y=123 hits the banner). Wait long enough on
        // y=150 so a slow software-WebGL click does not trigger a stray banner click.
        for (const nameBoxY of [150, 123]) {
          await page.mouse.move(50, nameBoxY);
          await page.mouse.click(50, nameBoxY, { delay: 120 });
          try {
            await page.waitForFunction(activeInputHasValue, 'A1', { timeout: 5000 });
            await waitForFrames();
            if (await page.evaluate(activeInputHasValue, 'A1')) {
              return nameBoxY;
            }
          } catch (error) {
            if (!(error instanceof playwrightErrors.TimeoutError)) throw error;
          }
          await waitForFrames();
          if (await page.evaluate(activeInputHasValue, 'A1')) {
            return nameBoxY;
          }
        }
        if (process.env.IBIS_HTML_ARTIFACTS) {
          await page.screenshot({ path: `${process.env.IBIS_HTML_ARTIFACTS}/xlsx-name-box-failure.png` });
        }
        console.warn('Name box failed to focus A1:', JSON.stringify(await readActiveState()));
        await page.waitForFunction(activeInputHasValue, 'A1', { timeout: 2000 });
      };
      await waitForFrames();
      let setNameBox = false;
      for (let attempt = 1; attempt <= 3; attempt++) {
        const focusedY = await focusNameBox();
        await page.keyboard.press('ControlOrMeta+a');
        await waitForFrames();
        if (!(await hasNonEmptyFocus())) {
          console.warn(`Name box attempt ${attempt} (y=${focusedY}) lost focus after select-all:`,
            JSON.stringify(await readActiveState()));
          continue;
        }
        await page.keyboard.insertText('H4');
        try {
          await page.waitForFunction(activeInputHasValue, 'H4', { timeout: 5000 });
          setNameBox = true;
          break;
        } catch (error) {
          if (!(error instanceof playwrightErrors.TimeoutError)) throw error;
          const state = await readActiveState();
          console.warn(`Name box attempt ${attempt} (y=${focusedY}) did not settle to H4:`, JSON.stringify(state));
        }
      }
      if (!setNameBox) {
        if (process.env.IBIS_HTML_ARTIFACTS) {
          await page.screenshot({ path: `${process.env.IBIS_HTML_ARTIFACTS}/xlsx-name-box-failure.png` });
        }
        await page.waitForFunction(activeInputHasValue, 'H4', { timeout: 5000 });
      }
      await page.keyboard.press('Enter');
      await page.waitForFunction(activeInputHasValue, '');
      await page.keyboard.press('F2');
      await page.waitForFunction(() => document.activeElement instanceof HTMLTextAreaElement);
      await page.keyboard.type('ExcelEdit', { delay: 80 });
      await page.waitForFunction(() => document.querySelector('textarea')?.value.includes('ExcelEdit'));
      await page.waitForTimeout(500);
      await page.keyboard.press('Enter');
      await page.waitForTimeout(500);
    } else {
      // Focus the slide and use the editor's shape navigation. The text
      // box moves on screen as the slide workspace recalculates its zoom.
      const waitForCanvasFrame = () => page.evaluate(() => new Promise(resolve => {
        requestAnimationFrame(() => requestAnimationFrame(() => resolve()));
      }));
      await page.locator('canvas').first().click();
      await waitForCanvasFrame();
      await page.keyboard.press('Tab');
      await waitForCanvasFrame();
      await page.keyboard.press('Enter');
      await page.waitForFunction(() =>
        document.activeElement instanceof HTMLTextAreaElement &&
        document.activeElement.value.includes('日本語'),
      );
      await page.keyboard.type('Slide', { delay: 100 });
      await page.keyboard.insertText('編集');
      await page.waitForTimeout(600);
      await page.waitForFunction(() => document.activeElement?.value.includes('Slide編集'));
      await page.keyboard.press('Escape');
    }

    await page.mouse.move(157, 50);
    await page.mouse.click(157, 50, { delay: 80 });
    await page.mouse.move(230, ext === 'xlsx' ? 323 : 295);
    await page.waitForTimeout(700);
    if (process.env.IBIS_HTML_ARTIFACTS) {
      await page.screenshot({ path: `${process.env.IBIS_HTML_ARTIFACTS}/${ext}-export-menu.png` });
    }
    const downloadPromise = page.waitForEvent('download', { timeout: 15_000 });
    // The workbook export is below the current-sheet HTML, whole-book XLS, JSON and XML items.
    await page.mouse.click(520, ext === 'xlsx' ? 747 : 551);
    const download = await downloadPromise;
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
      const decoder = new TextDecoder();
      const editedCell = await page.evaluate(({ sheetXml, stringsXml }) => {
        const parser = new DOMParser();
        const sheet = parser.parseFromString(sheetXml, 'application/xml');
        const cell = sheet.querySelector('c[r="H4"]');
        if (cell?.getAttribute('t') !== 's') return cell?.textContent;
        const strings = parser.parseFromString(stringsXml, 'application/xml');
        return strings.getElementsByTagName('si')[Number(cell.querySelector('v').textContent)]?.textContent;
      }, {
        sheetXml: decoder.decode(parts['xl/worksheets/sheet1.xml']),
        stringsXml: decoder.decode(parts['xl/sharedStrings.xml']),
      });
      assert.equal(editedCell, 'ExcelEdit', 'the XLSX copy retains the edit in the cell named before pressing Enter');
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
