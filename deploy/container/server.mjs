// SPDX-License-Identifier: AGPL-3.0-only
// Zero-dependency Node.js 22 container server for Distributed Document Delivery v2
// (Government Cloud: AWS ECS/Fargate, Google Cloud Run, Azure Container Apps, or on-prem Docker).

import { createServer } from 'node:http';
import { mkdir, readFile, unlink, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import {
  createMemoryDeliveryRelayStore,
  dispatchDeliveryRelay,
} from '../../worker/delivery-relay.js';

/**
 * @param {string} rootDir
 * @returns {import('../../worker/delivery-relay.js').DeliveryBlobStore}
 */
export function createFileBlobStore(rootDir) {
  const safePath = (blobId) => {
    if (!/^[a-f0-9]{64}$/.test(blobId)) {
      throw new Error(`Invalid blobId: ${blobId}`);
    }
    return join(rootDir, blobId);
  };

  return {
    async put(blobId, bytes) {
      await mkdir(rootDir, { recursive: true });
      const target = safePath(blobId);
      try {
        await readFile(target);
        return 'duplicate';
      } catch {
        await writeFile(target, bytes);
        return 'stored';
      }
    },
    async get(blobId) {
      try {
        const buf = await readFile(safePath(blobId));
        return new Uint8Array(buf);
      } catch {
        return null;
      }
    },
    async delete(blobId) {
      try {
        await unlink(safePath(blobId));
        return true;
      } catch {
        return false;
      }
    },
  };
}

async function readIncomingBody(req) {
  if (req.method === 'GET' || req.method === 'HEAD') return undefined;
  const chunks = [];
  for await (const chunk of req) {
    chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk));
  }
  return new Uint8Array(Buffer.concat(chunks));
}

export function startContainerServer(options = {}) {
  const port = options.port ?? Number(process.env.PORT ?? 8080);
  const blobDir = options.blobDir ?? process.env.BLOB_DIR ?? '/tmp/sorane-delivery-blobs';
  const store = createMemoryDeliveryRelayStore();
  const blobStore = createFileBlobStore(blobDir);

  const server = createServer(async (req, res) => {
    const host = req.headers.host ?? `127.0.0.1:${port}`;
    const url = `http://${host}${req.url ?? '/'}`;

    if (req.url === '/healthz' && req.method === 'GET') {
      res.writeHead(200, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ ok: true, service: 'sorane-delivery-relay' }));
      return;
    }

    try {
      const headers = new Headers();
      for (const [k, v] of Object.entries(req.headers)) {
        if (typeof v === 'string') headers.set(k, v);
        else if (Array.isArray(v)) headers.set(k, v.join(', '));
      }
      const bodyBytes = await readIncomingBody(req);
      const bodyInit = bodyBytes
        ? bodyBytes.buffer.slice(bodyBytes.byteOffset, bodyBytes.byteOffset + bodyBytes.byteLength)
        : undefined;
      const webReq = new Request(url, {
        method: req.method ?? 'GET',
        headers,
        body: bodyInit,
      });
      const webRes = await dispatchDeliveryRelay(webReq, store, { blobStore });
      if (!webRes) {
        res.writeHead(404, { 'content-type': 'application/json' });
        res.end(JSON.stringify({ error: 'not_found' }));
        return;
      }

      const outHeaders = {};
      webRes.headers.forEach((value, key) => {
        outHeaders[key] = value;
      });
      res.writeHead(webRes.status, outHeaders);
      res.end(Buffer.from(await webRes.arrayBuffer()));
    } catch (err) {
      res.writeHead(500, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ error: 'internal_error', detail: err instanceof Error ? err.message : String(err) }));
    }
  });

  server.listen(port);
  return server;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const port = Number(process.env.PORT ?? 8080);
  startContainerServer({ port });
  console.log(`sorane-delivery-relay listening on :${port}`);
}
