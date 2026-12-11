// SPDX-License-Identifier: AGPL-3.0-only

const cacheName = 'sorane-corporate-v1';
const root = new URL('./datasets/corporate-v1/', import.meta.url);
const key = new URL('./datasets/corporate-registration', import.meta.url);
const header = 'X-Corporate-Manifest';
const types = ['numbers', 'names', 'name_ids', 'addresses', 'address_ids'] as const;

type Part = { filename: string; bytes: number; sha256: string };
type Manifest = {
  dataset: 'nta-corporate';
  format_version: 1;
  snapshot_date: string;
  rows: number;
  assets: Record<'numbers' | 'names' | 'name_ids', Part> & Partial<Record<'addresses' | 'address_ids', Part>>;
};

function manifestOf(value: Manifest): Manifest {
  if (value?.dataset !== 'nta-corporate' || value.format_version !== 1 ||
      !Number.isSafeInteger(value.rows) || value.rows <= 0 ||
      !/^\d{4}-\d{2}-\d{2}$/.test(value.snapshot_date)) {
    throw new Error('対応していない法人データセットです');
  }
  if (Boolean(value.assets?.addresses) !== Boolean(value.assets?.address_ids)) {
    throw new Error('所在地の配布情報が不完全です');
  }
  for (const type of types) {
    const asset = value.assets?.[type];
    if (!asset && (type === 'addresses' || type === 'address_ids')) continue;
    if (!asset || asset.filename !== `${type.replace('_','-')}.zst` ||
        !/^[0-9a-f]{64}$/.test(asset.sha256) || !Number.isSafeInteger(asset.bytes) ||
        asset.bytes <= 0 || asset.bytes > (type === 'numbers' ? 2 : 24) * 1024 * 1024) {
      throw new Error('法人データセットの配布情報が不正です');
    }
  }
  return value;
}

function cachedManifest(response: Response) {
  return manifestOf(JSON.parse(decodeURIComponent(response.headers.get(header) ?? '')));
}

async function lookup() {
  return (await caches.open(cacheName)).match(key);
}

export async function corporateRegistrationStatus() {
  const response = await lookup();
  return response ? cachedManifest(response) : undefined;
}

export async function loadCorporateRegistration(): Promise<[
  Uint8Array, Uint8Array, Uint8Array, Uint8Array, Uint8Array
] | undefined> {
  const response = await lookup();
  if (!response) return undefined;
  const { assets } = cachedManifest(response);
  const bytes = new Uint8Array(await response.arrayBuffer());
  let offset = 0;
  const take = (type: typeof types[number]) => {
    const start = offset;
    offset += assets[type]?.bytes ?? 0;
    return bytes.subarray(start, offset);
  };
  const bundle = [take('numbers'), take('names'), take('name_ids'), take('addresses'), take('address_ids')] as const;
  if (bytes.length !== offset) throw new Error('法人データセットのサイズが一致しません');
  return [...bundle];
}

async function fetchPart(name: string) {
  const response = await fetch(new URL(name, root), { cache: 'no-cache' });
  if (!response.ok) throw new Error(`配布ファイルを取得できません（${response.status}）`);
  return response;
}

export async function registerCorporate() {
  const manifest = manifestOf(await (await fetchPart('manifest.json')).json());
  const parts: ArrayBuffer[] = [];
  for (const type of types) {
    const asset = manifest.assets[type];
    if (!asset) continue;
    const buffer = await (await fetchPart(asset.filename)).arrayBuffer();
    if (buffer.byteLength !== asset.bytes) throw new Error('法人データセットのサイズが一致しません');
    const expectedRaw = asset.sha256;
    const colon = expectedRaw.indexOf(':');
    const algRaw = colon > 0 ? expectedRaw.slice(0, colon).toLowerCase() : 'sha256';
    const expectedHex = (colon > 0 ? expectedRaw.slice(colon + 1) : expectedRaw).toLowerCase();
    const webCryptoAlg = algRaw === 'sha384' ? 'SHA-384' : algRaw === 'sha512' ? 'SHA-512' : 'SHA-256';
    const digest = new Uint8Array(await crypto.subtle.digest(webCryptoAlg, buffer));
    const hash = Array.from(digest, byte => byte.toString(16).padStart(2, '0')).join('');
    if (hash !== expectedHex) throw new Error(`法人データセットの ${webCryptoAlg} が一致しません`);
    parts.push(buffer);
  }
  const cache = await caches.open(cacheName);
  await cache.put(key, new Response(new Blob(parts), {
    headers: { [header]: encodeURIComponent(JSON.stringify(manifest)) },
  }));
}

export async function removeCorporate() {
  await (await caches.open(cacheName)).delete(key);
}
