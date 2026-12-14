// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import { join } from 'node:path';
import { chromium } from 'playwright-core';
import { wasmVersion } from './browser-test-version.mjs';

const origin = process.env.IBIS_ASSISTANT_TEST_ROOT ?? 'http://127.0.0.1:8794';
const artifacts = process.env.IBIS_HTML_ARTIFACTS;
const sample = '/samples/mynumber-law-2023-comparison.jtd';
const prompt = '一太郎のサンプルを見たい';
const model = 'gemini-3.5-flash-lite';
const signature = 'fixture-signature';
const functionCall = { name: 'open_document', args: { url: sample } };
const call = { index: 0, id: 'call_open', function: { name: functionCall.name, arguments: JSON.stringify(functionCall.args) } };
const oauthParts = [{ functionCall, thoughtSignature: signature }];
const directExtra = { google: { thought_signature: signature } };
const interruptedText = '応答が途中で終了しました。もう一度お試しください。';
const sse = (delta, finishReason, done = true) =>
  `data: ${JSON.stringify({ choices: [{ delta, finish_reason: finishReason }] })}\n\n${done ? 'data: [DONE]\n\n' : ''}`;

async function assertBubbleCopies(page, text, yPositions) {
  // Compact mobile start launcher viewport places bubble copy buttons near x=365.
  const xPositions = [365, 350, 380, 335];
  await page.bringToFront();
  await page.evaluate(() => navigator.clipboard.writeText('clipboard before clicking copy'));
  for (const y of yPositions) {
    for (const x of xPositions) {
      await page.mouse.click(x, y, { delay: 80 });
      // Clipboard writes are asynchronous, including after the click is delivered.
      for (let check = 0; check < 3; check++) {
        if (await page.evaluate(async expected => await navigator.clipboard.readText() === expected, text)) return;
        await page.waitForTimeout(50);
      }
    }
  }
  assert.fail(`Copy button did not yield: ${text}`);
}

const browser = await chromium.launch({
  ...(process.env.IBIS_CHROME_PATH ? { executablePath: process.env.IBIS_CHROME_PATH } : { channel: 'chrome' }),
  // The chat checks exercise clipboard and messaging through the canvas.
  // Use the same software WebGL backend as the HTML and touch checks.
  args: ['--disable-webgpu', '--enable-unsafe-swiftshader', '--use-angle=swiftshader', '--disable-gpu-sandbox'],
});

try {
  for (const scenario of ['success', 'fetch-failure', 'parse-failure', 'direct', 'interrupted']) {
    const page = await browser.newPage({
      viewport: { width: 430, height: 850 },
      permissions: ['clipboard-read', 'clipboard-write'],
      serviceWorkers: 'block',
    });
    const direct = scenario === 'direct';
    const interrupted = scenario === 'interrupted';
    const shouldOpen = scenario === 'success' || direct;
    const failures = [];
    let requests = 0;
    let fetchFinished = false;
    let fetches = 0;
    let releaseFetch;
    const fetchGate = new Promise(resolve => { releaseFetch = resolve; });
    let sawEnsuingRequest;
    const ensuingRequest = new Promise(resolve => { sawEnsuingRequest = resolve; });

    try {
      await page.addInitScript(({ version, direct, origin }) => {
        localStorage.setItem('ibisoffice-lang', 'ja');
        localStorage.setItem('ibisOffice.app.last-started-version', version);
        localStorage.setItem('ibisOffice.font-setup.checked-version', version);
        localStorage.setItem('ibisOffice.ai.provider', direct ? 'gemini' : 'google-gemini-oauth');
        if (direct) localStorage.setItem('ibisOffice.ai.base_url', origin + '/mock-gemini');
      }, { version: wasmVersion, direct, origin });
      page.on('pageerror', error => failures.push(error.message));
      await page.route('**/api/github/**', route => route.fulfill({ json: { loggedIn: false } }));
      await page.route('**/api/google/auth/session', route => route.fulfill({ json: {
        authenticated: true, include_gemini: true, email: 'fixture@example.invalid', vault_folder_id: 'fixture',
      } }));
      await page.route('**/api/google/drive/files?*', route => route.fulfill({ json: { files: [{ id: 'fixture', name: 'vault-only.csv' }] } }));
      await page.route('**/api/google/gemini/models', route => route.fulfill({ json: {
        models: [
          { key: 'gemini-3.8-flash', label: 'Gemini 3.8 Flash', fast: true },
          { key: model, label: 'Gemini 3.5 Flash-Lite', fast: true },
        ],
        default_model: model, csrf: '',
      } }));
      await page.route('**/mock-gemini/models', route => route.fulfill({ json: { data: [{ id: model }] } }));
      await page.route('**' + sample, async route => {
        fetches++;
        await fetchGate;
        fetchFinished = true;
        if (scenario === 'fetch-failure') {
          await route.fulfill({ status: 404, body: 'missing sample' });
        } else if (scenario === 'parse-failure') {
          await route.fulfill({ contentType: 'application/octet-stream', body: 'invalid JTD' });
        } else {
          await route.continue();
        }
      });

      const stream = direct ? '**/mock-gemini/chat/completions' : '**/api/google/gemini/stream';
      await page.route(stream, async route => {
        try {
          const { model: sentModel, messages } = route.request().postDataJSON();
          assert.equal(sentModel, model);
          requests++;
          if (requests === 1) {
            assert(messages.at(-1).content.includes(prompt));
            const delta = direct
              ? { tool_calls: [{ ...call, extra_content: directExtra }] }
              : { tool_calls: [call], gemini_parts: oauthParts };
            await route.fulfill({
              contentType: 'text/event-stream',
              body: sse(delta, interrupted ? null : direct ? 'stop' : 'tool_calls', !interrupted),
            });
            return;
          }
          assert.equal(requests, 2);
          assert.equal(fetchFinished, true, 'tool reply must wait for the document');
          const previous = messages.at(-2);
          if (direct) {
            assert.deepEqual(previous.tool_calls[0].extra_content, directExtra);
          } else {
            assert.deepEqual(previous.gemini_parts, oauthParts);
          }
          assert.equal(messages.at(-1).tool_call_id, call.id);
          const result = JSON.parse(messages.at(-1).content);
          assert.equal(result.opened, shouldOpen);
          assert.equal(result.url, sample);
          if (shouldOpen) {
            await route.fulfill({ contentType: 'text/event-stream', body: sse({ content: '一太郎のサンプルを開きました。' }, 'stop') });
          } else {
            assert.equal(result.error, 'document_open_failed');
            assert.ok(result.detail);
            await route.fulfill({ contentType: 'text/event-stream', body: sse({ content: '一太郎のサンプルを開けませんでした。' }, 'stop') });
          }
          sawEnsuingRequest();
        } catch (error) {
          failures.push(error.message);
          await route.fulfill({ status: 502, json: { error: 'browser_test_failed' } });
          sawEnsuingRequest();
        }
      });

      await page.goto(new URL('/?start=1', origin).href, { waitUntil: 'domcontentloaded', timeout: 150_000 });
      await page.waitForFunction(() => !document.querySelector('#status'), null, { timeout: 180_000 });
      await page.waitForFunction(key => localStorage.getItem('ibisOffice.ai.model') === key, model, { timeout: 90_000 });
      await page.evaluate(() => {
        const config = { ...window.ibisOfficeOptions.startView, listTitle: 'Google Drive: fixture', items: [
          { title: 'vault-only.csv', name: 'vault-only.csv', subtitle: 'Google Drive', url: '/api/google/drive/file?id=fixture', badge: 'CSV' },
        ] };
        window.ibisOfficeOptions.startView = config;
        window.ibisOfficeSetStartView(config);
      });
      for (const y of [332, 314, 350, 296, 368]) {
        await page.mouse.click(215, y);
        await page.keyboard.insertText(prompt);
        await page.waitForTimeout(100);
        if ((await page.locator('textarea').inputValue()).includes(prompt)) break;
      }
      const first = page.waitForResponse(response =>
        response.url().endsWith(direct ? '/mock-gemini/chat/completions' : '/api/google/gemini/stream'),
      );
      const fetchStarted = interrupted ? null : page.waitForRequest(request => request.url().endsWith(sample));
      await page.keyboard.press('Enter');
      const firstResponse = await first;

      if (interrupted) {
        // This is the only left-side message. A terminal failure must show a copyable error.
        await firstResponse.finished();
        await page.waitForTimeout(500);
        await assertBubbleCopies(page, interruptedText, [412, 400, 424, 388, 436, 376, 448, 364, 460]);
        assert.equal(fetches, 0, 'an incomplete tool call must never open a document');
        assert.equal(requests, 1);
      } else {
        await fetchStarted;
        assert.equal(requests, 1, 'next round must wait while the document is loading');
        releaseFetch();
        let timer;
        try {
          await Promise.race([ensuingRequest, new Promise((_, reject) => {
            timer = setTimeout(() => reject(new Error('No tool result reached Gemini')), 30_000);
          })]);
        } finally {
          clearTimeout(timer);
        }
        assert.equal(fetches, 1);
        assert.equal(requests, 2);
        if (scenario === 'success') {
          // Return to the launcher's chat tab after the JTD opens in its own tab.
          await page.mouse.click(110, 16);
          await page.waitForTimeout(700);
          await assertBubbleCopies(page, '一太郎のサンプルを開きました。', [504, 492, 516, 480, 528, 468, 540, 456, 552, 444, 564]);
        }

      }
      assert.deepEqual(failures, []);
      console.log(`Assistant browser: ${scenario} passed`);
    } catch (error) {
      if (artifacts) await page.screenshot({ path: join(artifacts, `assistant-${scenario}.png`), timeout: 5_000 }).catch(() => {});
      throw error;
    } finally {
      releaseFetch();
      await page.close();
    }
  }
} finally {
  await browser.close();
}
