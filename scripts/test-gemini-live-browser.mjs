// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { chromium } from 'playwright-core';

const browser = await chromium.launch({
  ...(process.env.IBIS_CHROME_PATH
    ? { executablePath: process.env.IBIS_CHROME_PATH }
    : { channel: 'chrome' }),
});
try {
  const page = await browser.newPage();
  const origin = 'http://localhost:8796';
  const source = await readFile(new URL('../www/sorane-gemini-live.js', import.meta.url));
  await page.route(origin + '/**', async (route) => {
    if (route.request().url() === origin + '/live.js') {
      await route.fulfill({ contentType: 'text/javascript', body: source });
    } else {
      await route.fulfill({ contentType: 'text/html', body: '<!doctype html><title>Gemini Live test</title>' });
    }
  });
  await page.goto(origin);

  await page.evaluate(async () => {
    const { openGeminiLiveModal } = await import('/live.js');
    const sockets = [];
    const requests = [];
    const tracks = [];
    const contexts = [];
    Object.defineProperty(navigator.mediaDevices, 'getUserMedia', {
      value: () => new Promise(resolve => requests.push(resolve)),
    });
    window.AudioContext = class {
      constructor() { contexts.push(this); }
      async resume() {}
      async close() { this.closed = true; }
      createMediaStreamSource() {
        return { connect() {}, disconnect() {} };
      }
      createScriptProcessor() {
        return { connect() {}, disconnect() {} };
      }
    };
    window.WebSocket = class {
      static OPEN = 1;
      constructor() {
        this.readyState = WebSocket.OPEN;
        sockets.push(this);
      }
      send() {}
      close() { this.closed = true; }
    };
    window.liveTest = {
      open: () => openGeminiLiveModal({}),
      grant: (index) => {
        const track = { stop() { this.stopped = true; } };
        tracks.push(track);
        requests[index]({ getTracks: () => [track] });
      },
      requests,
      sockets,
      tracks,
      contexts,
    };
  });

  const open = async () => {
    await page.evaluate(() => liveTest.open());
    const connectBtn = page.getByRole('button', { name: '会話開始' });
    assert.equal(await connectBtn.isDisabled(), true, 'connect button must stay disabled until ZDR consent is checked');
    await page.locator('input[data-zdr-consent]').check();
    assert.equal(await connectBtn.isDisabled(), false, 'connect button must enable after ZDR consent is checked');
  };
  const requestMic = async (count) => {
    await page.getByRole('button', { name: '会話開始' }).click();
    await page.waitForFunction(count => liveTest.requests.length === count, count);
  };
  const grantMic = index => page.evaluate(index => liveTest.grant(index), index);
  const close = () => page.getByRole('button', { name: '閉じる' }).click();

  await open();
  await requestMic(1);
  await grantMic(0);
  await page.waitForFunction(() => liveTest.sockets.length === 1);
  await open();
  assert.deepEqual(await page.evaluate(() => [
    liveTest.sockets[0].closed === true,
    liveTest.tracks[0].stopped === true,
    liveTest.contexts[0].closed === true,
  ]), [true, true, true], 'replacing a panel releases its live resources');

  await requestMic(2);
  await close();
  await grantMic(1);
  assert.deepEqual(await page.evaluate(() => [
    liveTest.sockets.length,
    liveTest.tracks[1].stopped === true,
    liveTest.contexts[1].closed === true,
  ]), [1, true, true], 'granting a closed panel permission cannot start a socket');

  await open();
  await requestMic(3);
  await grantMic(2);
  await page.waitForFunction(() => liveTest.sockets.length === 2);
  await page.evaluate(() => liveTest.sockets[1].onmessage({ data: '{"setupComplete":{}}' }));
  await page.getByRole('button', { name: '切断' }).click();
  await requestMic(4);
  await grantMic(3);
  await page.waitForFunction(() => liveTest.sockets.length === 3);
  await page.evaluate(() => liveTest.sockets[1].onclose?.({ code: 1000 }));
  assert.equal(await page.evaluate(() => liveTest.sockets[2].closed === true), false,
    'a delayed close from a previous socket cannot close a new connection');
  await close();
  assert.equal(await page.evaluate(() => liveTest.tracks[3].stopped), true);
} finally {
  await browser.close();
}
