// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
// Dedicated Web Worker running NDLOCR-Lite v2 (`ibis-ocr-web`) off the main GPUI thread.

import init, {
  ocr_has_core,
  ocr_has_rec50,
  ocr_has_rec100,
  ocr_init_core,
  ocr_prepare_rgba,
  ocr_recognize_prepared,
  ocr_reset,
  ocr_set_rec50,
  ocr_set_rec100,
} from './pkg/ocr/ibis_ocr_web.js';
import { CORE_OCR_MODELS, loadModelBytes } from './model-store.js';
import type { WorkerInboundMessage, WorkerOutboundMessage } from './worker-pool.js';

interface RecognizeParams {
  width: number;
  height: number;
  rgba: Uint8Array;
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

function send(msg: WorkerOutboundMessage): void {
  self.postMessage(msg);
}

async function ensureCoreModelsLoaded(id: number): Promise<void> {
  if (ocr_has_core()) return;
  send({ id, type: 'progress', progress: { stage: 'loading-core' } });
  const detSpec = CORE_OCR_MODELS[0];
  const rec30Spec = CORE_OCR_MODELS[1];
  const [detBytes, rec30Bytes] = await Promise.all([
    loadModelBytes('ocr', detSpec.filename),
    loadModelBytes('ocr', rec30Spec.filename),
  ]);
  if (!detBytes || !rec30Bytes) {
    throw new Error('NDLOCR-Lite core models are not installed in browser storage');
  }
  ocr_init_core(detBytes, rec30Bytes);
}

async function handleRecognize(id: number, params: RecognizeParams): Promise<string> {
  await ensureWasm();
  if (cancelledIds.has(id)) throw new Error('Cancelled');
  await ensureCoreModelsLoaded(id);
  if (cancelledIds.has(id)) throw new Error('Cancelled');

  const rgba =
    params.rgba instanceof Uint8Array
      ? params.rgba
      : new Uint8Array(params.rgba as unknown as ArrayBuffer);

  const prepJson = ocr_prepare_rgba(params.width, params.height, rgba);
  const prep = JSON.parse(prepJson) as { needsRec50?: boolean; needsRec100?: boolean };

  if (prep.needsRec50 && !ocr_has_rec50()) {
    const rec50Bytes = await loadModelBytes('ocr', CORE_OCR_MODELS[2].filename);
    if (rec50Bytes) {
      ocr_set_rec50(rec50Bytes);
    }
  }
  if (prep.needsRec100 && !ocr_has_rec100()) {
    const rec100Bytes = await loadModelBytes('ocr', CORE_OCR_MODELS[3].filename);
    if (rec100Bytes) {
      ocr_set_rec100(rec100Bytes);
    }
  }
  if (cancelledIds.has(id)) throw new Error('Cancelled');
  return ocr_recognize_prepared();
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
      let result: unknown;
      if (msg.method === 'recognize') {
        result = await handleRecognize(msg.id, msg.params as RecognizeParams);
      } else if (msg.method === 'reset') {
        await ensureWasm();
        ocr_reset();
        result = true;
      } else {
        throw new Error(`Unknown OCR worker method: ${msg.method}`);
      }
      cancelledIds.delete(msg.id);
      send({ id: msg.id, type: 'result', result });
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
