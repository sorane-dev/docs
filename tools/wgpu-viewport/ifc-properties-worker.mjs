import { IfcAPI } from './node_modules/web-ifc/web-ifc-api.js';
import { describePart, formatSets, MAX_IFC_BYTES, openModel } from './ifc-properties.mjs';

const api = new IfcAPI();
let open;

async function openSource(source) {
  const response = await fetch(source, {redirect:'error'});
  if (!response.ok) throw new Error('Could not load the original IFC.');
  if (Number(response.headers.get('Content-Length')) > MAX_IFC_BYTES) {
    throw new Error('IFC exceeds the 128 MiB input limit.');
  }
  const reader = response.body.getReader();
  const chunks = [];
  let length = 0;
  for (;;) {
    const {value, done} = await reader.read();
    if (done) break;
    length += value.length;
    if (length > MAX_IFC_BYTES) {
      await reader.cancel();
      throw new Error('IFC exceeds the 128 MiB input limit.');
    }
    chunks.push(value);
  }
  const bytes = new Uint8Array(length);
  let offset = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, offset);
    offset += chunk.length;
  }
  api.SetWasmPath(new URL('./node_modules/web-ifc/', import.meta.url).href, true);
  await api.Init(undefined, true);
  return openModel(api, bytes);
}

self.onmessage = async ({data: {source, request, expressId, globalId}}) => {
  try {
    open ??= openSource(source).catch(error => {
      open = undefined;
      throw error;
    });
    const model = await open;
    const sets = await describePart(api, model, expressId, globalId);
    self.postMessage({ request, text: formatSets(sets) });
  } catch (error) {
    self.postMessage({ request, error: error.message || String(error) });
  }
};
