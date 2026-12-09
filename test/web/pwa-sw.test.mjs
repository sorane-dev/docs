// SPDX-License-Identifier: AGPL-3.0-only
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { runInNewContext } from 'node:vm';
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

test('sw.template.js drops synthesized br headers and caches fallbackChunks only when /pkg/br/ fails', async () => {
  const source = readFileSync(new URL('../../www/sw.template.js', import.meta.url), 'utf8');
  assert.equal(source.includes('brotliWasmFromCache'), false);
  assert.equal(source.includes("headers.set('Content-Encoding', 'br')"), false);

  const hashA = 'a'.repeat(64);
  const hashB = 'b'.repeat(64);
  const hashC = 'c'.repeat(64);
  const precache = {
    version: '1',
    revision: 'testrev1',
    urls: [
      './',
      './index.html',
      `./pkg/br/${hashA}.wasm`,
      `./pkg/wasm-br.${hashA}.bin`,
    ],
    fallbackChunks: [
      `./pkg/ibis_office_app_bg.${hashB}.chunk`,
      `./pkg/ibis_office_app_bg.${hashC}.chunk`,
    ],
  };

  async function runScenario(onlineFetch) {
    const stores = new Map();
    const keyFor = (req) => new URL(typeof req === 'string' ? req : req.url, origin).href;
    const caches = {
      open: async (name) => {
        if (!stores.has(name)) stores.set(name, new Map());
        const map = stores.get(name);
        return {
          put: async (req, res) => { map.set(keyFor(req), res); },
          match: async (req) => map.get(keyFor(req)),
        };
      },
      keys: async () => Array.from(stores.keys()),
      delete: async (name) => stores.delete(name),
    };
    const listeners = new Map();
    const fetched = [];
    let currentFetch = onlineFetch;
    const self = {
      location: { origin },
      clients: { claim: async () => {} },
      skipWaiting: () => {},
      addEventListener: (type, handler) => listeners.set(type, handler),
    };
    const script = source.replace(
      '/* __PRECACHE_JSON__ */',
      `self.__SORANE_PRECACHE = ${JSON.stringify(precache)};`,
    );
    runInNewContext(script, {
      self,
      caches,
      URL,
      Headers,
      Response,
      fetch: async (input, init) => {
        const pathname = new URL(typeof input === 'string' ? input : input.url, origin).pathname;
        fetched.push(pathname);
        return currentFetch(pathname, init);
      },
    });
    const waitPromises = [];
    listeners.get('install')({ waitUntil: (p) => waitPromises.push(p) });
    await Promise.all(waitPromises);
    const cacheMap = stores.get('sorane-docs-testrev1');
    const dispatchFetch = async (pathname) => {
      let responsePromise;
      listeners.get('fetch')({
        request: {
          method: 'GET',
          url: origin + pathname,
          mode: 'cors',
          destination: '',
          headers: new Headers(),
        },
        respondWith: (p) => { responsePromise = p; },
      });
      return responsePromise;
    };
    return {
      cacheMap,
      fetched,
      setFetch: (next) => { currentFetch = next; },
      dispatchFetch,
    };
  }

  // Static host: /pkg/br/<sha>.wasm returns 404; install must cache fallbackChunks.
  const staticHost = await runScenario(async (pathname) => {
    if (pathname.startsWith('/pkg/br/')) return new Response('missing', { status: 404 });
    return new Response(`body:${pathname}`, { status: 200 });
  });
  assert.equal(staticHost.fetched.some((p) => p.includes('wasm-br.')), false);
  assert.equal(staticHost.cacheMap.has(`${origin}/`), true);
  assert.equal(staticHost.cacheMap.has(`${origin}/index.html`), true);
  assert.equal(staticHost.cacheMap.has(`${origin}/pkg/br/${hashA}.wasm`), false);
  assert.equal(staticHost.cacheMap.has(`${origin}/pkg/ibis_office_app_bg.${hashB}.chunk`), true);
  assert.equal(staticHost.cacheMap.has(`${origin}/pkg/ibis_office_app_bg.${hashC}.chunk`), true);

  staticHost.setFetch(async () => { throw new TypeError('Failed to fetch'); });
  const chunkRes = await staticHost.dispatchFetch(`/pkg/ibis_office_app_bg.${hashB}.chunk`);
  assert.equal(chunkRes.status, 200);
  assert.equal(await chunkRes.text(), `body:/pkg/ibis_office_app_bg.${hashB}.chunk`);
  await assert.rejects(() => staticHost.dispatchFetch(`/pkg/br/${hashA}.wasm`), /Failed to fetch/);

  // Cloudflare Worker: /pkg/br/<sha>.wasm returns 200; install must skip fallbackChunks.
  const workerHost = await runScenario(async (pathname) => {
    return new Response(`worker:${pathname}`, { status: 200 });
  });
  assert.equal(workerHost.fetched.some((p) => p.includes('wasm-br.')), false);
  assert.equal(workerHost.fetched.some((p) => p.endsWith('.chunk')), false);
  assert.equal(workerHost.cacheMap.has(`${origin}/pkg/br/${hashA}.wasm`), true);
  assert.equal(workerHost.cacheMap.has(`${origin}/pkg/ibis_office_app_bg.${hashB}.chunk`), false);

  workerHost.setFetch(async () => { throw new TypeError('Failed to fetch'); });
  const brRes = await workerHost.dispatchFetch(`/pkg/br/${hashA}.wasm`);
  assert.equal(brRes.status, 200);
  assert.equal(await brRes.text(), `worker:/pkg/br/${hashA}.wasm`);
});
