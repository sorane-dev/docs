// SPDX-License-Identifier: AGPL-3.0-only
import test from 'node:test';
import assert from 'node:assert/strict';
import { downloadBlob } from '../../www/spot/export.js';

test('downloadBlob keeps the object URL alive until after the click returns', (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const events = [];
  const anchor = {
    style: {},
    click() { events.push(`click ${this.href} ${this.download}`); },
    remove() { events.push('remove'); },
  };
  const saved = { document: globalThis.document, create: URL.createObjectURL, revoke: URL.revokeObjectURL };
  globalThis.document = {
    createElement: (tag) => { assert.equal(tag, 'a'); return anchor; },
    body: { append: () => events.push('append') },
  };
  URL.createObjectURL = () => 'blob:test/1';
  URL.revokeObjectURL = (url) => events.push(`revoke ${url}`);
  try {
    downloadBlob(new Blob(['x']), 'a.csv', 1000);
    assert.deepEqual(events, ['append', 'click blob:test/1 a.csv', 'remove']);
    t.mock.timers.tick(999);
    assert.equal(events.includes('revoke blob:test/1'), false);
    t.mock.timers.tick(1);
    assert.equal(events.at(-1), 'revoke blob:test/1');
  } finally {
    globalThis.document = saved.document;
    URL.createObjectURL = saved.create;
    URL.revokeObjectURL = saved.revoke;
  }
});
