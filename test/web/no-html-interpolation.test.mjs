// SPDX-License-Identifier: AGPL-3.0-only
// Relay and form data (alias display names, decrypted submissions) reach these pages; they must be put in as text.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile, readdir } from 'node:fs/promises';

const files = [
  'www/sorane-webcrypto-vc.ts',
  'www/sorane-github-vault.ts',
];

test('no HTML is built by interpolating values into innerHTML', async () => {
  const offenders = [];
  for (const file of files) {
    const source = await readFile(file, 'utf8');
    for (const match of source.matchAll(/\.(?:innerHTML|outerHTML)\s*[+]?=|\binsertAdjacentHTML\s*\(/g)) {
      offenders.push(`${file}:${source.slice(0, match.index).split('\n').length}`);
    }
  }
  assert.deepEqual(offenders, []);
});
