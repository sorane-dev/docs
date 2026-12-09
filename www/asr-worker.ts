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
import type { WorkerInboundMessage, WorkerOutboundMessage } from './worker-pool.js';

interface TranscribeAudioParams {
  bytes: Uint8Array;
  extHint?: string;
  language?: string;
}

interface TranscribePcmParams {
  samples: Float32Array;
  language?: string;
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

async function ensureModelsLoaded(id: number): Promise<void> {
  if (asr_is_initialized()) return;
  send({ id, type: 'progress', progress: { stage: 'loading-models' } });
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

async function handleTranscribeAudio(id: number, params: TranscribeAudioParams): Promise<string> {
  await ensureWasm();
  if (cancelledIds.has(id)) throw new Error('Cancelled');
  await ensureModelsLoaded(id);
  if (cancelledIds.has(id)) throw new Error('Cancelled');

  const bytes =
    params.bytes instanceof Uint8Array
      ? params.bytes
      : new Uint8Array(params.bytes as unknown as ArrayBuffer);
  return asr_transcribe_audio(bytes, params.extHint ?? '', params.language ?? '');
}

async function handleTranscribePcm(id: number, params: TranscribePcmParams): Promise<string> {
  await ensureWasm();
  if (cancelledIds.has(id)) throw new Error('Cancelled');
  await ensureModelsLoaded(id);
  if (cancelledIds.has(id)) throw new Error('Cancelled');

  const samples =
    params.samples instanceof Float32Array
      ? params.samples
      : new Float32Array(params.samples as unknown as ArrayBuffer);
  return asr_transcribe_16k_mono(samples, params.language ?? '');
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
      if (msg.method === 'transcribeAudio') {
        result = await handleTranscribeAudio(msg.id, msg.params as TranscribeAudioParams);
      } else if (msg.method === 'transcribePcm16k') {
        result = await handleTranscribePcm(msg.id, msg.params as TranscribePcmParams);
      } else if (msg.method === 'reset') {
        await ensureWasm();
        asr_reset();
        result = true;
      } else {
        throw new Error(`Unknown ASR worker method: ${msg.method}`);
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
