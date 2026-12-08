// SPDX-License-Identifier: AGPL-3.0-only
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  acceptAttribute,
  downloadBytes,
  hasFileSystemAccess,
  installLaunchQueue,
  mimeForFileName,
  pickLocalFile,
  saveLocalFile,
  writeTrackedCsv,
  setCurrentHandle,
  getCurrentHandle,
  FILE_HANDLER_GROUPS,
  OPEN_EXTENSIONS,
} from '../../www/local-file.js';

test('mime types and openable extensions cover Office and Markdown', () => {
  assert.equal(mimeForFileName('note.docx'), 'application/vnd.openxmlformats-officedocument.wordprocessingml.document');
  assert.equal(mimeForFileName('sheet.xlsx'), 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet');
  assert.equal(mimeForFileName('deck.pptx'), 'application/vnd.openxmlformats-officedocument.presentationml.presentation');
  assert.equal(mimeForFileName('memo.md'), 'text/markdown');
  assert.ok(OPEN_EXTENSIONS.includes('docx'));
  assert.ok(OPEN_EXTENSIONS.includes('md'));
  assert.ok(acceptAttribute().includes('.docx'));
  assert.ok(FILE_HANDLER_GROUPS.some((g) => g.description === 'Markdown'));
});

test('TIFF files are selectable in both Web file pickers', () => {
  const pickerExtensions = FILE_HANDLER_GROUPS.flatMap((group) => group.accept['image/tiff'] ?? []);
  for (const extension of ['tif', 'tiff']) {
    assert.ok(acceptAttribute().split(',').includes(`.${extension}`));
    assert.ok(pickerExtensions.includes(`.${extension}`));
    assert.equal(mimeForFileName(`map.${extension}`), 'image/tiff');
  }
});

test('DocuWorks files are selectable in both Web file pickers', () => {
  const docuWorks = FILE_HANDLER_GROUPS.find((group) => group.description === 'DocuWorks');
  for (const extension of ['xdw', 'xbd']) {
    assert.ok(OPEN_EXTENSIONS.includes(extension));
    assert.ok(acceptAttribute().split(',').includes(`.${extension}`));
    assert.ok(Object.values(docuWorks.accept).flat().includes(`.${extension}`));
  }
});

test('CAD and GIS files are selectable in both Web file pickers', async () => {
  let pickerOptions;
  const path = 'survey.geojson';
  const picked = await pickLocalFile({ remember: false }, {
    showOpenFilePicker: async (options) => {
      pickerOptions = options;
      return [{ getFile: async () => ({ name: path, arrayBuffer: async () => new ArrayBuffer(0) }) }];
    },
  });
  assert.equal(picked.name, path);

  const offered = pickerOptions.types.flatMap((group) => Object.values(group.accept).flat());
  for (const extension of ['dxf', 'sfc', 'p21', 'p2z', 'sfz', 'jww', 'ifc', 'gml', 'citygml', 'geojson', 'las', 'laz', 'shp', 'dbf', 'kml', 'kmz', 'gpx', 'zip']) {
    assert.ok(acceptAttribute().split(',').includes(`.${extension}`), extension);
    assert.ok(offered.includes(`.${extension}`), extension);
  }
});

test('HDF5 containers are selectable in both Web file pickers', async () => {
  let pickerOptions;
  await pickLocalFile({ remember: false }, {
    showOpenFilePicker: async (options) => {
      pickerOptions = options;
      return [{ getFile: async () => ({ name: 'scene.h5', arrayBuffer: async () => new ArrayBuffer(0) }) }];
    },
  });
  const offered = pickerOptions.types.flatMap((group) => Object.values(group.accept).flat());
  for (const extension of ['.h5', '.hdf5', '.he5']) {
    assert.ok(acceptAttribute().split(',').includes(extension), extension);
    assert.ok(offered.includes(extension), extension);
  }
});

test('OASYS documents are selectable in both Web file pickers', () => {
  for (const [extension, mime] of [
    ['oas', 'application/vnd.fujitsu.oasys'],
    ['oa2', 'application/vnd.fujitsu.oasys2'],
  ]) {
    const suffix = `.${extension}`;
    assert.equal(mimeForFileName(`sample.${extension.toUpperCase()}`), mime);
    assert.ok(acceptAttribute().split(',').includes(suffix));
    assert.ok(FILE_HANDLER_GROUPS.some((group) => group.accept[mime]?.includes(suffix)));
  }
});

test('OpenDocument text, Lawtext, DICOM, Access, and structured preview formats are selectable in Web pickers', async () => {
  let pickerOptions;
  await pickLocalFile({ remember: false }, {
    showOpenFilePicker: async (options) => {
      pickerOptions = options;
      return [{ getFile: async () => ({ name: 'sample.odt', arrayBuffer: async () => new ArrayBuffer(0) }) }];
    },
  });
  const offered = pickerOptions.types.flatMap((group) => Object.values(group.accept).flat());
  for (const extension of ['odt', 'ott', 'dcm', 'dicom', 'mdb', 'accdb', 'yaml', 'yml', 'toml', 'jsonl', 'parquet', 'heic', 'jtd', 'hwp', 'hwpx', 'uot', 'wpd']) {
    assert.ok(OPEN_EXTENSIONS.includes(extension), `OPEN_EXTENSIONS missing ${extension}`);
    assert.ok(acceptAttribute().split(',').includes(`.${extension}`), `acceptAttribute missing .${extension}`);
    assert.ok(offered.includes(`.${extension}`), `picker types missing .${extension}`);
  }
  assert.ok(OPEN_EXTENSIONS.includes('lawtext'));
  assert.ok(FILE_HANDLER_GROUPS.some((g) => Object.values(g.accept).flat().includes('.lawtext')));
});

test('XML, XBRL and Project XML can be selected in both Web file pickers', () => {
  for (const extension of ['xml', 'xbrl', 'mspdi']) {
    assert.ok(acceptAttribute().split(',').includes('.' + extension));
    assert.ok(FILE_HANDLER_GROUPS.some(group => Object.values(group.accept).flat().includes('.' + extension)));
  }
  assert.equal(mimeForFileName('report.xbrl'), 'application/xbrl+xml');
});

test('File System Access is detected only when both pickers exist', () => {
  assert.equal(hasFileSystemAccess({}), false);
  assert.equal(hasFileSystemAccess({ showOpenFilePicker: () => {}, showSaveFilePicker: () => {} }), true);
});

test('save in place uses the kept handle when permission is granted', async () => {
  const writes = [];
  const handle = {
    name: 'note.docx',
    queryPermission: async () => 'granted',
    createWritable: async () => ({
      write: async (bytes) => { writes.push(bytes); },
      close: async () => {},
      abort: async () => {},
    }),
  };
  setCurrentHandle(handle);
  const result = await saveLocalFile('note.docx', 'application/octet-stream', new Uint8Array([1, 2, 3]), false, {});
  assert.deepEqual(result, { name: 'note.docx', method: 'inplace' });
  assert.equal(writes.length, 1);
  assert.deepEqual([...writes[0]], [1, 2, 3]);
  setCurrentHandle(null);
  assert.equal(getCurrentHandle(), null);
});

test('save as uses the save picker when File System Access is available', async () => {
  const created = [];
  const api = {
    showSaveFilePicker: async ({ suggestedName }) => {
      const handle = {
        name: suggestedName,
        queryPermission: async () => 'granted',
        createWritable: async () => ({
          write: async (bytes) => { created.push({ name: suggestedName, bytes }); },
          close: async () => {},
          abort: async () => {},
        }),
      };
      return handle;
    },
  };
  setCurrentHandle(null);
  const result = await saveLocalFile('memo.md', 'text/markdown', new Uint8Array([9]), true, api);
  assert.equal(result.method, 'picker');
  assert.equal(result.name, 'memo.md');
  assert.equal(created.length, 1);
  assert.equal(getCurrentHandle()?.name, 'memo.md');
  setCurrentHandle(null);
});

test('Safari-style fallback downloads when no file picker exists', async () => {
  const clicks = [];
  const api = {
    document: {
      createElement: (tag) => {
        const el = { tag, style: {}, click: () => clicks.push(el), remove() {} };
        return el;
      },
      body: { appendChild() {} },
    },
  };
  setCurrentHandle(null);
  const result = await saveLocalFile('out.docx', 'application/octet-stream', new Uint8Array([4]), false, api);
  assert.equal(result.method, 'download');
  assert.equal(clicks.length, 1);
  assert.equal(clicks[0].download, 'out.docx');
});

test('a cancelled save picker returns null', async () => {
  const err = new Error('cancelled');
  err.name = 'AbortError';
  const api = { showSaveFilePicker: async () => { throw err; } };
  setCurrentHandle(null);
  assert.equal(await saveLocalFile('a.docx', 'application/octet-stream', new Uint8Array([1]), true, api), null);
});

test('the startup file and subsequent OS launches each reach the editor once', async () => {
  let deliver;
  const opened = [];
  const handle = {
    name: 'note.md',
    getFile: async () => ({ name: 'note.md', arrayBuffer: async () => new ArrayBuffer(0) }),
    queryPermission: async () => 'granted',
    createWritable: async () => ({
      write: async (bytes) => { written.push([...bytes]); },
      close: async () => {},
    }),
  };
  const written = [];
  const api = { launchQueue: { setConsumer: (consumer) => { deliver = consumer; } } };
  try {
    const startup = installLaunchQueue((file) => { opened.push(file.name); }, api);
    deliver({ files: [handle] });
    assert.equal((await startup).handle, handle);
    assert.deepEqual(opened, []);

    deliver({ files: [handle] });
    await new Promise(setImmediate);
    assert.deepEqual(opened, ['note.md']);
    assert.deepEqual(
      await saveLocalFile('note.md', 'text/markdown', new Uint8Array([42]), false, {}),
      { name: 'note.md', method: 'inplace' },
    );
    assert.deepEqual(written, [[42]]);
  } finally {
    setCurrentHandle(null);
  }
});

test('a file delivered after startup without a file is opened once', async () => {
  let deliver;
  const opened = [];
  const api = { launchQueue: { setConsumer: (consumer) => { deliver = consumer; } } };
  try {
    assert.equal(await installLaunchQueue((file) => { opened.push(file.name); }, api), null);
    deliver({
      files: [{ getFile: async () => ({ name: 'late.docx', arrayBuffer: async () => new ArrayBuffer(0) }) }],
    });
    await new Promise(setImmediate);
    assert.deepEqual(opened, ['late.docx']);
  } finally {
    setCurrentHandle(null);
  }
});

test('PWA file association gives each selected file its own editor window', () => {
  const manifest = JSON.parse(readFileSync(new URL('../../www/manifest.webmanifest', import.meta.url), 'utf8'));
  for (const extension of ['.docx', '.xlsx', '.pptx', '.md']) {
    const handler = manifest.file_handlers.find(({ accept }) => Object.values(accept).flat().includes(extension));
    assert.equal(handler?.launch_type, 'multiple-clients', extension);
  }
});

test('the startup deadline only waits for delivery, not for reading a local file', async () => {
  let finishReading;
  const read = new Promise((resolve) => { finishReading = resolve; });
  const opened = [];
  const handle = { getFile: async () => ({ name: 'large.pptx', arrayBuffer: () => read }) };
  const api = { launchQueue: { setConsumer: (consumer) => consumer({ files: [handle] }) } };
  try {
    const startup = installLaunchQueue((file) => { opened.push(file.name); }, api);
    const deadline = new Promise((resolve) => setTimeout(() => resolve('still reading'), 250));
    const first = await Promise.race([startup, deadline]);
    finishReading(new ArrayBuffer(0));
    assert.equal(first, 'still reading');
    assert.equal((await startup).handle, handle);
    assert.deepEqual(opened, []);
  } finally {
    setCurrentHandle(null);
  }
});

test('tracked CSV commits only the document handle with unchanged original bytes', async () => {
  const original = new Uint8Array([0xef, 0xbb, 0xbf, 49, 13, 10]);
  const edited = new Uint8Array([0xef, 0xbb, 0xbf, 50, 13, 10]);
  let disk = original;
  let pending;
  const wrongHandle = { name: 'sample.csv', createWritable: async () => assert.fail('unrelated handle') };
  const handle = {
    name: 'sample.csv',
    getFile: async () => new Blob([disk]),
    createWritable: async (options) => {
      assert.equal(options.mode, 'exclusive');
      return {
        write: async (bytes) => { pending = bytes; },
        close: async () => { disk = pending; },
        abort: async () => assert.fail('unchanged original'),
      };
    },
  };
  setCurrentHandle(wrongHandle);
  try {
    assert.equal(await writeTrackedCsv(handle, original, edited), true);
    assert.deepEqual(disk, edited);
    assert.equal(await writeTrackedCsv(handle, original, original), false);
  } finally {
    setCurrentHandle(null);
  }
});

test('tracked CSV aborts when the file changes before close', async () => {
  const original = new Uint8Array([1, 2]);
  const external = new Uint8Array([1, 3]);
  let disk = original;
  let aborted = false;
  const handle = {
    getFile: async () => new Blob([disk]),
    createWritable: async () => ({
      write: async () => { disk = external; },
      close: async () => assert.fail('external changes must not be replaced'),
      abort: async () => { aborted = true; },
    }),
  };
  assert.equal(await writeTrackedCsv(handle, original, new Uint8Array([1, 4])), false);
  assert.equal(aborted, true);
  assert.deepEqual(disk, external);
});

test('CSV Save As refuses an alias of the original before writing', async () => {
  const target = { name: 'sample.csv', createWritable: async () => assert.fail('original must stay intact') };
  const original = { isSameEntry: async (handle) => handle === target };
  await assert.rejects(
    saveLocalFile('sample.csv', 'text/csv', new Uint8Array([1]), true, {
      showSaveFilePicker: async () => target,
    }, original),
    /Cannot save a copy over the original CSV/,
  );
});
