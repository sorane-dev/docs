// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
// Standalone browser AutoRecover snapshot storage backed by a dedicated IndexedDB.
// Embedded SaaS hosts (`hostLoader`) bypass this module completely so host origins stay isolated.

export const AUTORECOVER_DB_NAME = 'ibisoffice-autorecover';
export const AUTORECOVER_DB_VERSION = 1;
export const AUTORECOVER_STORE = 'files';
export const AUTORECOVER_MAX_ENTRIES = 32;

const ALLOWED_EXTENSIONS = new Set(['docx', 'xlsx', 'pptx', 'md', 'ods', 'odp']);

export type AutoRecoverMeta = {
  name: string;
  modifiedMs: number;
  sizeBytes: number;
};

type StoredSnapshot = AutoRecoverMeta & {
  bytes: Uint8Array;
};

export type AutoRecoverIdb = {
  open: (name: string, version: number) => IDBOpenDBRequest;
};

function hasAllowedExtension(name: string): boolean {
  const dot = name.lastIndexOf('.');
  if (dot <= 0 || dot === name.length - 1) return false;
  return ALLOWED_EXTENSIONS.has(name.slice(dot + 1).toLowerCase());
}

function sanitizeFileName(raw: string): string {
  const trimmed = raw.trim().replace(/[\\/]/g, '_');
  return trimmed.slice(0, 200);
}

function openAutoRecoverDb(api: AutoRecoverIdb = indexedDB): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const req = api.open(AUTORECOVER_DB_NAME, AUTORECOVER_DB_VERSION);
    req.onupgradeneeded = () => {
      const db = req.result;
      if (!db.objectStoreNames.contains(AUTORECOVER_STORE)) {
        db.createObjectStore(AUTORECOVER_STORE, { keyPath: 'name' });
      }
    };
    req.onerror = () => reject(req.error ?? new Error('failed to open autorecover IndexedDB'));
    req.onsuccess = () => resolve(req.result);
  });
}

function readAllRecords(db: IDBDatabase): Promise<StoredSnapshot[]> {
  return new Promise((resolve, reject) => {
    const req = db.transaction(AUTORECOVER_STORE, 'readonly').objectStore(AUTORECOVER_STORE).getAll();
    req.onsuccess = () => {
      const list = Array.isArray(req.result) ? (req.result as StoredSnapshot[]) : [];
      resolve(
        list.filter(
          (row) =>
            row &&
            typeof row.name === 'string' &&
            hasAllowedExtension(row.name) &&
            row.bytes instanceof Uint8Array,
        ),
      );
    };
    req.onerror = () => reject(req.error ?? new Error('failed to list autorecover records'));
  });
}

export async function putAutoRecoverSnapshot(
  rawName: string,
  bytes: Uint8Array,
  modifiedMs = Date.now(),
  api: AutoRecoverIdb = indexedDB,
): Promise<void> {
  const name = sanitizeFileName(rawName);
  if (!name || !hasAllowedExtension(name)) {
    throw new Error('unsupported autorecover snapshot filename');
  }
  // Clone bytes out of transient WASM linear memory before persisting to IndexedDB.
  const cloned = new Uint8Array(bytes.byteLength);
  cloned.set(bytes);
  const record: StoredSnapshot = {
    name,
    bytes: cloned,
    modifiedMs: Number.isFinite(modifiedMs) && modifiedMs > 0 ? Math.floor(modifiedMs) : Date.now(),
    sizeBytes: cloned.byteLength,
  };

  const db = await openAutoRecoverDb(api);
  const existing = await readAllRecords(db);
  const others = existing
    .filter((item) => item.name !== name)
    .sort((a, b) => b.modifiedMs - a.modifiedMs || b.name.localeCompare(a.name));
  const evict = others.slice(Math.max(0, AUTORECOVER_MAX_ENTRIES - 1)).map((item) => item.name);

  await new Promise<void>((resolve, reject) => {
    const tx = db.transaction(AUTORECOVER_STORE, 'readwrite');
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error ?? new Error('failed to write autorecover snapshot'));
    const store = tx.objectStore(AUTORECOVER_STORE);
    for (const stale of evict) {
      store.delete(stale);
    }
    store.put(record);
  });
}

export async function listAutoRecoverSnapshots(
  api: AutoRecoverIdb = indexedDB,
): Promise<AutoRecoverMeta[]> {
  try {
    const db = await openAutoRecoverDb(api);
    const records = await readAllRecords(db);
    return records
      .map(({ name, modifiedMs, sizeBytes }) => ({ name, modifiedMs, sizeBytes }))
      .sort((a, b) => b.modifiedMs - a.modifiedMs || b.name.localeCompare(a.name));
  } catch {
    return [];
  }
}

export async function getAutoRecoverSnapshot(
  rawName: string,
  api: AutoRecoverIdb = indexedDB,
): Promise<Uint8Array | null> {
  const name = sanitizeFileName(rawName);
  if (!name) return null;
  try {
    const db = await openAutoRecoverDb(api);
    const loaded = await new Promise<unknown>((resolve, reject) => {
      const req = db.transaction(AUTORECOVER_STORE, 'readonly').objectStore(AUTORECOVER_STORE).get(name);
      req.onsuccess = () => resolve(req.result);
      req.onerror = () => reject(req.error);
    });
    if (!loaded || typeof loaded !== 'object') return null;
    const bytes = (loaded as { bytes?: unknown }).bytes;
    if (bytes instanceof Uint8Array) {
      const out = new Uint8Array(bytes.byteLength);
      out.set(bytes);
      return out;
    }
    return null;
  } catch {
    return null;
  }
}

export async function deleteAutoRecoverSnapshot(
  rawName: string,
  api: AutoRecoverIdb = indexedDB,
): Promise<void> {
  const name = sanitizeFileName(rawName);
  if (!name) return;
  try {
    const db = await openAutoRecoverDb(api);
    await new Promise<void>((resolve, reject) => {
      const tx = db.transaction(AUTORECOVER_STORE, 'readwrite');
      tx.oncomplete = () => resolve();
      tx.onerror = () => reject(tx.error);
      tx.objectStore(AUTORECOVER_STORE).delete(name);
    });
  } catch {
    // Best-effort cleanup when IndexedDB is unavailable.
  }
}

export async function renameAutoRecoverSnapshot(
  rawOldName: string,
  rawNewName: string,
  modifiedMs = Date.now(),
  api: AutoRecoverIdb = indexedDB,
): Promise<boolean> {
  const oldName = sanitizeFileName(rawOldName);
  const newName = sanitizeFileName(rawNewName);
  if (!oldName || !newName || !hasAllowedExtension(newName)) return false;
  if (oldName === newName) return true;
  const bytes = await getAutoRecoverSnapshot(oldName, api);
  if (!bytes) return false;
  await putAutoRecoverSnapshot(newName, bytes, modifiedMs, api);
  await deleteAutoRecoverSnapshot(oldName, api);
  return true;
}
