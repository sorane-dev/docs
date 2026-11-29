// SPDX-License-Identifier: AGPL-3.0-only
// Shared between the dataset page and the spreadsheet editor.

const cacheName = 'sorane-abr-town-v1';
const storageKey = new URL('./datasets/abr-town-registration', import.meta.url).href;
const manifestHeader = 'X-ABR-Manifest';

export async function readAbrRegistration() {
  return (await caches.open(cacheName)).match(storageKey);
}

export function abrRegistrationManifest(response: Response) {
  return JSON.parse(decodeURIComponent(response.headers.get(manifestHeader) ?? ''));
}

export async function saveAbrRegistration(buffer: ArrayBuffer, manifest: unknown) {
  const cache = await caches.open(cacheName);
  await cache.put(storageKey, new Response(buffer, {
    headers: { [manifestHeader]: encodeURIComponent(JSON.stringify(manifest)) },
  }));
}

export async function removeAbrRegistration() {
  await (await caches.open(cacheName)).delete(storageKey);
}
