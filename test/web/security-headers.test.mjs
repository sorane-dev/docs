// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import {
  DEFAULT_CSP,
  DEFAULT_HSTS,
  MESH_PREVIEW_CSP,
  applySecurityHeaders,
} from '../../worker/security-headers.js';

test('applySecurityHeaders sets Strict-CSP and security headers without overriding stricter route CSP', () => {
  const normal = applySecurityHeaders(
    new Request('https://docs.sorane.dev/'),
    new Response('<html></html>', { status: 200 }),
  );
  assert.equal(normal.headers.get('Strict-Transport-Security'), DEFAULT_HSTS);
  assert.equal(normal.headers.get('X-Content-Type-Options'), 'nosniff');
  assert.equal(normal.headers.get('Referrer-Policy'), 'no-referrer');
  assert.ok(normal.headers.get('Permissions-Policy')?.includes('camera=()'));
  assert.equal(normal.headers.get('X-Frame-Options'), 'DENY');
  assert.equal(normal.headers.get('Content-Security-Policy'), DEFAULT_CSP);
  assert.ok(!DEFAULT_CSP.includes("'unsafe-inline'"));
  assert.ok(!DEFAULT_CSP.includes("'unsafe-eval'"));
  assert.ok(DEFAULT_CSP.includes("'wasm-unsafe-eval'"));

  const mesh = applySecurityHeaders(
    new Request('https://docs.sorane.dev/mesh-preview/ifc-tab.html'),
    new Response('<html></html>', { status: 200 }),
  );
  assert.equal(mesh.headers.get('X-Frame-Options'), 'SAMEORIGIN');
  assert.equal(mesh.headers.get('Content-Security-Policy'), MESH_PREVIEW_CSP);
  assert.ok(MESH_PREVIEW_CSP.includes("'sha384-"));

  const download = applySecurityHeaders(
    new Request('https://docs.sorane.dev/api/google/drive/file?id=1'),
    new Response('x', {
      status: 200,
      headers: { 'Content-Security-Policy': "sandbox; default-src 'none'" },
    }),
  );
  assert.equal(download.headers.get('Content-Security-Policy'), "sandbox; default-src 'none'");

  const ws = { status: 101, headers: new Headers() };
  assert.equal(applySecurityHeaders(new Request('https://docs.sorane.dev/api/google/gemini/live'), ws), ws);
});

test('www/_headers and HTML entrypoints satisfy Strict-CSP and sandbox rules', async () => {
  const headersText = await readFile('www/_headers', 'utf8');
  assert.match(headersText, /Strict-Transport-Security:\s*max-age=63072000; includeSubDomains; preload/);
  assert.match(headersText, /X-Content-Type-Options:\s*nosniff/);
  assert.match(headersText, /Content-Security-Policy:\s*default-src 'self'/);
  assert.ok(!headersText.includes('unsafe-inline'));

  for (const htmlFile of ['www/index.html', 'www/editor.html', 'www/offline.html']) {
    const html = await readFile(htmlFile, 'utf8');
    assert.ok(!/<style\b/i.test(html), `${htmlFile} must not embed inline <style>`);
  }

  const ifc = await readFile('www/ifc-workspace.ts', 'utf8');
  assert.match(ifc, /setAttribute\('sandbox',\s*'allow-scripts allow-same-origin'\)/);

  const googleVault = await readFile('www/sorane-google-vault.ts', 'utf8');
  assert.match(googleVault, /geminiCheck\.checked\s*=\s*false/);
  assert.ok(!/geminiCheck\.checked\s*=\s*true/.test(googleVault));

  const geminiLive = await readFile('www/sorane-gemini-live.ts', 'utf8');
  const setupBlock = geminiLive.slice(
    geminiLive.indexOf('if (msg.setupComplete)'),
    geminiLive.indexOf('micSource = context.createMediaStreamSource'),
  );
  assert.ok(!setupBlock.includes('readInitialContext'), 'setupComplete must not auto-read/upload documents');
  assert.ok(!setupBlock.includes('socket.send('), 'setupComplete must not auto-send document content');
});
