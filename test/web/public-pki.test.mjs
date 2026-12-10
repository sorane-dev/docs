import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import catalog from '../../data/public-pki-sources.json' with { type: 'json' };
import { HELP_FILES } from '../../worker/help-content.js';
import { dispatchPublicPki } from '../../worker/public-pki.js';

const path = 'https://docs.sorane.dev/api/public-pki/eu-lotl/eu-lotl.xml';

test('the sample collection and gallery link to the public PKI catalog', () => {
  for (const [locale, files] of Object.entries(HELP_FILES)) {
    const help = files.find((file) => file.path === 'help/samples/index.md')?.content;
    assert.equal(help, readFileSync(new URL(`../../assets/help/${locale}/samples/index.md`, import.meta.url), 'utf8'));
    const ids = [...help.matchAll(/\[\[help\/samples\/public-pki\/([^|]+)\|/g)].map((match) => match[1]);
    assert.deepEqual(ids.sort(), catalog.map((source) => source.id).sort());
  }

  const gallery = readFileSync(new URL('../../www/gallery/index.html', import.meta.url), 'utf8');
  const section = gallery.match(/<section id="public-pki"[^>]*>([\s\S]*?)<\/section>/)?.[1];
  assert.ok(section);
  const links = [...section.matchAll(/href="([^"]+)"/g)].map((match) => {
    const url = new URL(match[1], path);
    return url.pathname === '/editor' ? url.searchParams.get('open') : url.href;
  });
  assert.deepEqual(links.sort(), catalog.map((source) => source.web
    ? `/api/public-pki/${source.id}/${source.name}`
    : source.url).sort());
});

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
