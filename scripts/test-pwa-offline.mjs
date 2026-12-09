// SPDX-License-Identifier: AGPL-3.0-only
// Headless check: open, edit, and save offline, then verify that updates wait for the save.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile, writeFile, stat } from 'node:fs/promises';
import { createReadStream } from 'node:fs';
import { extname, join, normalize } from 'node:path';
import { chromium } from 'playwright-core';
import { unzipSync } from 'fflate';

const root = new URL('../www/', import.meta.url);
const types = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'application/javascript; charset=utf-8',
  '.json': 'application/json',
  '.webmanifest': 'application/manifest+json',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.wasm': 'application/wasm',
  '.chunk': 'application/wasm',
  '.bin': 'application/octet-stream',
  '.ttf': 'font/ttf',
  '.md': 'text/markdown; charset=utf-8',
};

function chromePath() {
  return process.env.IBIS_CHROME_PATH
    || (process.platform === 'darwin'
      ? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
      : '/usr/bin/google-chrome');
}

async function listen(dir) {
  const server = createServer(async (req, res) => {
    const path = new URL(req.url ?? '/', 'http://127.0.0.1').pathname;
    let rel = path === '/' ? 'index.html' : path.slice(1);
    rel = normalize(rel).replace(/^(\.\.[/\\])+/, '');
    const file = join(dir, rel);
    try {
      const info = await stat(file);
      if (!info.isFile()) throw new Error('not a file');
      res.writeHead(200, { 'Content-Type': types[extname(file)] ?? 'application/octet-stream', 'Cache-Control': path.endsWith('/sw.js') ? 'no-cache' : 'max-age=0, must-revalidate' });
      createReadStream(file).pipe(res);
    } catch {
      res.writeHead(404);
      res.end();
    }
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const { port } = server.address();
  return { server, origin: `http://127.0.0.1:${port}` };
}

function onePagePdf(rotation) {
  const objects = [
    '<< /Type /Catalog /Pages 2 0 R >>',
    '<< /Type /Pages /Count 1 /Kids [3 0 R] >>',
    `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 240 160] /Rotate ${rotation} /Resources <<>> >>`,
  ];
  let source = '%PDF-1.4\n';
  const offsets = ['0000000000 65535 f \n'];
  for (const [i, object] of objects.entries()) {
    offsets.push(`${String(source.length).padStart(10, '0')} 00000 n \n`);
    source += `${i + 1} 0 obj\n${object}\nendobj\n`;
  }
  return Buffer.from(source + `xref\n0 ${offsets.length}\n${offsets.join('')}trailer\n<< /Size ${offsets.length} /Root 1 0 R >>\nstartxref\n${source.length}\n%%EOF\n`);
}

const swPath = new URL('../www/sw.js', import.meta.url);
await stat(swPath).catch(() => {
  throw new Error('www/sw.js is missing; run scripts/build-pwa-sw.mjs after a web build');
});

const started = process.env.IBIS_PWA_TEST_URL ? null : await listen(new URL('../www', import.meta.url).pathname);
const origin = process.env.IBIS_PWA_TEST_URL ?? started.origin;
const browser = await chromium.launch({
  executablePath: chromePath(),
  headless: true,
  args: ['--disable-webgpu', '--enable-unsafe-swiftshader', '--use-angle=swiftshader', '--disable-gpu-sandbox'],
});
const originalSw = await readFile(swPath, 'utf8');
try {
  const context = await browser.newContext();
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await page.goto(origin + '/?start=1', { waitUntil: 'domcontentloaded', timeout: 60_000 });
  const pageErrors = [];
  page.on('console', (msg) => {
    if (msg.type() === 'error') pageErrors.push(msg.text());
  });
  await page.waitForFunction(async () => {
    const reg = await navigator.serviceWorker.getRegistration();
    return !!(reg && (reg.active || reg.installing || reg.waiting));
  }, null, { timeout: 180_000 });
  await Promise.race([
    page.evaluate(() => navigator.serviceWorker.ready.then(() => undefined)),
    page.waitForTimeout(60_000).then(() => { throw new Error('serviceWorker.ready timed out; console=' + pageErrors.join(' | ')); }),
  ]);
  const cacheCount = await page.evaluate(async () => (await caches.keys()).filter((k) => k.startsWith('sorane-docs-')).length);
  assert.ok(cacheCount >= 1, 'a versioned app-shell cache must exist');

  await page.waitForFunction(() => navigator.serviceWorker.controller !== null);
  const installLaunchFixture = async (target, name, contents, launchDelay = 0) => {
    await page.evaluate(async ({ name, contents }) => {
      const directory = await navigator.storage.getDirectory();
      const file = await directory.getFileHandle(name, { create: true });
      const writable = await file.createWritable();
      await writable.write(typeof contents === 'string' ? contents : new Uint8Array(contents));
      await writable.close();
    }, { name, contents });
    // Use Chrome's actual file handle and a launch event without a desktop picker.
    await target.addInitScript(({ name, launchDelay }) => {
      Object.defineProperty(window, 'launchQueue', { value: {
        setConsumer: async (consume) => {
          const directory = await navigator.storage.getDirectory();
          const file = await directory.getFileHandle(name);
          if (launchDelay) await new Promise((resolve) => setTimeout(resolve, launchDelay));
          consume({ files: [file] });
        },
      } });
    }, { name, launchDelay });
  };
  const fixtureName = 'pwa-offline-smoke.md';
  const original = '# Offline fixture\n\nOriginal text.\n';
  const edited = '# Offline fixture\n\nEdited offline.\n';
  const pending = edited.trimEnd() + '\n\nPending change.';
  await installLaunchFixture(page, fixtureName, original);
  await context.setOffline(true);
  await page.reload({ waitUntil: 'load', timeout: 60_000 });
  await page.waitForSelector('#pwa-offline-banner', { timeout: 60_000 });
  await page.waitForFunction((name) => document.title.includes(name), fixtureName, { timeout: 120_000 });
  await page.waitForFunction(() => !document.getElementById('status'));
  const replaceMarkdown = (replacement) => page.evaluate(async (text) => {
    const api = await import('/pkg/ibis_office_app.js');
    const document = JSON.parse(api.live_read_active_source());
    return JSON.parse(api.live_replace_active_source(document.content, text));
  }, replacement);
  const editedDocument = await replaceMarkdown(edited);
  assert.equal(editedDocument.ok, true, JSON.stringify(editedDocument));

  // Save while offline and check the original handle so an accidental OOXML
  // package written under an .md filename cannot pass this smoke test.
  await page.locator('canvas').first().click({ position: { x: 400, y: 300 } });
  await page.keyboard.press('ControlOrMeta+s');
  const saveDeadline = Date.now() + 10_000;
  let saved;
  do {
    saved = await page.evaluate(async (name) => {
      const directory = await navigator.storage.getDirectory();
      const file = await directory.getFileHandle(name);
      try {
        return await (await file.getFile()).text();
      } catch (error) {
        if (error.name !== 'NotReadableError') throw error;
        // Chrome can invalidate a File snapshot while the save replaces it.
        return null;
      }
    }, fixtureName);
    if (saved?.trimEnd() === edited.trimEnd()) break;
    await new Promise((resolve) => setTimeout(resolve, 100));
  } while (Date.now() < saveDeadline);
  assert.equal(saved?.trimEnd(), edited.trimEnd(), 'the original file must contain the edited Markdown');

  const pendingDocument = await replaceMarkdown(pending);
  assert.equal(pendingDocument.ok, true, JSON.stringify(pendingDocument));
  await context.setOffline(false);

  const bumped = originalSw.replace(/"revision":"[0-9a-f]{16}"/, (m) => m.replace(/[0-9a-f]{16}/, 'ffffffffffffffff'));
  assert.ok(bumped !== originalSw, 'the generated service worker must contain a revision');
  await writeFile(swPath, bumped);
  await page.evaluate(async () => {
    const reg = await navigator.serviceWorker.getRegistration();
    await reg?.update();
  });
  await page.waitForSelector('#pwa-update-banner button', { timeout: 60_000 });
  await page.click('#pwa-update-banner button');
  const warning = page.locator('#pwa-update-banner [role="status"]');
  await warning.waitFor({ state: 'visible' });
  assert.match(await warning.textContent(), /Save your changes|変更を保存/);

  await page.locator('canvas').first().click({ position: { x: 400, y: 300 } });
  await page.keyboard.press('ControlOrMeta+s');
  // A second edit may still be in flight when the shortcut returns.
  await page.evaluate(async () => {
    const api = await import('/pkg/ibis_office_app.js');
    const deadline = Date.now() + 10_000;
    while (api.has_unsaved_documents()) {
      if (Date.now() > deadline) throw new Error('The document is still unsaved after Ctrl+S');
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
  });
  const reloaded = page.waitForNavigation({ waitUntil: 'domcontentloaded', timeout: 60_000 });
  await page.click('#pwa-update-banner button');
  await reloaded;
  await page.waitForFunction((name) => document.title.includes(name), fixtureName, { timeout: 120_000 });
  const reopened = await page.evaluate(async (expected) => {
    const api = await import('/pkg/ibis_office_app.js');
    const deadline = Date.now() + 10_000;
    let text;
    do {
      try { text = JSON.parse(api.live_read_active_source()).content; }
      catch { /* The editor is still loading. */ }
      if (text?.trimEnd() === expected) break;
      await new Promise((resolve) => setTimeout(resolve, 100));
    } while (Date.now() < deadline);
    return text?.trimEnd();
  }, pending);
  assert.equal(reopened, pending, 'the updated app must reopen the most recently saved version');
  assert.deepEqual(errors.filter((e) => !/service worker|Failed to load|net::ERR/i.test(e)), []);
  console.log('PASS: Markdown opens and saves offline, and PWA updates wait for unsaved changes');

  await context.setOffline(true);
  for (const [path, part] of [
    ['../www/samples/sorane-welcome.docx', 'word/document.xml'],
    ['../test/web/fixtures/html-export.xlsx', 'xl/workbook.xml'],
    ['../test/web/fixtures/html-export.pptx', 'ppt/presentation.xml'],
  ]) {
    const name = path.split('/').at(-1);
    const documentPage = await context.newPage();
    try {
      const bytes = await readFile(new URL(path, import.meta.url));
      // Chromium may deliver a launch after the initial-file deadline.
      await installLaunchFixture(documentPage, name, [...bytes], name.endsWith('.xlsx') ? 350 : 0);
      await documentPage.goto(origin + '/?start=1&fd=0', { waitUntil: 'domcontentloaded' });
      await documentPage.waitForFunction((name) => document.title.includes(name), name, { timeout: 120_000 });
      await documentPage.waitForFunction(() => !document.getElementById('status'));
      await documentPage.locator('canvas').first().click({ position: { x: 400, y: 370 } });
      await documentPage.evaluate(() => {
        const save = window.ibisOfficeSaveLocal;
        window.ibisOfficeSaveLocal = async (...args) => {
          const result = await save(...args);
          window.pwaSaveResult = { name: result, saveAs: args[3] };
          return result;
        };
      });
      if (name.endsWith('.docx')) {
        await documentPage.keyboard.press('ControlOrMeta+End');
        await documentPage.keyboard.insertText('OfflineDocxMarker');
      }
      await documentPage.keyboard.press('ControlOrMeta+s');
      await documentPage.waitForFunction(() => Boolean(window.pwaSaveResult), null, { timeout: 15_000 });
      assert.deepEqual(await documentPage.evaluate(() => window.pwaSaveResult), { name, saveAs: false });
      const saved = await documentPage.evaluate(async (name) => {
        const directory = await navigator.storage.getDirectory();
        const file = await directory.getFileHandle(name);
        return [...new Uint8Array(await (await file.getFile()).arrayBuffer())];
      }, name);
      const parts = unzipSync(new Uint8Array(saved));
      assert.ok(parts[part]?.byteLength, `${name} saved an invalid package`);
      if (name.endsWith('.docx')) assert.match(new TextDecoder().decode(parts[part]), /OfflineDocxMarker/);
      console.log(`PASS: ${name} opens and saves offline`);
    } finally {
      await documentPage.close();
    }
  }
  const csvPage = await context.newPage();
  const csvName = 'pwa-cp932.csv';
  const csvBytes = (value) => [
    ...Buffer.from(`id,name,\r\n00123,${value},\r\n00456,"`),
    0x93, 0xfa, 0x96, 0x7b, // 日本 in CP932
    ...Buffer.from('",\r\n'),
  ];
  try {
    await installLaunchFixture(csvPage, csvName, csvBytes('first'));
    await csvPage.goto(origin + '/?start=1&fd=0', { waitUntil: 'domcontentloaded' });
    await csvPage.waitForFunction((name) => document.title.includes(name), csvName, { timeout: 120_000 });
    await csvPage.waitForFunction(() => !document.getElementById('status'));
    await csvPage.evaluate(() => {
      const save = window.ibisOfficeSaveTrackedCsv;
      window.csvSaves = [];
      window.ibisOfficeSaveTrackedCsv = async (...args) => {
        const result = await save(...args);
        window.csvSaves.push(result);
        return result;
      };
    });
    const editB2 = async (value) => {
      await csvPage.locator('canvas').first().click({ position: { x: 105, y: 230 } });
      await csvPage.keyboard.press('ControlOrMeta+Home');
      await csvPage.keyboard.press('ArrowRight');
      await csvPage.keyboard.press('ArrowDown');
      await csvPage.keyboard.type(value, { delay: 40 });
      await csvPage.waitForFunction((text) => document.activeElement?.value === text, value);
      await csvPage.keyboard.press('Enter');
    };
    const fileBytes = () => csvPage.evaluate(async (name) => {
      const directory = await navigator.storage.getDirectory();
      const file = await directory.getFileHandle(name);
      return [...new Uint8Array(await (await file.getFile()).arrayBuffer())];
    }, csvName);
    for (const [i, value] of ['second', 'third'].entries()) {
      await editB2(value);
      await csvPage.keyboard.press('ControlOrMeta+s');
      await csvPage.waitForFunction((count) => window.csvSaves.length >= count, i + 1);
      assert.deepEqual(await fileBytes(), csvBytes(value));
    }
    await csvPage.evaluate(async ({ name, bytes }) => {
      const directory = await navigator.storage.getDirectory();
      const file = await directory.getFileHandle(name);
      const writable = await file.createWritable();
      await writable.write(new Uint8Array(bytes));
      await writable.close();
    }, { name: csvName, bytes: csvBytes('outside') });
    await editB2('unsaved');
    await csvPage.keyboard.press('ControlOrMeta+s');
    await csvPage.waitForFunction(() => window.csvSaves.length === 3);
    assert.deepEqual(await csvPage.evaluate(() => window.csvSaves), [true, true, false]);
    assert.deepEqual(await fileBytes(), csvBytes('outside'));
    assert.equal(await csvPage.evaluate(async () => (await import('/pkg/ibis_office_app.js')).has_unsaved_documents()), true);
    console.log('PASS: CSV preserves CP932 and unchanged bytes across saves and refuses an external edit');
  } finally {
    await csvPage.close();
  }
  await page.evaluate(() => window.ibisOfficeStartAction('pdf-page-tools'));
  const tools = page.locator('#pdf-page-tools');
  await tools.waitFor({ state: 'visible' });
  const pdfFile = (name, buffer) => ({ name, mimeType: 'application/pdf', buffer });
  const pdfInput = tools.locator('input[type=file]');
  const operation = tools.locator('select').first();
  const generate = tools.locator('button[type=submit]');
  const savePdf = async (button) => {
    const [download] = await Promise.all([page.waitForEvent('download'), button.click()]);
    return readFile(await download.path());
  };
  const pageRotations = async (bytes) => page.evaluate(async (data) => {
    const api = await import('/pkg/ibis_office_app.js');
    return [...api.pdf_page_rotations(new Uint8Array(data))];
  }, [...bytes]);
  await pdfInput.setInputFiles([pdfFile('first.pdf', onePagePdf(0)), pdfFile('second.pdf', onePagePdf(90))]);
  await tools.locator('ol li').first().locator('button').last().click();
  await generate.click();
  const merged = await savePdf(tools.locator('output button'));
  assert.deepEqual(await pageRotations(merged), [90, 0]);

  await operation.selectOption('split');
  await pdfInput.setInputFiles(pdfFile('merged.pdf', merged));
  await tools.locator('textarea').fill('1\n2');
  await generate.click();
  assert.deepEqual(await pageRotations(await savePdf(tools.locator('output button').first())), [90]);
  assert.deepEqual(await pageRotations(await savePdf(tools.locator('output button').last())), [0]);

  await operation.selectOption('rotate');
  await pdfInput.setInputFiles(pdfFile('merged.pdf', merged));
  await tools.locator('textarea').fill('2');
  await generate.click();
  assert.deepEqual(await pageRotations(await savePdf(tools.locator('output button'))), [90, 90]);
  console.log('PASS: PDF pages merge, split and rotate in the offline browser');
  const workspace = await context.newPage();
  try {
    await workspace.goto(origin + '/?start=1&fd=0', { waitUntil: 'domcontentloaded' });
    await workspace.waitForFunction(() => !document.getElementById('status'), null, { timeout: 120_000 });
    const docx = [...await readFile(new URL('../www/samples/sorane-welcome.docx', import.meta.url))];
    const filename = 'same-name.docx';
    const openCopy = (folder) => workspace.evaluate(async ({ folder, filename, docx }) => {
      const api = await import('/pkg/ibis_office_app.js');
      const deadline = Date.now() + 15_000;
      while (!api.local_file_ready()) {
        if (Date.now() > deadline) throw new Error('Workspace did not become ready');
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
      const root = await navigator.storage.getDirectory();
      const directory = await root.getDirectoryHandle(folder, { create: true });
      const file = await directory.getFileHandle(filename, { create: true });
      const writable = await file.createWritable();
      await writable.write(new Uint8Array(docx));
      await writable.close();
      api.open_local_file(filename, new Uint8Array(docx), file);
    }, { folder, filename, docx });
    await workspace.evaluate(() => {
      const save = window.ibisOfficeSaveLocal;
      window.bindingSaves = [];
      window.ibisOfficeSaveLocal = async (...args) => {
        const result = await save(...args);
        window.bindingSaves.push(result);
        return result;
      };
    });
    const edit = async (text) => {
      await workspace.waitForFunction((name) => document.title.includes(name), filename);
      await workspace.locator('canvas').first().click({ position: { x: 500, y: 360 } });
      await workspace.keyboard.press('ControlOrMeta+End');
      await workspace.keyboard.insertText(text);
    };
    const contents = async (folder) => {
      const saved = await workspace.evaluate(async ({ folder, filename }) => {
        const root = await navigator.storage.getDirectory();
        const directory = await root.getDirectoryHandle(folder);
        const file = await directory.getFileHandle(filename);
        return [...new Uint8Array(await (await file.getFile()).arrayBuffer())];
      }, { folder, filename });
      return new TextDecoder().decode(unzipSync(new Uint8Array(saved))['word/document.xml']);
    };
    await openCopy('first');
    await edit('FirstTabMarker');
    await workspace.waitForFunction(() => document.title.includes('●'));
    await openCopy('second');
    // The title is the same for both documents. Let the second load start before editing.
    await workspace.waitForFunction((name) => document.title.includes(name) && !document.title.includes('●'), filename);
    await edit('SecondTabMarker');
    await workspace.keyboard.press('ControlOrMeta+s');
    await workspace.waitForFunction(() => window.bindingSaves.length === 1);
    assert.match(await contents('second'), /SecondTabMarker/);
    assert.doesNotMatch(await contents('first'), /FirstTabMarker|SecondTabMarker/);

    await workspace.keyboard.press('Control+PageUp');
    await workspace.keyboard.press('ControlOrMeta+s');
    await workspace.waitForFunction(() => window.bindingSaves.length === 2);
    assert.match(await contents('first'), /FirstTabMarker/);
    assert.doesNotMatch(await contents('first'), /SecondTabMarker/);
    assert.doesNotMatch(await contents('second'), /FirstTabMarker/);
    console.log('PASS: same-named tabs save to their own local files');
  } finally {
    await workspace.close();
  }
} finally {
  await writeFile(swPath, originalSw);
  await browser.close();
  if (started) started.server.close();
}
