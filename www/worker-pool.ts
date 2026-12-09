// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
// Reusable on-demand Web Worker RPC client with request multiplexing, progress events,
// Transferable buffer zero-copy support, cancellation, and idle TTL auto-termination.

export interface WorkerLike {
  onmessage: ((event: MessageEvent) => void) | null;
  onerror: ((event: ErrorEvent) => void) | null;
  postMessage(message: unknown, transfer?: Transferable[]): void;
  terminate(): void;
}

export interface WorkerPoolOptions {
  readonly createWorker: () => WorkerLike;
  readonly idleTtlMs?: number;
}

export interface WorkerCallOptions<P = unknown> {
  readonly transfer?: Transferable[];
  readonly signal?: AbortSignal;
  readonly onProgress?: (progress: P) => void;
  /** Terminate the worker immediately if no other calls remain when aborted (default: true). */
  readonly terminateOnAbort?: boolean;
}

export type WorkerInboundMessage =
  | { id: number; type: 'call'; method: string; params: unknown }
  | { id: number; type: 'cancel' };

export type WorkerOutboundMessage =
  | { id: number; type: 'progress'; progress: unknown }
  | { id: number; type: 'result'; result: unknown }
  | { id: number; type: 'error'; error: string };

interface PendingRequest {
  resolve: (value: unknown) => void;
  reject: (reason: Error) => void;
  onProgress?: (progress: unknown) => void;
  cleanupAbort?: () => void;
}

export class WorkerCancelledError extends Error {
  constructor(message = 'Worker operation cancelled') {
    super(message);
    this.name = 'AbortError';
  }
}

export class WorkerPoolClient {
  private readonly createWorkerFn: () => WorkerLike;
  private readonly idleTtlMs: number;
  private worker: WorkerLike | null = null;
  private nextId = 1;
  private readonly pending = new Map<number, PendingRequest>();
  private idleTimer: ReturnType<typeof setTimeout> | null = null;

  constructor(options: WorkerPoolOptions) {
    this.createWorkerFn = options.createWorker;
    this.idleTtlMs = options.idleTtlMs ?? 60_000;
  }

  get isRunning(): boolean {
    return this.worker !== null;
  }

  get pendingCount(): number {
    return this.pending.size;
  }

  call<T = unknown, P = unknown>(
    method: string,
    params: unknown = {},
    options: WorkerCallOptions<P> = {},
  ): Promise<T> {
    if (options.signal?.aborted) {
      return Promise.reject(new WorkerCancelledError());
    }
    this.clearIdleTimer();
    const worker = this.ensureWorker();
    const id = this.nextId++;

    return new Promise<T>((resolve, reject) => {
      let cleanupAbort: (() => void) | undefined;
      if (options.signal) {
        const onAbort = () => {
          const entry = this.pending.get(id);
          if (!entry) return;
          this.pending.delete(id);
          entry.cleanupAbort?.();
          try {
            this.worker?.postMessage({ id, type: 'cancel' } satisfies WorkerInboundMessage);
          } catch {
            // Worker already closed
          }
          if ((options.terminateOnAbort ?? true) && this.pending.size === 0) {
            this.terminateWorkerOnly();
          } else {
            this.scheduleIdleIfEmpty();
          }
          reject(new WorkerCancelledError());
        };
        options.signal.addEventListener('abort', onAbort, { once: true });
        cleanupAbort = () => options.signal?.removeEventListener('abort', onAbort);
      }

      this.pending.set(id, {
        resolve: (val) => resolve(val as T),
        reject,
        onProgress: options.onProgress
          ? (prog) => options.onProgress!(prog as P)
          : undefined,
        cleanupAbort,
      });

      const msg: WorkerInboundMessage = { id, type: 'call', method, params };
      try {
        if (options.transfer && options.transfer.length > 0) {
          worker.postMessage(msg, options.transfer);
        } else {
          worker.postMessage(msg);
        }
      } catch (err) {
        this.pending.delete(id);
        cleanupAbort?.();
        this.scheduleIdleIfEmpty();
        reject(err instanceof Error ? err : new Error(String(err)));
      }
    });
  }

  terminate(reason = 'Worker terminated'): void {
    this.clearIdleTimer();
    this.terminateWorkerOnly();
    const entries = Array.from(this.pending.values());
    this.pending.clear();
    const error = new Error(reason);
    for (const entry of entries) {
      entry.cleanupAbort?.();
      entry.reject(error);
    }
  }

  private ensureWorker(): WorkerLike {
    if (this.worker) return this.worker;
    const worker = this.createWorkerFn();
    worker.onmessage = (event: MessageEvent) => {
      const data = event.data as WorkerOutboundMessage | undefined;
      if (!data || typeof data !== 'object' || typeof data.id !== 'number') return;
      const entry = this.pending.get(data.id);
      if (!entry) return;
      if (data.type === 'progress') {
        entry.onProgress?.(data.progress);
        return;
      }
      this.pending.delete(data.id);
      entry.cleanupAbort?.();
      this.scheduleIdleIfEmpty();
      if (data.type === 'result') {
        entry.resolve(data.result);
      } else if (data.type === 'error') {
        entry.reject(new Error(data.error || 'Worker RPC failed'));
      }
    };
    worker.onerror = (event: ErrorEvent) => {
      const msg = event?.message ? `Worker error: ${event.message}` : 'Worker crashed';
      this.terminate(msg);
    };
    this.worker = worker;
    return worker;
  }

  private terminateWorkerOnly(): void {
    if (!this.worker) return;
    const w = this.worker;
    this.worker = null;
    w.onmessage = null;
    w.onerror = null;
    try {
      w.terminate();
    } catch {
      // Ignore termination errors
    }
  }

  private scheduleIdleIfEmpty(): void {
    if (this.pending.size > 0 || !this.worker) return;
    this.clearIdleTimer();
    if (this.idleTtlMs <= 0) {
      this.terminateWorkerOnly();
      return;
    }
    const timer = setTimeout(() => {
      this.idleTimer = null;
      if (this.pending.size === 0) {
        this.terminateWorkerOnly();
      }
    }, this.idleTtlMs);
    (timer as unknown as { unref?: () => void }).unref?.();
    this.idleTimer = timer;
  }

  private clearIdleTimer(): void {
    if (this.idleTimer !== null) {
      clearTimeout(this.idleTimer);
      this.idleTimer = null;
    }
  }
}
