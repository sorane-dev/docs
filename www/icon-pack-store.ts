// IndexedDB persistence for user-installed SVG icon packs in the Web (WASM) edition.

const DB_NAME = 'sorane-icon-packs';
const DB_VERSION = 1;
const STORE_NAME = 'icons';

export interface StoredSvgIcon {
  key: string; // "<provider>:<service>"
  provider: string;
  service: string;
  svgText: string;
  updatedAt: number;
}

function openIconDb(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const req = indexedDB.open(DB_NAME, DB_VERSION);
    req.onupgradeneeded = () => {
      const db = req.result;
      if (!db.objectStoreNames.contains(STORE_NAME)) {
        const store = db.createObjectStore(STORE_NAME, { keyPath: 'key' });
        store.createIndex('provider', 'provider', { unique: false });
      }
    };
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
}

export async function saveIconToIndexedDb(
  provider: string,
  service: string,
  svgText: string,
): Promise<void> {
  if (!svgText.toLowerCase().includes('<svg') || svgText.length > 512 * 1024) {
    throw new Error('Invalid or oversized SVG icon');
  }
  const db = await openIconDb();
  const normProv = provider.trim().toLowerCase();
  const normSvc = service.trim().toLowerCase();
  const record: StoredSvgIcon = {
    key: `${normProv}:${normSvc}`,
    provider: normProv,
    service: normSvc,
    svgText,
    updatedAt: Date.now(),
  };
  await new Promise<void>((resolve, reject) => {
    const tx = db.transaction(STORE_NAME, 'readwrite');
    tx.objectStore(STORE_NAME).put(record);
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error);
  });
}

export async function loadAllIconsFromIndexedDb(): Promise<StoredSvgIcon[]> {
  const db = await openIconDb();
  return new Promise((resolve, reject) => {
    const tx = db.transaction(STORE_NAME, 'readonly');
    const req = tx.objectStore(STORE_NAME).getAll();
    req.onsuccess = () => resolve((req.result as StoredSvgIcon[]) || []);
    req.onerror = () => reject(req.error);
  });
}

export async function deleteProviderIconsFromIndexedDb(provider: string): Promise<void> {
  const db = await openIconDb();
  const normProv = provider.trim().toLowerCase();
  await new Promise<void>((resolve, reject) => {
    const tx = db.transaction(STORE_NAME, 'readwrite');
    const store = tx.objectStore(STORE_NAME);
    const idx = store.index('provider');
    const req = idx.openCursor(IDBKeyRange.only(normProv));
    req.onsuccess = () => {
      const cursor = req.result;
      if (cursor) {
        cursor.delete();
        cursor.continue();
      }
    };
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error);
  });
}
