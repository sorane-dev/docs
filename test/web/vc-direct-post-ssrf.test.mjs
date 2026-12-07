// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import test from 'node:test';
import { dispatchVcDirectPost, validateRelayTargetUri } from '../../worker/vc-direct-post.js';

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
    'https://10.1.2.3/cb',
    'https://172.16.0.1/cb',
    'https://192.168.1.1/cb',
    'https://100.64.0.1/cb',
    'https://224.0.0.1/cb',
    'https://0.0.0.0/cb',
    'https://localhost/cb',
    'https://sub.localhost/cb',
    'https://printer.local/cb',
    'https://metadata.google.internal/cb',
    'http://verifier.example.com/cb',
    'https://user:pass@verifier.example.com/cb',
    'https://verifier.example.com/cb "quoted"',
    'not a url',
    '',
    'https://verifier.example.com/' + 'a'.repeat(2100),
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

test('dispatchVcDirectPost validates route, method, JSON payload, size limits, and relays upstream responses', async () => {
  // Unrelated path returns null
  assert.equal(await dispatchVcDirectPost(new Request('https://docs.sorane.dev/other')), null);

  // Non-POST returns 405
  const getRes = await dispatchVcDirectPost(new Request('https://docs.sorane.dev/api/vc/direct-post'));
  assert.equal(getRes.status, 405);

  // Invalid JSON / wrong field types return 400
  const badJson = await dispatchVcDirectPost(
    new Request('https://docs.sorane.dev/api/vc/direct-post', { method: 'POST', body: '{bad' }),
  );
  assert.equal(badJson.status, 400);

  const badFields = await dispatchVcDirectPost(
    new Request('https://docs.sorane.dev/api/vc/direct-post', {
      method: 'POST',
      body: JSON.stringify({ response_uri: 123, form_body: null }),
    }),
  );
  assert.equal(badFields.status, 400);

  // Oversized form_body returns 413
  const tooBigBody = await dispatchVcDirectPost(
    new Request('https://docs.sorane.dev/api/vc/direct-post', {
      method: 'POST',
      body: JSON.stringify({
        response_uri: 'https://verifier.example.com/cb',
        form_body: 'x'.repeat(512 * 1024 + 10),
      }),
    }),
  );
  assert.equal(tooBigBody.status, 413);

  // Blocked SSRF URI returns 400
  const blocked = await dispatchVcDirectPost(
    new Request('https://docs.sorane.dev/api/vc/direct-post', {
      method: 'POST',
      body: JSON.stringify({ response_uri: 'https://127.0.0.1/cb', form_body: 'vp_token=1' }),
    }),
  );
  assert.equal(blocked.status, 400);

  // Mock fetch for JSON redirect_uri, Location header, and upstream network failure
  const origFetch = globalThis.fetch;
  try {
    globalThis.fetch = async () =>
      new Response(JSON.stringify({ redirect_uri: 'https://verifier.example.com/done' }), { status: 200 });
    const okJson = await dispatchVcDirectPost(
      new Request('https://docs.sorane.dev/api/vc/direct-post', {
        method: 'POST',
        body: JSON.stringify({ response_uri: 'https://verifier.example.com/cb', form_body: 'vp_token=1' }),
      }),
    );
    assert.equal(okJson.status, 200);
    const okData = await okJson.json();
    assert.equal(okData.redirect_uri, 'https://verifier.example.com/done');
    assert.equal(okData.relayed, true);

    globalThis.fetch = async () =>
      new Response('', { status: 302, headers: { location: 'https://verifier.example.com/loc' } });
    const okLoc = await dispatchVcDirectPost(
      new Request('https://docs.sorane.dev/api/vc/direct-post', {
        method: 'POST',
        body: JSON.stringify({ response_uri: 'https://verifier.example.com/cb', form_body: 'vp_token=1' }),
      }),
    );
    assert.equal((await okLoc.json()).redirect_uri, 'https://verifier.example.com/loc');

    globalThis.fetch = async () => {
      throw new Error('upstream down');
    };
    const errRes = await dispatchVcDirectPost(
      new Request('https://docs.sorane.dev/api/vc/direct-post', {
        method: 'POST',
        body: JSON.stringify({ response_uri: 'https://verifier.example.com/cb', form_body: 'vp_token=1' }),
      }),
    );
    assert.equal(errRes.status, 502);
  } finally {
    globalThis.fetch = origFetch;
  }
});

