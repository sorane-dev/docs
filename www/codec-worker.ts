// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
// Dedicated Web Worker running on-demand archive, production-image, and DICOM codecs
// (`ibis-codec-web`) off the main GPUI thread with a 60s idle TTL.

import init, {
  decode_dicom_jxl_png,
  decode_exr_rgba32f,
  decode_jpegls_png,
  decode_jxl_png,
  decode_psd_png,
  transcode_7z_to_zip,
} from './pkg/codec/ibis_codec_web.js';
import type { WorkerInboundMessage, WorkerOutboundMessage } from './worker-pool.js';

interface CodecParams {
  bytes: Uint8Array;
}

let wasmInitPromise: Promise<unknown> | null = null;
let queue: Promise<void> = Promise.resolve();
const cancelledIds = new Set<number>();

function ensureWasm(): Promise<unknown> {
  if (!wasmInitPromise) {
    wasmInitPromise = init().catch((err) => {
      wasmInitPromise = null;
      throw err;
    });
  }
  return wasmInitPromise;
}

function send(msg: WorkerOutboundMessage, transfer?: Transferable[]): void {
  if (transfer && transfer.length > 0) {
    self.postMessage(msg, { transfer });
  } else {
    self.postMessage(msg);
  }
}

async function runCodec(method: string, bytes: Uint8Array): Promise<Uint8Array> {
  await ensureWasm();
  switch (method) {
    case 'psd':
      return decode_psd_png(bytes);
    case 'exr':
      return decode_exr_rgba32f(bytes);
    case 'jxl':
      return decode_jxl_png(bytes);
    case 'dicom-jxl':
      return decode_dicom_jxl_png(bytes);
    case 'jpegls':
      return decode_jpegls_png(bytes);
    case '7z':
      return transcode_7z_to_zip(bytes);
    default:
      throw new Error(`Unknown codec worker method: ${method}`);
  }
}

self.onmessage = (event: MessageEvent<WorkerInboundMessage>) => {
  const msg = event.data;
  if (!msg || typeof msg !== 'object' || typeof msg.id !== 'number') return;
  if (msg.type === 'cancel') {
    cancelledIds.add(msg.id);
    return;
  }
  if (msg.type !== 'call') return;

  queue = queue.then(async () => {
    if (cancelledIds.has(msg.id)) {
      cancelledIds.delete(msg.id);
      return;
    }
    try {
      const params = msg.params as CodecParams;
      if (!params || !(params.bytes instanceof Uint8Array)) {
        throw new Error('Codec worker requires Uint8Array bytes');
      }
      const out = await runCodec(msg.method, params.bytes);
      cancelledIds.delete(msg.id);
      const transfer =
        out.byteOffset === 0 && out.byteLength === out.buffer.byteLength
          ? [out.buffer]
          : [];
      send({ id: msg.id, type: 'result', result: out }, transfer);
    } catch (err) {
      cancelledIds.delete(msg.id);
      send({
        id: msg.id,
        type: 'error',
        error: err instanceof Error ? err.message : String(err),
      });
    }
  });
};
