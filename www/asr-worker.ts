// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
// Dedicated Web Worker running Whisper-tiny (`ibis-asr-web`) off the main GPUI thread.

import init, {
  asr_init_models,
  asr_is_initialized,
  asr_reset,
  asr_transcribe_16k_mono,
  asr_transcribe_audio,
} from './pkg/asr/ibis_asr_web.js';
import { CORE_ASR_MODELS, loadModelBytes } from './model-store.js';
import { registerWasmWorker, type WasmWorkerContext } from './wasm-worker-host.js';

interface TranscribeAudioParams {
  bytes: Uint8Array;
  extHint?: string;
  language?: string;
}

interface TranscribePcmParams {
  samples: Float32Array;
  language?: string;
}

async function ensureModelsLoaded(ctx: WasmWorkerContext, id: number): Promise<void> {
  if (asr_is_initialized()) return;
  ctx.sendProgress(id, { stage: 'loading-models' });
  const [encSpec, decSpec, tokSpec] = CORE_ASR_MODELS;
  const [encBytes, decBytes, tokBytes] = await Promise.all([
    loadModelBytes('asr', encSpec.filename),
    loadModelBytes('asr', decSpec.filename),
    loadModelBytes('asr', tokSpec.filename),
  ]);
  if (!encBytes || !decBytes || !tokBytes) {
    throw new Error('Whisper-tiny models are not installed in browser storage');
  }
  asr_init_models(encBytes, decBytes, tokBytes);
}

async function handleTranscribeAudio(
  ctx: WasmWorkerContext,
  id: number,
  params: TranscribeAudioParams,
): Promise<string> {
  await ctx.ensureWasm();
  if (ctx.isCancelled(id)) throw new Error('Cancelled');
  await ensureModelsLoaded(ctx, id);
  if (ctx.isCancelled(id)) throw new Error('Cancelled');

  const bytes =
    params.bytes instanceof Uint8Array
      ? params.bytes
      : new Uint8Array(params.bytes as unknown as ArrayBuffer);
  return asr_transcribe_audio(bytes, params.extHint ?? '', params.language ?? '');
}

async function handleTranscribePcm(
  ctx: WasmWorkerContext,
  id: number,
  params: TranscribePcmParams,
): Promise<string> {
  await ctx.ensureWasm();
  if (ctx.isCancelled(id)) throw new Error('Cancelled');
  await ensureModelsLoaded(ctx, id);
  if (ctx.isCancelled(id)) throw new Error('Cancelled');

  const samples =
    params.samples instanceof Float32Array
      ? params.samples
      : new Float32Array(params.samples as unknown as ArrayBuffer);
  return asr_transcribe_16k_mono(samples, params.language ?? '');
}

registerWasmWorker('ASR', init, async (ctx, id, method, params) => {
  if (method === 'transcribeAudio') {
    return handleTranscribeAudio(ctx, id, params as TranscribeAudioParams);
  }
  if (method === 'transcribePcm16k') {
    return handleTranscribePcm(ctx, id, params as TranscribePcmParams);
  }
  if (method === 'reset') {
    await ctx.ensureWasm();
    asr_reset();
    return true;
  }
  throw new Error(`Unknown ASR worker method: ${method}`);
});
