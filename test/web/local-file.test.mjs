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
  const picked = await pickLocalFile({}, {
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
  await pickLocalFile({}, {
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

test('supported suffixes that native filters reject do not disable the native picker', async () => {
  const inputOnlySuffixes = ['.acrobatsecuritysettings', '.sd-jwt'];
  const handle = {
    getFile: async () => ({ name: 'memo.md', arrayBuffer: async () => new Uint8Array([65]).buffer }),
  };
  let fallbackUsed = false;
  let nativeOptions;
  const picked = await pickLocalFile({}, {
    showOpenFilePicker: async (options) => {
      nativeOptions = options;
      const extensions = options.types.flatMap((group) => Object.values(group.accept).flat());
      // Model Chromium's validation at the native picker boundary: one invalid
      // suffix makes the whole call fail before a file can be selected.
      for (const suffix of extensions) {
        if (!suffix.startsWith('.') || suffix.endsWith('.') || suffix.length > 16 || /[^a-z0-9.+]/i.test(suffix)) {
          throw new TypeError(`Invalid picker extension: ${suffix}`);
        }
      }
      return [handle];
    },
    document: {
      createElement: () => {
        fallbackUsed = true;
        return { addEventListener: (event, fn) => { if (event === 'cancel') fn(); }, click() {} };
      },
    },
  });
  assert.equal(fallbackUsed, false);
  assert.equal(picked?.handle, handle);
  assert.equal(nativeOptions.excludeAcceptAllOption, false);
  assert.ok(nativeOptions.types.some((group) => group.accept['text/markdown']?.includes('.md')));
  assert.deepEqual(picked.bytes, new Uint8Array([65]));
  for (const suffix of inputOnlySuffixes) {
    assert.ok(acceptAttribute().split(',').includes(suffix), suffix);
    assert.ok(!nativeOptions.types.some((group) => Object.values(group.accept).flat().includes(suffix)), suffix);
  }
});

test('OpenDocument text, Lawtext, DICOM, Access, and structured preview formats are selectable in Web pickers', async () => {
  let pickerOptions;
  await pickLocalFile({}, {
    showOpenFilePicker: async (options) => {
      pickerOptions = options;
      return [{ getFile: async () => ({ name: 'sample.odt', arrayBuffer: async () => new ArrayBuffer(0) }) }];
    },
  });
  const offered = pickerOptions.types.flatMap((group) => Object.values(group.accept).flat());
  assert.deepEqual(
    [...new Set(offered.map((ext) => ext.replace(/^\./, '')))].sort(),
    OPEN_EXTENSIONS.filter((ext) => !['acrobatsecuritysettings', 'sd-jwt'].includes(ext)).sort(),
  );
  for (const extension of ['odt', 'ott', 'dcm', 'dicom', 'mdb', 'accdb', 'mdbx', 'sqlite', 'sqlite3', 'db', 'gpkg', 'sim', 'fgb', 'pmtiles', 'pb', 'rdf', 'owl', 'ttl', 'nt', 'nq', 'trig', 'h5', 'hdf5', 'he5', 'yaml', 'yml', 'toml', 'jsonl', 'parquet', 'jpg', 'jpeg', 'png', 'tif', 'tiff', 'heic', 'heif', 'cin', 'dpx', 'psd', 'exr', 'tga', 'jp2', 'j2k', 'j2c', 'jxl', 'lzh', '7z', 'jtd', 'hwp', 'hwpx', 'uot', 'wpd']) {
    assert.ok(OPEN_EXTENSIONS.includes(extension), `OPEN_EXTENSIONS missing ${extension}`);
    assert.ok(acceptAttribute().split(',').includes(`.${extension}`), `acceptAttribute missing .${extension}`);
    assert.ok(offered.includes(`.${extension}`), `picker types missing .${extension}`);
  }
  assert.ok(OPEN_EXTENSIONS.includes('lawtext'));
  assert.ok(FILE_HANDLER_GROUPS.some((g) => Object.values(g.accept).flat().includes('.lawtext')));
  assert.equal(mimeForFileName('sample.gpkg'), 'application/geopackage+sqlite3');
  assert.equal(mimeForFileName('sample.h5'), 'application/x-hdf');
  assert.equal(mimeForFileName('sample.hdf5'), 'application/x-hdf');
  assert.equal(mimeForFileName('sample.he5'), 'application/x-hdf');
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
  const result = await saveLocalFile('note.docx', 'application/octet-stream', new Uint8Array([1, 2, 3]), false, {}, handle);
  assert.deepEqual(result, { name: 'note.docx', method: 'inplace', handle });
  assert.equal(writes.length, 1);
  assert.deepEqual([...writes[0]], [1, 2, 3]);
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
  const result = await saveLocalFile('memo.md', 'text/markdown', new Uint8Array([9]), true, api);
  assert.equal(result.method, 'picker');
  assert.equal(result.name, 'memo.md');
  assert.equal(created.length, 1);
  assert.equal(result.handle?.name, 'memo.md');
});

test('Save As offers a native picker for UTF-8 Lawtext, text, and XML', async () => {
  for (const [name, suffix, type] of [
    ['規則.lawtext', '.lawtext', 'text/plain'],
    ['規則.law.txt', '.txt', 'text/plain'],
    ['memo.txt', '.txt', 'text/plain'],
    ['法令.xml', '.xml', 'application/xml'],
  ]) {
    const bytes = new TextEncoder().encode('第一条　本文');
    const written = [];
    const downloads = [];
    let actualAccept;
    let closed = 0;
    const handle = {
      name,
      queryPermission: async () => 'granted',
      createWritable: async () => ({
        write: async (value) => written.push(value),
        close: async () => { closed++; },
        abort: async () => {},
      }),
    };
    const api = {
      showSaveFilePicker: async ({ suggestedName, types }) => {
        assert.equal(suggestedName, name);
        actualAccept = types[0].accept;
        // File System Access rejects MIME parameters in a picker's accept keys.
        if (Object.keys(actualAccept).some((type) => type.includes(';'))) throw new TypeError('MIME parameters');
        return handle;
      },
      document: {
        createElement: () => ({ style: {}, click: () => downloads.push(name), remove() {} }),
        body: { appendChild() {} },
      },
    };
    const result = await saveLocalFile(name, `${type}; charset=utf-8`, bytes, true, api);
    assert.equal(result.method, 'picker', name);
    assert.equal(result.handle, handle);
    assert.deepEqual(actualAccept, { [type]: [suffix] });
    assert.deepEqual(written, [bytes]);
    assert.equal(closed, 1);
    assert.deepEqual(downloads, []);
  }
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
  const result = await saveLocalFile('out.docx', 'application/octet-stream', new Uint8Array([4]), false, api);
  assert.equal(result.method, 'download');
  assert.equal(clicks.length, 1);
  assert.equal(clicks[0].download, 'out.docx');
});

test('a cancelled save picker returns null', async () => {
  const err = new Error('cancelled');
  err.name = 'AbortError';
  const api = { showSaveFilePicker: async () => { throw err; } };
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
  const startup = installLaunchQueue((file) => { opened.push(file.name); }, api);
  deliver({ files: [handle] });
  assert.equal((await startup).handle, handle);
  assert.deepEqual(opened, []);

  deliver({ files: [handle] });
  await new Promise(setImmediate);
  assert.deepEqual(opened, ['note.md']);
  assert.deepEqual(
    await saveLocalFile('note.md', 'text/markdown', new Uint8Array([42]), false, {}, handle),
    { name: 'note.md', method: 'inplace', handle },
  );
  assert.deepEqual(written, [[42]]);

});

test('a file delivered after startup without a file is opened once', async () => {
  let deliver;
  const opened = [];
  const api = { launchQueue: { setConsumer: (consumer) => { deliver = consumer; } } };
  assert.equal(await installLaunchQueue((file) => { opened.push(file.name); }, api), null);
  deliver({
    files: [{ getFile: async () => ({ name: 'late.docx', arrayBuffer: async () => new ArrayBuffer(0) }) }],
  });
  await new Promise(setImmediate);
  assert.deepEqual(opened, ['late.docx']);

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
  const startup = installLaunchQueue((file) => { opened.push(file.name); }, api);
  const deadline = new Promise((resolve) => setTimeout(() => resolve('still reading'), 250));
  const first = await Promise.race([startup, deadline]);
  finishReading(new ArrayBuffer(0));
  assert.equal(first, 'still reading');
  assert.equal((await startup).handle, handle);
  assert.deepEqual(opened, []);

});

test('tracked CSV commits only the document handle with unchanged original bytes', async () => {
  const original = new Uint8Array([0xef, 0xbb, 0xbf, 49, 13, 10]);
  const edited = new Uint8Array([0xef, 0xbb, 0xbf, 50, 13, 10]);
  let disk = original;
  let pending;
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
  assert.equal(await writeTrackedCsv(handle, original, edited), true);
  assert.deepEqual(disk, edited);
  assert.equal(await writeTrackedCsv(handle, original, original), false);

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

test('same-named documents retain independent save destinations', async () => {
  const written = [[], []];
  const handles = written.map((writes) => ({
    name: 'sample.docx',
    createWritable: async () => ({
      write: async (bytes) => { writes.push([...bytes]); },
      close: async () => {},
    }),
  }));
  for (const index of [1, 0]) {
    const result = await saveLocalFile('sample.docx', 'application/octet-stream',
      new Uint8Array([index]), false, {}, handles[index]);
    assert.equal(result.handle, handles[index]);
  }
  assert.deepEqual(written, [[[0]], [[1]]]);
});
