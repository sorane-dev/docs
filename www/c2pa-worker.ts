// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
// Dedicated Web Worker running offline C2PA Content Credentials verification
// (`ibis-c2pa-web`) off the main GPUI thread with a 60s idle TTL.

import init, { c2pa_inspect_asset } from './pkg/c2pa/ibis_c2pa_web.js';
import type { WorkerInboundMessage, WorkerOutboundMessage } from './worker-pool.js';

interface C2paInspectParams {
  mime: string;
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

function send(msg: WorkerOutboundMessage): void {
  self.postMessage(msg);
}

async function runInspect(method: string, mime: string, bytes: Uint8Array): Promise<string> {
  await ensureWasm();
  if (method !== 'inspect') {
    throw new Error(`Unknown C2PA worker method: ${method}`);
  }
  return c2pa_inspect_asset(mime, bytes);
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
      const params = msg.params as C2paInspectParams;
      if (
        !params ||
        typeof params.mime !== 'string' ||
        !params.mime ||
        !(params.bytes instanceof Uint8Array)
      ) {
        throw new Error('C2PA worker requires mime string and Uint8Array bytes');
      }
      const out = await runInspect(msg.method, params.mime, params.bytes);
      cancelledIds.delete(msg.id);
      send({ id: msg.id, type: 'result', result: out });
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
