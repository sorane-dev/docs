// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import test from 'node:test';
import { redirectLegacyHost } from '../../worker/legacy-redirect.js';

test('redirectLegacyHost issues 301 from ibis.sorane.dev to docs.sorane.dev preserving path and query', () => {
  const res = redirectLegacyHost(new Request('https://ibis.sorane.dev/editor.html?foo=bar'));
  assert.ok(res);
  assert.equal(res.status, 301);
  assert.equal(res.headers.get('location'), 'https://docs.sorane.dev/editor.html?foo=bar');

  const passThrough = redirectLegacyHost(new Request('https://docs.sorane.dev/editor.html?foo=bar'));
  assert.equal(passThrough, null);
});
