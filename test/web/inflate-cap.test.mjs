// Compressed envelope payloads and `?mz=` manifests must not expand without bound (deflate bomb).
import assert from 'node:assert/strict';
import test from 'node:test';
import { deflateRawSync } from 'node:zlib';
import { base64UrlEncode, decompressPayload, inflateRawCapped, MAX_DECOMPRESSED_BYTES } from '../../www/spot/cose-envelope.js';
import { decodeCompressedManifestParam } from '../../www/spot/tenant-setup.js';

const flagged = (body) => new Uint8Array([0x01, ...body]);

test('decompressPayload refuses a small deflate bomb', async () => {
  const bomb = deflateRawSync(Buffer.alloc(16 * 1024 * 1024)); // ~16 KiB -> 16 MiB
  assert.ok(bomb.length < 64 * 1024);
  await assert.rejects(decompressPayload(flagged(bomb)), /exceeds/);
});

test('decompressPayload keeps ordinary payloads and honours the absolute cap', async () => {
  const json = new TextEncoder().encode(JSON.stringify({ rows: Array.from({ length: 2000 }, (_, i) => ({ i, v: 'x'.repeat(40) })) }));
  const out = await decompressPayload(flagged(deflateRawSync(json)));
  assert.deepEqual(out, json);
  const raw = new Uint8Array([0x00, 1, 2, 3]);
  assert.deepEqual(await decompressPayload(raw), new Uint8Array([1, 2, 3]));

  // Incompressible-ish data under the ratio but over an explicit cap is still refused.
  const random = new Uint8Array(4096);
  crypto.getRandomValues(random);
  await assert.rejects(inflateRawCapped(deflateRawSync(random), { maxBytes: 1024 }), /exceeds 1024 bytes/);
  assert.equal(MAX_DECOMPRESSED_BYTES, 64 * 1024 * 1024);
});

test('?mz= manifest param may not expand past 1 MiB', async () => {
  const manifest = { tenant_id: 't', form_id: 'f', version: 1, fields: [], pad: 'a'.repeat(2 * 1024 * 1024) };
  const mz = base64UrlEncode(deflateRawSync(Buffer.from(JSON.stringify(manifest))));
  await assert.rejects(decodeCompressedManifestParam(mz), /exceeds/);
});
