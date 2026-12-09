// SPDX-License-Identifier: AGPL-3.0-only
// Shared local MCP and soraneSend transport for the synthetic walkthroughs.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { pathToFileURL } from 'node:url';

export const sha256 = (bytes) => createHash('sha256').update(bytes).digest('hex');

export function openMcp(binary, folder, extraArgs = []) {
  const server = spawn(resolve(binary), [...(binary.endsWith('ibisOffice-mcp') ? [] : ['--mcp']), '--allow-dir', folder, ...extraArgs], {
    stdio: ['pipe', 'pipe', 'inherit'],
  });
  const lines = createInterface({ input: server.stdout });
  const replies = lines[Symbol.asyncIterator]();
  const exited = new Promise((done) => server.once('close', done));
  server.on('error', (error) => {
    console.error(error.message);
    lines.close();
  });
  server.stdin.on('error', () => lines.close());
  let requestId = 0;

  async function call(name, args, expectError = false) {
    const id = ++requestId;
    server.stdin.write(JSON.stringify({
      jsonrpc: '2.0', id, method: 'tools/call', params: { name, arguments: args },
    }) + '\n');
    const { value } = await replies.next();
    assert(value, `MCP stopped during ${name}`);
    const reply = JSON.parse(value);
    assert.equal(reply.id, id);
    const failed = Boolean(reply.error || reply.result?.isError);
    assert.equal(failed, expectError, `${name}: ${JSON.stringify(reply.error ?? reply.result)}`);
    return reply.result?.structuredContent;
  }

  return {
    call,
    async close() {
      server.stdin.end();
      lines.close();
      await exited;
    },
  };
}

export async function createLocalRecipient(title) {
  const checkout = process.env.SORANE_SEND_DIR;
  assert(checkout, 'Set SORANE_SEND_DIR to a sorane-dev/send checkout after running npm run build there.');
  const fromSend = (path) => import(pathToFileURL(resolve(checkout, path)).href);
  const [
    {
      assertRecipientMatches, createSignedManifest, decryptBlobBytes, encryptBlobBytes,
      extractRecipientDidFromDocument, generateEncryptionKeyPair, generateSigningKeyPair,
      keyHashFromDid, openDeliveryEnvelope, sealDeliveryEnvelope, verifySignedManifest,
    },
    {
      collectInboxFromRelays, deliverEnvelopeToRelays, downloadEncryptedBlobFromRelays,
      uploadEncryptedBlobToRelays,
    },
    { createMemoryBlobStore, createMemoryDeliveryRelayStore, dispatchDeliveryRelay },
  ] = await Promise.all([
    fromSend('protocol/delivery-envelope.js'),
    fromSend('protocol/delivery-client.js'),
    fromSend('worker/delivery-relay.js'),
  ]);
  const sender = await generateSigningKeyPair();
  const recipient = await generateSigningKeyPair();
  const key = await generateEncryptionKeyPair('#recipient');
  const manifest = await createSignedManifest({
    rootPrivateJwk: recipient.privateJwk, rootPublicJwk: recipient.publicJwk, seq: 1,
    encryptionKeys: [{ id: key.id, alg: key.alg, publicKeyJwk: key.publicJwk }],
    relays: [{ priority: 1, url: 'https://soraneform.example/api/delivery/v1', provider: 'cloudflare' }],
  });
  const verified = await verifySignedManifest(manifest);
  const markdown = `---\nrecipient_did: "${recipient.did}"\n---\n${title}\n`;
  assertRecipientMatches(extractRecipientDidFromDocument(markdown, 'markdown'), verified.subject_did);

  return {
    did: verified.subject_did,
    async send({ bytes, filename, mimeType, metadata }) {
      const id = metadata.submission_id;
      const relay = createMemoryDeliveryRelayStore();
      const blobStore = createMemoryBlobStore();
      const fetchImpl = (url, init) => {
        assert.equal(new URL(url).origin, 'https://soraneform.example');
        return dispatchDeliveryRelay(new Request(url, init), relay, { blobStore });
      };
      const { encryptedBytes, ref } = await encryptBlobBytes(bytes, {
        filename, mimeType,
      });
      const upload = await uploadEncryptedBlobToRelays(manifest.relays, ref.blob_id, encryptedBytes, {
        fetchImpl,
        auth: { rootPrivateJwk: sender.privateJwk, rootPublicJwk: sender.publicJwk },
        recipientBuckets: [await keyHashFromDid(recipient.did)],
      });
      assert.equal(upload.succeeded.length, 1);
      const sealed = await sealDeliveryEnvelope({
        senderPrivateJwk: sender.privateJwk, senderPublicJwk: sender.publicJwk,
        recipientManifest: manifest, docId: id, contentType: 'text/markdown',
        payload: { markdown, blob_ref: ref, application: metadata },
      });
      const result = await deliverEnvelopeToRelays(manifest, sealed, { fetchImpl });

      const inbox = await collectInboxFromRelays(manifest.relays, recipient.privateJwk, recipient.publicJwk, { fetchImpl });
      assert.equal(inbox.items.length, 1);
      const received = await openDeliveryEnvelope(inbox.items[0].envelope, {
        recipientPrivateJwk: key.privateJwk, recipientDid: recipient.did, expectedSenderDid: sender.did,
      });
      assert.equal(received.docId, id);
      assert.deepEqual(received.payload.application, metadata);
      const encrypted = await downloadEncryptedBlobFromRelays(manifest.relays, received.payload.blob_ref.blob_id, {
        fetchImpl,
        auth: { rootPrivateJwk: recipient.privateJwk, rootPublicJwk: recipient.publicJwk },
      });
      const restored = await decryptBlobBytes(encrypted, received.payload.blob_ref);
      assert.equal(sha256(restored), received.payload.application.document_sha256);
      assert.deepEqual(restored, bytes);
      return { receipt: { submission_id: id, envelope_id: result.envelopeId, status: result.succeeded[0].status }, restored };
    },
  };
}
