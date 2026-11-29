// SPDX-License-Identifier: AGPL-3.0-only
// Bridge connecting soraneDocs Web Vaults (Google Drive / GitHub) with
// Distributed Document Delivery v2 (COSE Sign-then-Encrypt + VC holder-binding).

import {
  assertRecipientMatches,
  extractRecipientDidFromDocument,
  keyHashFromDid,
  openDeliveryEnvelope,
  sealDeliveryEnvelope,
  verifyEmbeddedSdJwtHolderBinding,
} from './spot/delivery-envelope.js';
import {
  collectInboxFromRelays,
  deliverEnvelopeToRelays,
} from './spot/delivery-client.js';

export function createDeliveryBridge(options = {}) {
  const deliveryBaseUrl = (options.deliveryBaseUrl ?? '/api/delivery/v1').replace(/\/+$/g, '');
  const fetchImpl = options.fetchImpl ?? fetch;
  const googleVault = options.googleVault ?? (typeof window !== 'undefined' ? window.soraneGoogleVault : null);

  return {
    extractRecipientDid(markdownText) {
      return extractRecipientDidFromDocument(markdownText, 'markdown');
    },

    async resolveRecipient(didOrSubject, extraRelays = []) {
      if (didOrSubject.startsWith('did:jwk:')) {
        const keyHash = await keyHashFromDid(didOrSubject);
        const candidates = [deliveryBaseUrl, ...extraRelays.map((u) => u.replace(/\/+$/g, ''))];
        for (const base of candidates) {
          try {
            const res = await fetchImpl(`${base}/manifests/${keyHash}`);
            if (res.ok) {
              return { manifest: await res.json(), orgDomain: undefined };
            }
          } catch {
            // try next mirror
          }
        }
        throw new Error(`Manifest not found for ${didOrSubject}`);
      }

      const res = await fetchImpl(`${deliveryBaseUrl}/accounts?subject=${encodeURIComponent(didOrSubject)}`);
      if (!res.ok) {
        throw new Error(`Account not found: ${didOrSubject} (${res.status})`);
      }
      const data = await res.json();
      if (!data.manifest) throw new Error(`No manifest bound to ${didOrSubject}`);
      return { manifest: data.manifest, orgDomain: data.binding?.org_domain };
    },

    async sendVaultDocument({
      senderPrivateJwk,
      senderPublicJwk,
      recipientDidOrSubject,
      docId,
      markdownText,
      verifiableCredentials = [],
      mode = 'fallback',
      dropAuth,
    }) {
      const { manifest, orgDomain } = await this.resolveRecipient(recipientDidOrSubject);
      const extracted = extractRecipientDidFromDocument(markdownText, 'markdown');
      assertRecipientMatches(extracted, manifest.subject_did);

      const payload = {
        markdown: markdownText,
        ...(verifiableCredentials.length > 0 ? { verifiable_credentials: verifiableCredentials } : {}),
      };

      const sealed = await sealDeliveryEnvelope({
        senderPrivateJwk,
        senderPublicJwk,
        recipientManifest: manifest,
        docId: docId || `doc-${Date.now()}`,
        contentType: 'text/markdown',
        payload,
      });

      const delivery = await deliverEnvelopeToRelays(manifest, sealed, {
        mode,
        fetchImpl,
        dropAuth,
      });

      return { ...delivery, orgDomain, recipientDid: manifest.subject_did };
    },

    async receiveToVault({
      relays,
      rootPrivateJwk,
      rootPublicJwk,
      encPrivateJwk,
      recipientDid,
      issuerPublicJwks = {},
      saveToGoogleDrive = false,
      dropAuth,
    }) {
      const { items, errors } = await collectInboxFromRelays(relays, rootPrivateJwk, rootPublicJwk, {
        fetchImpl,
        dropAuth,
      });

      const received = [];
      for (const item of items) {
        const opened = await openDeliveryEnvelope(item.envelope, {
          recipientPrivateJwk: encPrivateJwk,
          recipientDid,
        });
        const verifiedVcs = [];
        for (const vc of opened.payload?.verifiable_credentials ?? []) {
          if (vc.format === 'sd-jwt') {
            const issuerJwk = vc.issuer_did ? issuerPublicJwks[vc.issuer_did] : undefined;
            const check = await verifyEmbeddedSdJwtHolderBinding(
              vc.credential,
              opened.senderDid,
              issuerJwk,
            );
            verifiedVcs.push({ ...check, format: vc.format });
          }
        }

        let savedDriveFile = null;
        if (saveToGoogleDrive && googleVault && opened.payload?.markdown) {
          savedDriveFile = await googleVault.saveFile({
            name: `${opened.docId}.md`,
            content: opened.payload.markdown,
            mimeType: 'text/markdown',
          });
        }

        received.push({
          envelopeId: opened.envelopeId,
          senderDid: opened.senderDid,
          docId: opened.docId,
          payload: opened.payload,
          verifiedVcs,
          savedDriveFile,
          sources: item.sources,
        });
      }

      return { received, errors };
    },
  };
}

if (typeof window !== 'undefined') {
  window.soraneDelivery = createDeliveryBridge();
}
