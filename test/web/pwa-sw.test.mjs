// SPDX-License-Identifier: AGPL-3.0-only
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { registerServiceWorker } from '../../www/pwa-register.js';
import {
  cacheName,
  isImmutableAsset,
  isOurCache,
  isNavigationRequest,
  shouldBypass,
  shouldSkipWaiting,
  offlineFallbackUrl,
} from '../../www/pwa-sw-logic.js';

const origin = 'https://docs.sorane.dev';

test('cache names are versioned and old caches can be recognized', () => {
  assert.equal(cacheName('abc123'), 'sorane-docs-abc123');
  assert.ok(isOurCache('sorane-docs-abc123'));
  assert.equal(isOurCache('workbox-precache'), false);
});

test('API, auth, file, AI, and cross-origin requests bypass the cache', () => {
  const get = { method: 'GET' };
  assert.equal(shouldBypass(get, new URL('/manifest.webmanifest', origin), origin), false);
  assert.equal(shouldBypass(get, new URL('/sw.js', origin), origin), true);
  assert.equal(shouldBypass({ method: 'POST' }, new URL('/pkg/x', origin), origin), true);
  assert.equal(shouldBypass(get, new URL('https://example.com/pkg/x'), origin), true);
  for (const path of ['/auth/github/login', '/api/github/file', '/files/doc.docx', '/ai/complete']) {
    assert.equal(shouldBypass(get, new URL(path, origin), origin), true, path);
  }
});

test('hashed wasm and font files are immutable; HTML is a navigation', () => {
  assert.ok(isImmutableAsset('/pkg/ibis_office_app_bg.' + 'a'.repeat(64) + '.chunk'));
  assert.ok(isImmutableAsset('/pkg/br/' + 'b'.repeat(64) + '.wasm'));
  assert.ok(isImmutableAsset('/fonts/ACGJMincho/base.6b0d2674671a.ttf'));
  assert.equal(isImmutableAsset('/main.js'), false);
  assert.equal(isImmutableAsset('/index.html'), false);
  assert.ok(isNavigationRequest({ mode: 'navigate' }));
  assert.ok(isNavigationRequest({ destination: 'document' }));
  assert.ok(isNavigationRequest({ headers: { get: (n) => n === 'accept' ? 'text/html,application/xhtml+xml' : null } }));
  assert.equal(isNavigationRequest({ destination: 'script', headers: { get: () => '*/*' } }), false);
  assert.equal(offlineFallbackUrl(), './offline.html');
});

test('skipWaiting runs only when the page asks', () => {
  assert.equal(shouldSkipWaiting('SKIP_WAITING'), true);
  assert.equal(shouldSkipWaiting({ type: 'SKIP_WAITING' }), true);
  assert.equal(shouldSkipWaiting('install'), false);
  assert.equal(shouldSkipWaiting(undefined), false);
});

test('PWA update waits for saved documents before activation and reload', async (t) => {
  class Element extends EventTarget {
    children = [];
    append(...children) { this.children.push(...children); }
    appendChild(child) { this.append(child); }
    replaceChildren() { this.children = []; }
    setAttribute() {}
  }
  const body = new Element();
  const document = {
    body,
    documentElement: { lang: 'en' },
    getElementById: (id) => body.children.find((element) => element.id === id),
    createElement: () => new Element(),
  };
  const messages = [];
  const waiting = { state: 'installed', postMessage: (message) => { messages.push(message); } };
  const registration = Object.assign(new EventTarget(), { waiting, update: async () => {} });
  const serviceWorker = Object.assign(new EventTarget(), { register: async () => registration });
  const navigator = Object.getOwnPropertyDescriptor(globalThis, 'navigator');
  Object.defineProperty(globalThis, 'navigator', { configurable: true, value: { onLine: true, serviceWorker } });
  globalThis.window = new EventTarget();
  t.after(() => {
    Object.defineProperty(globalThis, 'navigator', navigator);
    delete globalThis.window;
  });
  let dirty = true;
  let reloads = 0;
  await registerServiceWorker({
    document,
    scriptUrl: '/sw.js',
    reload: () => { reloads += 1; },
    hasUnsavedChanges: () => dirty,
  });
  const [message, button] = document.getElementById('pwa-update-banner').children;
  const clickUpdate = () => button.dispatchEvent(new Event('click'));
  clickUpdate();
  assert.deepEqual(messages, []);
  assert.match(message.textContent, /Save your changes/);

  dirty = false;
  clickUpdate();
  assert.deepEqual(messages, [{ type: 'SKIP_WAITING' }]);
  assert.equal(reloads, 0);

  // An edit made during activation must still prevent the reload.
  dirty = true;
  waiting.state = 'activated';
  serviceWorker.dispatchEvent(new Event('controllerchange'));
  assert.equal(reloads, 0);
  dirty = false;
  clickUpdate();
  assert.equal(reloads, 1);
  assert.equal(messages.length, 1);
});
