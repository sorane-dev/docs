// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
// Registers the service worker and shows a reload banner when a new version waits.

const BANNER_ID = 'pwa-update-banner';
const OFFLINE_ID = 'pwa-offline-banner';

export type RegisterOptions = {
  scriptUrl?: string;
  document?: Document;
  japanese?: boolean;
  reload?: () => void;
  hasUnsavedChanges?: () => boolean;
};

export function bannerText(kind: 'update' | 'offline', japanese: boolean): string {
  if (kind === 'update') {
    return japanese ? '新しいバージョンがあります。再読み込み' : 'A new version is available. Reload';
  }
  return japanese ? 'オフラインです。開いているファイルは編集できます。' : 'You are offline. Open local files can still be edited.';
}

function ensureBanner(doc: Document, id: string, className: string): HTMLElement {
  const existing = doc.getElementById(id);
  if (existing) return existing;
  const el = doc.createElement('div');
  el.id = id;
  el.className = className;
  el.hidden = true;
  doc.body.appendChild(el);
  return el;
}

function showUpdateBanner(
  options: RegisterOptions,
  onAccept: (showUnsaved: () => void) => void,
): void {
  const doc = options.document ?? document;
  const japanese = options.japanese ?? (doc.documentElement.lang || '').toLowerCase().startsWith('ja');
  const banner = ensureBanner(doc, BANNER_ID, 'pwa-banner pwa-banner-update');
  banner.replaceChildren();
  const message = doc.createElement('span');
  message.setAttribute('role', 'status');
  message.hidden = true;
  const showUnsaved = () => {
    message.textContent = japanese ? '再読み込みする前に変更を保存してください。' : 'Save your changes before reloading.';
    message.hidden = false;
  };
  const button = doc.createElement('button');
  button.type = 'button';
  button.textContent = bannerText('update', japanese);
  button.addEventListener('click', () => onAccept(showUnsaved));
  banner.append(message, button);
  banner.hidden = false;
}

export function showOfflineBanner(offline: boolean, options: RegisterOptions = {}): void {
  const doc = options.document ?? document;
  const japanese = options.japanese ?? (doc.documentElement.lang || '').toLowerCase().startsWith('ja');
  const banner = ensureBanner(doc, OFFLINE_ID, 'pwa-banner pwa-banner-offline');
  banner.replaceChildren();
  if (!offline) {
    banner.hidden = true;
    return;
  }
  const text = doc.createElement('span');
  text.textContent = bannerText('offline', japanese);
  banner.appendChild(text);
  banner.hidden = false;
}

export async function registerServiceWorker(options: RegisterOptions = {}): Promise<ServiceWorkerRegistration | null> {
  if (!('serviceWorker' in navigator)) return null;
  const scriptUrl = options.scriptUrl ?? new URL('./sw.js', document.baseURI).href;
  const registration = await navigator.serviceWorker.register(scriptUrl, { scope: './' });
  const reload = options.reload ?? (() => window.location.reload());
  // Reload only after the user accepts a waiting worker. The first claim()
  // also fires controllerchange and must not bounce the page.
  let reloadAfterActivation: (() => void) | undefined;
  navigator.serviceWorker.addEventListener('controllerchange', () => {
    const accepted = reloadAfterActivation;
    reloadAfterActivation = undefined;
    accepted?.();
  });
  const offerUpdate = () => {
    const waiting = registration.waiting;
    if (!waiting) return;
    showUpdateBanner(options, (showUnsaved) => {
      const reloadIfSaved = () => {
        if (options.hasUnsavedChanges?.()) {
          showUnsaved();
          return;
        }
        reload();
      };
      if (waiting.state === 'activated') {
        reloadIfSaved();
      } else if (options.hasUnsavedChanges?.()) {
        showUnsaved();
      } else if (!reloadAfterActivation) {
        reloadAfterActivation = reloadIfSaved;
        waiting.postMessage({ type: 'SKIP_WAITING' });
      }
    });
  };
  const watchInstalling = (worker: ServiceWorker | null) => {
    if (!worker) return;
    worker.addEventListener('statechange', () => {
      if (worker.state === 'installed' && navigator.serviceWorker.controller) {
        offerUpdate();
      }
    });
  };
  offerUpdate();
  watchInstalling(registration.installing);
  registration.addEventListener('updatefound', () => {
    watchInstalling(registration.installing);
  });
  if (navigator.onLine) void registration.update().catch(() => {});
  showOfflineBanner(!navigator.onLine, options);
  window.addEventListener('online', () => showOfflineBanner(false, options));
  window.addEventListener('offline', () => showOfflineBanner(true, options));
  return registration;
}
