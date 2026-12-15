// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
// Shared Web Worker lifecycle and serialized RPC queue host for dedicated WASM inference workers.

import type { WorkerInboundMessage, WorkerOutboundMessage } from './worker-pool.js';

export interface WasmWorkerContext {
  ensureWasm(): Promise<unknown>;
  isCancelled(id: number): boolean;
  sendProgress(id: number, progress: unknown): void;
}

export function registerWasmWorker(
  workerLabel: string,
  initWasm: () => Promise<unknown>,
  handleCall: (
    ctx: WasmWorkerContext,
    id: number,
    method: string,
    params: unknown,
  ) => Promise<unknown>,
): void {
  let wasmInitPromise: Promise<unknown> | null = null;
  let queue: Promise<void> = Promise.resolve();
  const cancelledIds = new Set<number>();

  const ensureWasm = (): Promise<unknown> => {
    if (!wasmInitPromise) {
      wasmInitPromise = initWasm().catch((err) => {
        wasmInitPromise = null;
        throw err;
      });
    }
    return wasmInitPromise;
  };

  const send = (msg: WorkerOutboundMessage): void => {
    self.postMessage(msg);
  };

  const ctx: WasmWorkerContext = {
    ensureWasm,
    isCancelled: (id) => cancelledIds.has(id),
    sendProgress: (id, progress) => send({ id, type: 'progress', progress }),
  };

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
        const result = await handleCall(ctx, msg.id, msg.method, msg.params);
        cancelledIds.delete(msg.id);
        send({ id: msg.id, type: 'result', result });
      } catch (err) {
        cancelledIds.delete(msg.id);
        send({
          id: msg.id,
          type: 'error',
          error:
            err instanceof Error
              ? err.message
              : typeof err === 'string'
                ? err
                : `${workerLabel} worker error: ${String(err)}`,
        });
      }
    });
  };
}
