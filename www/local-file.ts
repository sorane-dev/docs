// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
// File System Access API helpers: open/save local files, with a download fallback.

export type PickedLocalFile = {
  name: string;
  bytes: Uint8Array;
  handle?: FileSystemFileHandle;
};

export type SaveLocalResult = {
  name: string;
  method: 'inplace' | 'picker' | 'download';
  handle?: FileSystemFileHandle;
};

// File picker groups and MIME map are kept in sync with
// `crates/ibis-formats/src/format_registry.rs` (`web_open` and `mime_by_ext`).

export const FILE_HANDLER_GROUPS: { description: string; accept: Record<string, string[]> }[] = [
  {
    description: 'Word',
    accept: {
      'application/vnd.openxmlformats-officedocument.wordprocessingml.document': ['.docx', '.docm', '.dotx', '.dotm'],
      'application/msword': ['.doc', '.dot'],
    },
  },
  {
    description: 'Excel',
    accept: {
      'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet': ['.xlsx', '.xlsm', '.xltx', '.xltm'],
      'application/vnd.ms-excel.sheet.binary.macroEnabled.12': ['.xlsb'],
      'application/vnd.ms-excel': ['.xls', '.xlk'],
      'text/csv': ['.csv'],
      'text/tab-separated-values': ['.tsv', '.tab'],
    },
  },
  {
    description: 'PowerPoint',
    accept: {
      'application/vnd.openxmlformats-officedocument.presentationml.presentation': ['.pptx', '.pptm', '.ppsx', '.ppsm', '.potx', '.potm'],
      'application/vnd.ms-powerpoint': ['.ppt', '.pps', '.pot'],
    },
  },
  {
    description: 'Markdown',
    accept: { 'text/markdown': ['.md', '.markdown'] },
  },
  {
    description: 'Lawtext',
    accept: { 'text/plain': ['.lawtext', '.txt'] },
  },
  {
    description: 'XML, XBRL and Project XML',
    accept: {
      'application/xml': ['.xml', '.etax', '.xtx', '.mspdi', '.bpmn'],
      'application/xbrl+xml': ['.xbrl'],
    },
  },
  {
    description: 'OpenDocument',
    accept: {
      'application/vnd.oasis.opendocument.text': ['.odt', '.ott'],
      'application/vnd.oasis.opendocument.spreadsheet': ['.ods', '.ots'],
      'application/vnd.oasis.opendocument.presentation': ['.odp', '.otp'],
    },
  },
  {
    description: 'DocuWorks',
    accept: {
      'application/vnd.fujifilm.docuworks': ['.xdw'],
      'application/vnd.fujifilm.docuworks.binder': ['.xbd'],
    },
  },
  {
    description: 'Other documents',
    accept: {
      'application/vnd.visio': ['.vsdx'],
      'application/epub+zip': ['.epub'],
      'application/pdf': ['.pdf'],
      'image/tiff': ['.tif', '.tiff'],
      'application/vnd.fujitsu.oasys': ['.oas'],
      'application/vnd.fujitsu.oasys2': ['.oa2'],
    },
  },
];

const OPEN_FILE_GROUPS = [
  ...FILE_HANDLER_GROUPS,
  {
    description: 'Certificates and signature evidence',
    accept: {
      'application/octet-stream': [
        '.cer', '.crt', '.der', '.pem', '.crl', '.ocsp', '.orq', '.ors', '.p7b', '.p7c',
        '.p7s', '.p7m', '.cms', '.tsq', '.tsr', '.tst', '.csr', '.req', '.asn1',
        '.acrobatsecuritysettings',
        '.sigstore', '.intoto', '.jwk', '.jwks', '.pub', '.asc', '.pgp', '.gpg', '.sig',
        '.jades', '.jws', '.jose', '.lote',
      ],
    },
  },
  {
    description: 'Legacy & Fixed-Layout Documents',
    accept: {
      'application/octet-stream': ['.jtd', '.jtt', '.jttc', '.hwp', '.hwpx', '.uot', '.wpd', '.wp6', '.ofd', '.xps', '.oxps'],
    },
  },
  {
    description: 'CAD / BIM',
    accept: { 'application/octet-stream': ['.dxf', '.sfc', '.p21', '.p2z', '.sfz', '.jww', '.ifc'] },
  },
  {
    description: 'GIS',
    accept: {
      'application/octet-stream': ['.las', '.laz', '.shp', '.dbf', '.gpkg', '.sim', '.fgb', '.pmtiles', '.pb'],
      'application/xml': ['.gml', '.citygml', '.gpx'],
      'application/geo+json': ['.geojson'],
      'application/vnd.google-earth.kml+xml': ['.kml'],
      'application/vnd.google-earth.kmz': ['.kmz'],
      'application/zip': ['.zip'],
    },
  },
  {
    description: 'HDF5 scientific data',
    accept: { 'application/x-hdf': ['.h5', '.hdf5', '.he5'] },
  },
  {
    description: 'Structured Data, Medical & Production Images',
    accept: {
      'application/json': ['.json', '.jsonld', '.jsonl', '.ndjson', '.ipynb', '.sd-jwt'],
      'image/jpeg': ['.jpg', '.jpeg'],
      'image/png': ['.png'],
      'audio/wav': ['.wav', '.mp3', '.m4a', '.aac', '.ogg', '.flac'],
      'application/octet-stream': ['.yaml', '.yml', '.toml', '.parquet', '.arrow', '.ipc', '.feather', '.sql', '.rdf', '.owl', '.ttl', '.nt', '.nq', '.trig', '.mdb', '.accdb', '.mde', '.accde', '.mdbx', '.sqlite', '.sqlite3', '.db', '.dcm', '.dicom', '.mdoc', '.heic', '.heif', '.cin', '.dpx', '.exr', '.psd', '.tga', '.jp2', '.j2k', '.j2c', '.jxl', '.lzh', '.7z'],
    },
  },
];

// Keep these lists in sync with `crates/ibis-formats/src/format_registry.rs`
// (`web_open` and `mime_by_ext`). A unit test in that module fails if they drift.
export const OPEN_EXTENSIONS: readonly string[] = Array.from(
  new Set(
    OPEN_FILE_GROUPS.flatMap((group) =>
      Object.values(group.accept).flat().map((ext) => ext.replace(/^\./, '')),
    ),
  ),
);

// File System Access rejects the entire picker configuration for an invalid
// suffix. Its filters accept up to 16 ASCII characters, including the leading
// dot, and allow only letters, digits, dots and '+', never a trailing dot.
// Keep other suffixes in the HTML input filter and the native "All files" view.
const NATIVE_OPEN_FILE_GROUPS = OPEN_FILE_GROUPS.flatMap(({ description, accept }) => {
  const entries = Object.entries(accept).flatMap(([mime, suffixes]) => {
    const supported = suffixes.filter((suffix) =>
      suffix.startsWith('.') && !suffix.endsWith('.') && suffix.length <= 16 && !/[^a-z0-9.+]/i.test(suffix),
    );
    return supported.length ? [[mime, supported] as const] : [];
  });
  return entries.length ? [{ description, accept: Object.fromEntries(entries) }] : [];
});

const MIME_BY_EXT: Record<string, string> = {
  docx: 'application/vnd.openxmlformats-officedocument.wordprocessingml.document',
  docm: 'application/vnd.openxmlformats-officedocument.wordprocessingml.document',
  dotx: 'application/vnd.openxmlformats-officedocument.wordprocessingml.template',
  dotm: 'application/vnd.openxmlformats-officedocument.wordprocessingml.template',
  doc: 'application/msword',
  oas: 'application/vnd.fujitsu.oasys',
  oa2: 'application/vnd.fujitsu.oasys2',
  dot: 'application/msword',
  xlsx: 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
  xlsm: 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
  xltx: 'application/vnd.openxmlformats-officedocument.spreadsheetml.template',
  xltm: 'application/vnd.openxmlformats-officedocument.spreadsheetml.template',
  xls: 'application/vnd.ms-excel',
  csv: 'text/csv',
  tsv: 'text/tab-separated-values',
  tab: 'text/tab-separated-values',
  pptx: 'application/vnd.openxmlformats-officedocument.presentationml.presentation',
  pptm: 'application/vnd.openxmlformats-officedocument.presentationml.presentation',
  ppsx: 'application/vnd.openxmlformats-officedocument.presentationml.slideshow',
  md: 'text/markdown',
  markdown: 'text/markdown',
  lawtext: 'text/plain; charset=utf-8',
  txt: 'text/plain; charset=utf-8',
  xml: 'application/xml; charset=utf-8',
  etax: 'application/xml; charset=utf-8',
  xtx: 'application/xml; charset=utf-8',
  xbrl: 'application/xbrl+xml',
  bpmn: 'application/xml',
  mspdi: 'application/xml; charset=utf-8',
  vsdx: 'application/vnd.ms-visio.drawing.main+xml',
  pdf: 'application/pdf',
  jpg: 'image/jpeg',
  jpeg: 'image/jpeg',
  png: 'image/png',
  tif: 'image/tiff',
  tiff: 'image/tiff',
  epub: 'application/epub+zip',
  ods: 'application/vnd.oasis.opendocument.spreadsheet',
  odp: 'application/vnd.oasis.opendocument.presentation',
  gpkg: 'application/geopackage+sqlite3',
  h5: 'application/x-hdf',
  hdf5: 'application/x-hdf',
  he5: 'application/x-hdf',
};

export function mimeForFileName(name: string): string {
  const ext = name.includes('.') ? name.slice(name.lastIndexOf('.') + 1).toLowerCase() : '';
  return MIME_BY_EXT[ext] ?? 'application/octet-stream';
}

export function hasFileSystemAccess(api: {
  showOpenFilePicker?: unknown;
  showSaveFilePicker?: unknown;
} = globalThis as unknown as { showOpenFilePicker?: unknown; showSaveFilePicker?: unknown }): boolean {
  return typeof api.showOpenFilePicker === 'function' && typeof api.showSaveFilePicker === 'function';
}

export function acceptAttribute(): string {
  return OPEN_EXTENSIONS.map((ext) => `.${ext}`).join(',');
}

export async function fileFromHandle(handle: FileSystemFileHandle): Promise<PickedLocalFile> {
  const file = await handle.getFile();
  return { name: file.name, bytes: new Uint8Array(await file.arrayBuffer()), handle };
}

type PickerWindow = Window & {
  showOpenFilePicker?: (options?: unknown) => Promise<FileSystemFileHandle[]>;
  showSaveFilePicker?: (options?: unknown) => Promise<FileSystemFileHandle>;
};

function isAbort(error: unknown): boolean {
  return typeof error === 'object' && error !== null && (error as { name?: string }).name === 'AbortError';
}

export async function pickLocalFile(
  options: { accept?: string } = {},
  api: PickerWindow = window,
): Promise<PickedLocalFile | null> {
  if (!options.accept && typeof api.showOpenFilePicker === 'function') {
    try {
      const [handle] = await api.showOpenFilePicker({
        id: 'sorane-docs-open',
        multiple: false,
        types: NATIVE_OPEN_FILE_GROUPS,
        excludeAcceptAllOption: false,
      });
      return await fileFromHandle(handle);
    } catch (error) {
      if (isAbort(error)) return null;
      // Fall through to the input picker when the API is present but refused.
    }
  }
  return pickWithInput(options.accept ?? acceptAttribute(), api.document);
}

function pickWithInput(accept: string, doc: Document | undefined): Promise<PickedLocalFile | null> {
  const documentRef = doc ?? document;
  return new Promise((resolve, reject) => {
    const input = documentRef.createElement('input');
    input.type = 'file';
    if (accept) input.accept = accept;
    input.addEventListener('change', () => {
      const file = input.files?.[0];
      if (!file) {
        resolve(null);
        return;
      }
      file.arrayBuffer().then((buffer) => resolve({ name: file.name, bytes: new Uint8Array(buffer) }), reject);
    });
    input.addEventListener('cancel', () => resolve(null));
    input.click();
  });
}

export async function queryHandlePermission(
  handle: FileSystemFileHandle,
  mode: 'read' | 'readwrite' = 'read',
): Promise<boolean> {
  const withPerm = handle as FileSystemFileHandle & {
    queryPermission?: (descriptor: { mode: string }) => Promise<PermissionState>;
    requestPermission?: (descriptor: { mode: string }) => Promise<PermissionState>;
  };
  if (typeof withPerm.queryPermission !== 'function') return true;
  const current = await withPerm.queryPermission({ mode });
  if (current === 'granted') return true;
  if (typeof withPerm.requestPermission !== 'function') return false;
  return (await withPerm.requestPermission({ mode })) === 'granted';
}

export async function queryReadPermission(handle: FileSystemFileHandle): Promise<boolean> {
  return queryHandlePermission(handle, 'read');
}

export async function queryWritePermission(handle: FileSystemFileHandle): Promise<boolean> {
  return queryHandlePermission(handle, 'readwrite');
}

export async function writeHandle(handle: FileSystemFileHandle, bytes: Uint8Array): Promise<void> {
  if (!(await queryWritePermission(handle))) {
    throw new Error('Write permission was not granted');
  }
  const writable = await handle.createWritable();
  try {
    await writable.write(bytes as BufferSource);
    await writable.close();
  } catch (error) {
    await writable.abort().catch(() => undefined);
    throw error;
  }
}

export function downloadBytes(name: string, mime: string, bytes: Uint8Array, doc: Document = document): void {
  const url = URL.createObjectURL(new Blob([bytes as BlobPart], { type: mime }));
  const link = doc.createElement('a');
  link.href = url;
  link.download = name;
  link.style.display = 'none';
  doc.body.appendChild(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(url), 30000);
}

// A stream commits on close. Check the original again immediately before
// committing so an external change during preparation aborts the write.
export async function writeTrackedCsv(
  handle: FileSystemFileHandle,
  original: Uint8Array,
  bytes: Uint8Array,
): Promise<boolean> {
  const expected = original.slice();
  const replacement = bytes.slice();
  const unchanged = async () => {
    const file = await handle.getFile();
    if (file.size !== expected.length) return false;
    return new Uint8Array(await file.arrayBuffer()).every((value, index) => value === expected[index]);
  };
  if (!(await queryWritePermission(handle))) throw new Error('Write permission was not granted');
  if (!(await unchanged())) return false;
  const options: FileSystemCreateWritableOptions & { mode: 'exclusive' } = { keepExistingData: false, mode: 'exclusive' };
  const stream = await handle.createWritable(options);
  try {
    await stream.write(replacement);
    if (!(await unchanged())) {
      await stream.abort();
      return false;
    }
    await stream.close();
    return true;
  } catch (error) {
    await stream.abort().catch(() => {});
    throw error;
  }
}

export async function saveLocalFile(
  name: string,
  mime: string,
  bytes: Uint8Array,
  saveAs: boolean,
  api: PickerWindow = window,
  original?: FileSystemFileHandle,
): Promise<SaveLocalResult | null> {
  const copy = bytes.slice();
  const contentType = mime || mimeForFileName(name);
  const ext = name.includes('.') ? name.slice(name.lastIndexOf('.') + 1).toLowerCase() : '';
  const tabularText = ['csv', 'tsv', 'tab'].includes(ext) || /\.(csv|tsv|tab)$/i.test(original?.name ?? '');
  // Delimited text needs a byte-checked write through writeTrackedCsv.
  if (!saveAs && original && !tabularText) {
    try {
      await writeHandle(original, copy);
      return { name: original.name || name, method: 'inplace', handle: original };
    } catch (error) {
      if (isAbort(error)) return null;
      // Permission or a missing file: try a picker or a download next.
    }
  }
  if (typeof api.showSaveFilePicker === 'function') {
    let handle: FileSystemFileHandle | undefined;
    // The picker accepts a bare MIME type, not content parameters such as charset.
    const pickerType = contentType.split(';', 1)[0].trim();
    try {
      handle = await api.showSaveFilePicker({
        id: 'sorane-docs-save',
        suggestedName: name,
        types: ext
          ? [{ description: name, accept: { [pickerType]: [`.${ext}`] } }]
          : FILE_HANDLER_GROUPS,
      });
    } catch (error) {
      if (isAbort(error)) return null;
    }
    if (handle) {
      if (tabularText && original && await original.isSameEntry(handle)) {
        throw new Error('Cannot save a copy over the original CSV. Use Save instead.');
      }
      try {
        await writeHandle(handle, copy);
        return { name: handle.name || name, method: 'picker', handle };
      } catch (error) {
        if (isAbort(error)) return null;
      }
    }
  }
  downloadBytes(name, contentType, copy, api.document);
  return { name, method: 'download' };
}

export async function handleFromDropItem(item: { getAsFileSystemHandle?: () => Promise<FileSystemHandle | null> } | DataTransferItem): Promise<FileSystemFileHandle | null> {
  const candidate = item as { getAsFileSystemHandle?: () => Promise<FileSystemHandle | null> };
  if (typeof candidate.getAsFileSystemHandle !== 'function') return null;
  const handle = await candidate.getAsFileSystemHandle();
  if (handle && handle.kind === 'file') return handle as FileSystemFileHandle;
  return null;
}

type LaunchParams = { files?: FileSystemFileHandle[] };
type LaunchQueue = { setConsumer: (consumer: (params: LaunchParams) => void) => void };

export function installLaunchQueue(
  onFile: (file: PickedLocalFile) => void,
  api: { launchQueue?: LaunchQueue } = window as unknown as { launchQueue?: LaunchQueue },
): Promise<PickedLocalFile | null> {
  return new Promise((resolve) => {
    const queue = api.launchQueue;
    if (!queue || typeof queue.setConsumer !== 'function') {
      resolve(null);
      return;
    }
    let resolved = false;
    const finish = (file: PickedLocalFile | null) => {
      if (resolved) {
        if (file) onFile(file);
        return;
      }
      resolved = true;
      resolve(file);
    };
    // Wait briefly for a launch event, but let a delivered file finish reading.
    const launchTimeout = setTimeout(() => finish(null), 200);
    queue.setConsumer((params) => {
      clearTimeout(launchTimeout);
      void (async () => {
        const handle = params.files?.[0];
        if (!handle) {
          finish(null);
          return;
        }
        try {
          finish(await fileFromHandle(handle));
        } catch {
          finish(null);
        }
      })();
    });
  });
}
