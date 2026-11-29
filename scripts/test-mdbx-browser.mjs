// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { chromium } from 'playwright-core';
import { unzipSync } from 'fflate';

const base = process.env.IBIS_MDBX_URL ?? 'http://127.0.0.1:8794/access-app/';
const browser = await chromium.launch({ executablePath: process.env.IBIS_CHROME_PATH });
try {
  const context = await browser.newContext({ acceptDownloads: true });
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  const ready = async tab => {
    await tab.goto(base);
    await tab.getByRole('heading', { name: '受注入力' }).waitFor({ timeout: 15000 });
  };
  const add = async (tab, item) => {
    await tab.getByLabel('得意先').selectOption({ label: 'みなと文具' });
    await tab.getByLabel('品目').fill(item);
    await tab.getByLabel('数量').fill('4');
    await tab.getByRole('button', { name: '保存', exact: true }).click();
  };
  await ready(page);
  const stale = await context.newPage();
  await ready(stale);
  await add(page, 'ブラウザー試験の注文');
  await page.getByRole('status').filter({ hasText: '変更をこのブラウザーに保存しました' }).waitFor();
  await page.getByRole('cell', { name: 'ブラウザー試験の注文' }).waitFor();
  await add(stale, '別タブからの競合');
  await stale.getByRole('status').filter({ hasText: '別のタブで変更されました' }).waitFor();
  await stale.close();

  await ready(page);
  await page.getByRole('cell', { name: 'ブラウザー試験の注文' }).waitFor();
  await page.getByRole('row', { name: /ブラウザー試験の注文/ }).getByRole('button', { name: '編集' }).click();
  await page.getByLabel('数量').fill('9');
  await page.getByRole('button', { name: '保存', exact: true }).click();
  const edited = page.getByRole('row', { name: /ブラウザー試験の注文/ });
  await edited.getByRole('cell', { name: '9', exact: true }).waitFor();
  await page.getByLabel('検索').fill('ブラウザー試験');
  await page.getByRole('cell', { name: 'ノート', exact: true }).waitFor({ state: 'hidden' });
  assert.equal(await page.getByRole('row').count(), 2);

  const download = page.waitForEvent('download');
  await page.getByRole('button', { name: 'MDBXを保存' }).click();
  const exported = await download;
  assert.equal(exported.suggestedFilename(), 'orders-edited.mdbx');
  const bytes = await readFile(await exported.path());
  const parts = unzipSync(bytes);
  assert.equal(JSON.parse(new TextDecoder().decode(parts['access/design.json'])).forms[0].layout.caption, '受注入力');
  assert.ok(parts['db/database.sqlite'].length > 0);

  const freshContext = await browser.newContext();
  const fresh = await freshContext.newPage();
  await ready(fresh);
  assert.equal(await fresh.getByRole('cell', { name: 'ブラウザー試験の注文' }).count(), 0);
  await fresh.locator('#file').setInputFiles({ name: exported.suggestedFilename(), mimeType: 'application/zip', buffer: bytes });
  await fresh.getByRole('row', { name: /ブラウザー試験の注文/ }).getByRole('cell', { name: '9', exact: true }).waitFor();
  assert.deepEqual(errors, []);
  console.log('MDBX: form/FK → insert → concurrent-write guard → reload → edit/search → export → reopen passed');
} finally {
  await browser.close();
}
