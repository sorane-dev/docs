// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { chromium } from 'playwright-core';

const url = process.env.IBIS_MESH_TEST_URL ?? 'http://127.0.0.1:8794/mesh-preview/';
const chrome = process.env.IBIS_CHROME_PATH ?? (process.platform === 'darwin'
  ? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
  : '/usr/bin/google-chrome');
const fixture = new URL('../test/fixtures/mesh-preview/preview-wall.ifc', import.meta.url).pathname;
const browser = await chromium.launch({
  executablePath: chrome, headless: true,
  args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader'],
});
try {
  const page = await browser.newPage({ viewport: { width: 1200, height: 760 } });
  await page.addInitScript(() => {
    const original = CanvasRenderingContext2D.prototype.fillText;
    window.capturedLabels = [];
    CanvasRenderingContext2D.prototype.fillText = function (text, ...args) {
      window.capturedLabels.push(text);
      return original.call(this, text, ...args);
    };
  });
  await page.goto(url);
  await page.locator('canvas').waitFor();
  await page.locator('#file').setInputFiles(fixture);
  await page.locator('#status').getByText(/12 三角形 · IFC4 · 1 部材/).waitFor();
  const canvas = page.locator('canvas');
  const rect = await canvas.boundingBox();
  const x = rect.x + rect.width / 2;
  const y = rect.y + rect.height / 2;

  async function snapshot() {
    const downloading = page.waitForEvent('download');
    await page.locator('#save-view').click();
    const download = await downloading;
    assert.equal(download.suggestedFilename(), 'preview-wall-3d.png');
    const data = await readFile(await download.path());
    assert.deepEqual(data.subarray(0, 8), Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]));
    return data;
  }
  function orangePixels(data) {
    return page.evaluate(async (bytes) => {
      const image = await createImageBitmap(new Blob([new Uint8Array(bytes)]));
      const canvas = new OffscreenCanvas(image.width, image.height);
      const ctx = canvas.getContext('2d');
      ctx.drawImage(image, 0, 0);
      const rgba = ctx.getImageData(0, 0, image.width, image.height).data;
      let count = 0;
      for (let i = 0; i < rgba.length; i += 4) {
        if (rgba[i] > 100 && rgba[i] > rgba[i + 1] * 1.2 && rgba[i + 1] > rgba[i + 2] * 1.15) count++;
      }
      return count;
    }, [...data]);
  }

  const initial = await snapshot();
  assert.equal(await orangePixels(initial), 0);
  await page.mouse.click(x, y);
  const attributes = page.locator('#attributes');
  await attributes.getByText('1muhqX5Ov74OVRNfneEEDh', { exact: true }).waitFor();
  assert.equal(await attributes.getByText('Pset_WallCommon / IsExternal')
    .locator('xpath=following-sibling::dd[1]').textContent(), 'true');
  const includeCaption = page.locator('#include-caption');
  assert.ok(await includeCaption.isChecked());
  const annotated = await snapshot();
  assert.ok(annotated.readUInt32BE(20) > initial.readUInt32BE(20));
  assert.ok(await orangePixels(annotated) > 500, 'the selected wall should be visible in orange');
  assert.deepEqual(await page.evaluate(() => window.capturedLabels.slice(-2)),
    ['Test preview wall', 'GlobalId: 1muhqX5Ov74OVRNfneEEDh']);

  await includeCaption.uncheck();
  const unlabelled = await snapshot();
  assert.equal(unlabelled.readUInt32BE(20), initial.readUInt32BE(20));
  assert.ok(await orangePixels(unlabelled) > 500);

  await page.locator('#close-inspector').click();
  assert.ok(await page.locator('#inspector').isHidden());
  assert.ok(await includeCaption.isHidden());
  assert.equal(await orangePixels(await snapshot()), 0, 'clearing selection should restore the original color');
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x + 110, y - 50, { steps: 12 });
  await page.mouse.up();
  assert.ok(await page.locator('#inspector').isHidden(), 'an orbit gesture must not select a part');
  assert.ok(!initial.equals(await snapshot()), 'PNG should capture the current camera');
  console.log('PASS: IFC selection highlight, part properties, optional caption and PNG snapshot');
} finally {
  await browser.close();
}
