import { IfcAPI } from 'web-ifc';
import { open } from 'node:fs/promises';
import { describePart, formatSets, MAX_IFC_BYTES, openModel } from './ifc-properties.mjs';

try {
  const [source, id, globalId] = process.argv.slice(2);
  const file = await open(source, 'r');
  let bytes;
  try {
    const size = (await file.stat()).size;
    if (size > MAX_IFC_BYTES) throw new Error('IFC exceeds the 128 MiB input limit.');
    bytes = new Uint8Array(size);
    for (let offset = 0; offset < size;) {
      const {bytesRead} = await file.read(bytes, offset, size - offset, offset);
      if (!bytesRead) throw new Error('IFC changed while reading.');
      offset += bytesRead;
    }
  } finally {
    await file.close();
  }
  const api = new IfcAPI();
  await api.Init(undefined, true);
  const model = openModel(api, bytes);
  try {
    console.log(formatSets(await describePart(api, model, Number(id), globalId)));
  } finally {
    api.CloseModel(model.model);
  }
} catch (error) {
  console.error(error.message || String(error));
  process.exitCode = 1;
}
