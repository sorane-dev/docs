// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
// Dedicated Web Worker running NDLOCR-Lite (`ibis-ocr-web`) off the main GPUI thread.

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
import { registerWasmWorker, type WasmWorkerContext } from './wasm-worker-host.js';

interface RecognizeParams {
  width: number;
  height: number;
  rgba: Uint8Array;
}

async function ensureCoreModelsLoaded(ctx: WasmWorkerContext, id: number): Promise<void> {
  if (ocr_has_core()) return;
  ctx.sendProgress(id, { stage: 'loading-models' });
  const [detSpec, rec30Spec] = CORE_OCR_MODELS;
  const [detBytes, rec30Bytes] = await Promise.all([
    loadModelBytes('ocr', detSpec.filename),
    loadModelBytes('ocr', rec30Spec.filename),
  ]);
  if (!detBytes || !rec30Bytes) {
    throw new Error('NDLOCR-Lite models are not installed in browser storage');
  }
  ocr_init_core(detBytes, rec30Bytes);
}

async function handleRecognize(
  ctx: WasmWorkerContext,
  id: number,
  params: RecognizeParams,
): Promise<string> {
  await ctx.ensureWasm();
  if (ctx.isCancelled(id)) throw new Error('Cancelled');
  await ensureCoreModelsLoaded(ctx, id);
  if (ctx.isCancelled(id)) throw new Error('Cancelled');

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
  if (ctx.isCancelled(id)) throw new Error('Cancelled');
  return ocr_recognize_prepared();
}

registerWasmWorker('OCR', init, async (ctx, id, method, params) => {
  if (method === 'recognize') {
    return handleRecognize(ctx, id, params as RecognizeParams);
  }
  if (method === 'reset') {
    await ctx.ensureWasm();
    ocr_reset();
    return true;
  }
  throw new Error(`Unknown OCR worker method: ${method}`);
});
