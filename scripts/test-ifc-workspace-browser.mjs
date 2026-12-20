// SPDX-License-Identifier: AGPL-3.0-only
// Serve the built worktree root before running this test.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright-core';
import { wasmVersion } from './browser-test-version.mjs';

const root = process.env.IBIS_IFC_TEST_ROOT ?? 'http://127.0.0.1:8801';
const chrome = process.env.IBIS_CHROME_PATH ?? (process.platform === 'darwin'
  ? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
  : '/usr/bin/google-chrome');
const fixturePath = fileURLToPath(new URL('../test/fixtures/mesh-preview/preview-wall.ifc', import.meta.url));
const fixture = await readFile(fixturePath);
const softwareGpu = process.env.IBIS_IFC_SOFTWARE_GPU === '1';
const browser = await chromium.launch({
  executablePath: chrome,
  headless: softwareGpu,
  args: softwareGpu ? ['--enable-unsafe-webgpu', '--enable-unsafe-swiftshader', '--use-angle=swiftshader', '--disable-gpu-sandbox'] : [],
});

async function openByDrop(pageOrFrame, name, bytes) {
  await pageOrFrame.evaluate(({ name, bytes }) => {
    const files = new DataTransfer();
    files.items.add(new File([new Uint8Array(bytes)], name));
    window.dispatchEvent(new DragEvent('drop', { dataTransfer: files }));
  }, { name, bytes: Array.from(bytes) });
}

async function waitForTitle(page, name) {
  await page.waitForFunction(name => document.title.includes(name), name, { polling: 100 });
}

async function createWorkspacePage(fallback, width) {
  const mobile = fallback ? { isMobile: true, hasTouch: true } : {};
  const page = await browser.newPage({ viewport: { width, height: 810 }, deviceScaleFactor: softwareGpu ? 1 : 2, serviceWorkers: 'block', ...mobile });
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  page.on('console', message => {
    if (message.type() === 'warning' && message.text().includes('could not open')) console.log(message.text());
  });
  if (fallback) {
    // Mobile browsers use the input picker instead of the File System Access API.
    await page.addInitScript(() => {
      delete window.showOpenFilePicker;
      delete Window.prototype.showOpenFilePicker;
    });
    await page.route('**/pkg/mesh-viewport/ibis_wgpu_viewport.js', route => route.fulfill({
      contentType: 'text/javascript',
      body: "throw new Error('Forced WebGPU initialization failure');",
    }));
  }
  await page.addInitScript(version => {
    localStorage.setItem('ibisoffice-lang', 'ja');
    localStorage.setItem('ibisOffice.app.last-started-version', version);
    localStorage.setItem('ibisOffice.font-setup.checked-version', version);
  }, wasmVersion);
  await page.bringToFront();
  return { page, errors };
}

let activePage;
try {
  for (const fallback of [false, true]) {
    const width = fallback ? 430 : 1100;
    const { page, errors } = await createWorkspacePage(fallback, width);
    activePage = page;
    await page.goto(`${root}/www/?start=1`, { waitUntil: 'domcontentloaded' });
    console.log(`Waiting for the workspace (${width}px)`);
    const ready = await page.evaluateHandle(async () => (await import('/www/pkg/ibis_office_app.js')).local_file_ready);
    await page.waitForFunction(localFileReady => {
      return !document.querySelector('#status') && document.querySelector('body > canvas') && localFileReady();
    }, ready, { polling: 100, timeout: 90_000 });
    await ready.dispose();
    await page.evaluate(async () => {
      const editor = await import('/www/pkg/ibis_office_app.js');
      editor.open_local_file('notes.md', new TextEncoder().encode('# Document tab\n\nKeep this document open.'));
    });
    await waitForTitle(page, 'notes.md');
    console.log(`Opened the document tab (${width}px)`);

    if (fallback) {
      const [chooser] = await Promise.all([
        page.waitForEvent('filechooser'),
        page.evaluate(() => { void window.ibisOfficePickFile(); }),
      ]);
      await chooser.setFiles(fixturePath);
    } else {
      await openByDrop(page, 'preview-wall.ifc', fixture);
    }
    await waitForTitle(page, 'preview-wall.ifc');

    const frame = page.locator('iframe.ifc-workspace-frame');
    const child = frame.contentFrame();
    const backend = fallback ? 'WebGL' : 'WebGPU';
    const canvas = child.locator(`#viewport[data-renderer="${backend}"] canvas`);
    await canvas.waitFor({ timeout: 30_000 });
    await child.locator('#status').getByText('IFC4 · 1 部材').waitFor();
    console.log(`Opened the IFC tab via ${backend}`);
    assert.equal(page.context().pages().length, 1);

    if (fallback) await canvas.tap();
    else await canvas.click();
    await child.getByText('部材 #12').waitFor();
    await child.getByText(/Pset_WallCommon \/ IsExternal/).waitFor();

    // The regular workspace tab strip sits immediately above the IFC content area.
    const bounds = await frame.boundingBox();
    assert(bounds && bounds.y > 0 && bounds.width <= width);
    const tabScale = bounds.y / 34;
    const y = bounds.y / 2;
    await page.mouse.click(bounds.x + 110 * tabScale, y);
    await waitForTitle(page, 'notes.md');
    await frame.waitFor({ state: 'hidden' });

    await page.mouse.click(bounds.x + 232 * tabScale, y);
    await waitForTitle(page, 'preview-wall.ifc');
    await frame.waitFor();
    await child.getByText('部材 #12').waitFor();
    assert.equal(page.context().pages().length, 1);
    assert.deepEqual(errors, []);
    console.log(`PASS: ${backend} IFC tab, source properties, and document tab switching`);
    await page.close();
    activePage = undefined;

    if (fallback) {
      // Open a fresh page after closing the prior WebGL tab so SwiftShader
      // releases the previous editor and iframe contexts before allocating new ones.
      const startup = await createWorkspacePage(true, width);
      activePage = startup.page;
      const startupCanvas = startup.page.locator('iframe.ifc-workspace-frame').contentFrame()
        .locator('#viewport[data-renderer="WebGL"] canvas');
      await startup.page.goto(`${root}/www/?open=../test/fixtures/mesh-preview/preview-wall.ifc`, { waitUntil: 'domcontentloaded' });
      await waitForTitle(startup.page, 'preview-wall.ifc');
      await startupCanvas.waitFor({ timeout: 30_000 });
      await startup.page.locator('iframe.ifc-workspace-frame').contentFrame()
        .locator('#status').getByText('IFC4 · 1 部材').waitFor();
      assert.deepEqual(startup.errors, []);
      console.log('PASS: startup URL opens the IFC workspace tab');
      await startup.page.close();
      activePage = undefined;
    }
  }
} catch (error) {
  const page = activePage ?? browser.contexts().at(-1)?.pages().at(-1);
  if (page && process.env.IBIS_HTML_ARTIFACTS) {
    await page.screenshot({ path: join(process.env.IBIS_HTML_ARTIFACTS, 'ifc-workspace-failure.png') }).catch(console.warn);
  }
  throw error;
} finally {
  await browser.close();
}
