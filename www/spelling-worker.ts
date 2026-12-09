// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
// Dedicated Web Worker running Harper (`ibis-spelling-web`) offline English spell checking
// off the main GPUI thread with a 120s idle TTL.

import init, {
  spelling_check_batch,
  spelling_check_text,
  spelling_learn_word,
  spelling_suggest_word,
} from './pkg/spelling/ibis_spelling_web.js';
import type { WorkerInboundMessage, WorkerOutboundMessage } from './worker-pool.js';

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
      await ensureWasm();
      if (cancelledIds.has(msg.id)) {
        cancelledIds.delete(msg.id);
        return;
      }
      const params = (msg.params ?? {}) as Record<string, unknown>;
      let result: unknown;
      switch (msg.method) {
        case 'checkText':
          result = spelling_check_text(String(params.text ?? ''));
          break;
        case 'checkBatch':
          result = spelling_check_batch(String(params.textsJson ?? '[]'));
          break;
        case 'suggest':
          result = spelling_suggest_word(String(params.word ?? ''));
          break;
        case 'learn':
          spelling_learn_word(String(params.word ?? ''));
          result = true;
          break;
        default:
          throw new Error(`Unknown spelling worker method: ${msg.method}`);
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
