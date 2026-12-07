import assert from 'node:assert/strict';
import test from 'node:test';
import { dispatchPublicPki } from '../../worker/public-pki.js';

const path = 'https://docs.sorane.dev/api/public-pki/eu-lotl/eu-lotl.xml';

test('only registered public PKI files are fetched, without passing user credentials', async () => {
  const request = new Request(path, { headers: { Cookie: 'session=example', Authorization: 'Bearer example' } });
  const response = await dispatchPublicPki(request, async (url, init) => {
    assert.equal(url, 'https://ec.europa.eu/tools/lotl/eu-lotl.xml');
    assert.equal(init.redirect, 'manual');
    assert.equal(init.headers, undefined);
    return new Response('<fixture/>', { headers: { 'Set-Cookie': 'upstream=cookie' } });
  });
  assert.equal(response.status, 200);
  assert.equal(response.headers.get('Content-Type'), 'application/octet-stream');
  assert.equal(response.headers.get('Set-Cookie'), null);
  assert.equal(await response.text(), '<fixture/>');
  const unexpected = () => { throw new Error('unexpected egress'); };
  assert.equal((await dispatchPublicPki(new Request(path + '?url=https://example.org'), unexpected)).status, 404);
  assert.equal((await dispatchPublicPki(new Request(path, { method: 'POST' }), unexpected)).status, 405);
  assert.equal((await dispatchPublicPki(new Request('https://docs.sorane.dev/api/public-pki/adobe-aatl/tl12.acrobatsecuritysettings'), unexpected)).status, 404);
});

test('public PKI rejects upstream redirects and oversized streaming bodies', async () => {
  const request = new Request('https://docs.sorane.dev/api/public-pki/gpki-bridge/BCAself.der');
  const redirected = await dispatchPublicPki(request, async () => Response.redirect('https://example.org/'));
  assert.equal(redirected.status, 502);
  const oversized = await dispatchPublicPki(request, async () => new Response(new ReadableStream({
    start(controller) {
      controller.enqueue(new Uint8Array(200_000));
      controller.enqueue(new Uint8Array(100_000));
      controller.close();
    },
  })));
  assert.equal(oversized.status, 413);
});
