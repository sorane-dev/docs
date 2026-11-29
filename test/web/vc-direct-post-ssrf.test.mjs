// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import test from 'node:test';
import { validateRelayTargetUri } from '../../worker/vc-direct-post.js';

test('VC relay refuses private and reserved IPv6 targets, including IPv4-mapped forms', () => {
  const refused = [
    'https://[::1]/cb',
    'https://[0:0:0:0:0:0:0:1]/cb',
    'https://[::]/cb',
    'https://[::ffff:127.0.0.1]/cb',
    'https://[::ffff:7f00:1]/cb',
    'https://[::ffff:a9fe:a9fe]/latest/meta-data',
    'https://[::ffff:10.0.0.1]/cb',
    'https://[::127.0.0.1]/cb',
    'https://[64:ff9b::a9fe:a9fe]/cb',
    'https://[64:ff9b:1::1]/cb',
    'https://[2002:7f00:1::]/cb',
    'https://[fe80::1]/cb',
    'https://[fe90::1]/cb',
    'https://[febf::1]/cb',
    'https://[fec0::1]/cb',
    'https://[fc00::1]/cb',
    'https://[fd12:3456::1]/cb',
    'https://[ff02::1]/cb',
    'https://127.0.0.1/cb',
    'https://0x7f.1/cb',
    'https://169.254.169.254/cb',
  ];
  for (const uri of refused) {
    assert.equal(validateRelayTargetUri(uri).ok, false, uri);
  }
});

test('VC relay still accepts public targets', () => {
  for (const uri of [
    'https://verifier.example.com/cb',
    'https://[2606:4700:4700::1111]/cb',
    'https://[64:ff9b::808:808]/cb',
    'https://8.8.8.8/cb',
  ]) {
    assert.equal(validateRelayTargetUri(uri).ok, true, uri);
  }
});
