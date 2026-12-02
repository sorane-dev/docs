// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import test from 'node:test';
import { localAxes, unpackTile } from '../../www/mesh-preview/plateau.js';

test('B3DM separates its GLB and RTC center from the feature and batch tables', () => {
  const feature = Buffer.from('{"RTC_CENTER":{"byteOffset":4}}  ');
  const glb = Buffer.alloc(20);
  glb.write('glTF');
  glb.writeUInt32LE(2, 4);
  glb.writeUInt32LE(glb.length, 8);
  const bytes = Buffer.alloc(28 + feature.length + 16 + 5 + glb.length);
  bytes.write('b3dm');
  bytes.writeUInt32LE(1, 4);
  bytes.writeUInt32LE(bytes.length, 8);
  bytes.writeUInt32LE(feature.length, 12);
  bytes.writeUInt32LE(16, 16);
  bytes.writeUInt32LE(5, 20);
  feature.copy(bytes, 28);
  [6378137, 0, 0].forEach((x, i) => bytes.writeFloatLE(x, 32 + feature.length + 4 * i));
  glb.copy(bytes, 28 + feature.length + 21);
  const buffer = Uint8Array.from(bytes).buffer;
  assert.deepEqual(unpackTile(buffer).center, [6378137, 0, 0]);
  assert.deepEqual(Buffer.from(unpackTile(buffer).glb), glb);
  assert.throws(() => unpackTile(buffer.slice(0, -1)));
});

test('local axes turn Earth-fixed coordinates into a Y-up view', () => {
  assert.deepEqual(localAxes([6378137, 0, 0]).map((row) => row.map((x) => x + 0)), [
    [0, 1, 0], [1, 0, 0], [0, 0, -1],
  ]);
  assert.equal(localAxes([0, 0, 0]), null);
});
