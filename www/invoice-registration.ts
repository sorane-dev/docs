// SPDX-License-Identifier: AGPL-3.0-only

const cacheName = 'sorane-invoice-v1';
const key = new URL('./datasets/invoice-registration', import.meta.url);
const maxSize = 64 * 1024 * 1024;

async function registration() {
  return (await caches.open(cacheName)).match(key);
}

export async function invoiceRegistrationStatus() {
  return (await registration())?.headers.get('X-Invoice-Snapshot') ?? undefined;
}

export async function loadInvoiceRegistration() {
  const response = await registration();
  return response ? new Uint8Array(await response.arrayBuffer()) : undefined;
}

export async function saveInvoiceRegistration(file: File) {
  if (file.size > maxSize) throw new Error('登録データは64 MiBまでです');
  const reader = file.stream().pipeThrough(new DecompressionStream('gzip')).getReader();
  const header = new Uint8Array(16);
  let size = 0;
  let expected = 0;
  let snapshot = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      if (size < header.length) header.set(value.subarray(0, header.length - size), size);
      size += value.length;
      if (!expected && size >= header.length) {
        if (new TextDecoder().decode(header.subarray(0, 8)) !== 'IBISINV1') {
          throw new Error('対応していない登録データです');
        }
        const fields = new DataView(header.buffer);
        snapshot = fields.getUint32(8, true);
        const rows = fields.getUint32(12, true);
        if (rows === 0 || rows > 16_000_000) throw new Error('登録データの件数が不正です');
        expected = header.length + rows * 16;
      }
      if (expected && size > expected) throw new Error('登録データのサイズが不正です');
    }
  } finally {
    await reader.cancel();
    reader.releaseLock();
  }
  if (!expected || size !== expected) throw new Error('登録データが途中で切れています');
  const day = String(snapshot).padStart(8, '0');
  const label = `${day.slice(0, 4)}-${day.slice(4, 6)}-${day.slice(6)}`;
  const date = new Date(label);
  if (!Number.isFinite(date.valueOf()) || date.toISOString().slice(0, 10) !== label) {
    throw new Error('基準日が不正です');
  }
  await (await caches.open(cacheName)).put(key, new Response(file, {
    headers: { 'X-Invoice-Snapshot': label },
  }));
}

export async function removeInvoiceRegistration() {
  await (await caches.open(cacheName)).delete(key);
}
