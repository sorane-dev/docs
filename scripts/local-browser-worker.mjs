// SPDX-License-Identifier: AGPL-3.0-only
import { setTimeout } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { unstable_startWorker } from 'wrangler';

export async function startLocalBrowserWorker({ persist = false, port = 0 } = {}) {
  const worker = await unstable_startWorker({
    config: fileURLToPath(new URL('../wrangler.jsonc', import.meta.url)),
    envFiles: [],
    dev: {
      remote: false,
      server: { hostname: '127.0.0.1', port },
      inspector: { port: 0 },
      inferOriginFromRoutes: false,
      persist,
    },
  });
  const startup = new AbortController();
  try {
    const url = await Promise.race([
      worker.url,
      setTimeout(30_000, undefined, { signal: startup.signal }).then(() => {
        throw new Error('Timed out starting the local Worker');
      }),
    ]);
    return { url, stop: () => worker.dispose() };
  } catch (error) {
    await worker.dispose();
    throw error;
  } finally {
    startup.abort();
  }
}
