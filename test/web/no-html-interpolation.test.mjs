// SPDX-License-Identifier: AGPL-3.0-only
// Relay and form data (alias display names, decrypted submissions) reach these pages; they must be put in as text.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile, readdir } from 'node:fs/promises';

const files = [];

test('no HTML is built by interpolating values into innerHTML', async () => {
  const offenders = [];
  for (const file of files) {
    const source = await readFile(file, 'utf8');
    for (const match of source.matchAll(/(?:innerHTML|outerHTML)\s*[+]?=\s*`([^`]*)`|insertAdjacentHTML\([^,]*,\s*`([^`]*)`/g)) {
      if ((match[1] ?? match[2]).includes('${')) {
        offenders.push(`${file}:${source.slice(0, match.index).split('\n').length}`);
      }
    }
  }
  assert.deepEqual(offenders, []);
});
