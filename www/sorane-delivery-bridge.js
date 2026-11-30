// SPDX-License-Identifier: AGPL-3.0-only
// Bridge connecting soraneDocs Web Vaults (Google Drive / GitHub) with
// Distributed Document Delivery v2 (COSE Sign-then-Encrypt + VC holder-binding).

import {
  assertRecipientMatches,
  decryptBlobBytes,
  encryptBlobBytes,
  extractRecipientDidFromDocument,
  keyHashFromDid,
  openDeliveryEnvelope,
  sealDeliveryEnvelope,
  verifyEmbeddedSdJwtHolderBinding,
} from './spot/delivery-envelope.js';
import {
  collectInboxFromRelays,
  deliverEnvelopeToRelays,
  downloadEncryptedBlobFromRelays,
  uploadEncryptedBlobToRelays,
} from './spot/delivery-client.js';
import {
  createAliasVaultStore,
  deriveBlindAliasFromCitizenVcClaims,
  formatTrustBadgeLabel,
  resolveAliasWithVaultCache,
  presentSdJwtWithKeyBinding,
  resolveReconcileCandidateToAlias,
  stripSdJwtDisclosures,
} from './spot/alias-vault.js';
import { corporateAliasKey } from './spot/alias-normalization.js';

export function createDeliveryBridge(options = {}) {
  const deliveryBaseUrl = (options.deliveryBaseUrl ?? '/api/delivery/v1').replace(/\/+$/g, '');
  const fetchImpl = options.fetchImpl ?? fetch;
  const googleVault = options.googleVault ?? (typeof window !== 'undefined' ? window.soraneGoogleVault : null);
  const aliasVault = options.aliasVault ?? createAliasVaultStore();

  return {
    aliasVault,

    extractRecipientDid(markdownText) {
      return extractRecipientDidFromDocument(markdownText, 'markdown');
    },

    async resolveRecipient(didOrSubject, extraRelays = [], resolveOptions = {}) {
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

      const relayUrls = [deliveryBaseUrl, ...extraRelays.map((u) => u.replace(/\/+$/g, ''))];
      const resolved = await resolveAliasWithVaultCache(didOrSubject, {
        vault: aliasVault,
        relayUrls,
        fetchImpl,
        tenantReadToken: resolveOptions.tenantReadToken,
        forceRefresh: resolveOptions.forceRefresh,
      });
      if (resolved) {
        return {
          manifest: resolved.manifest,
          orgDomain: resolved.orgDomain,
          trustLevel: resolved.trustLevel,
          verifiedName: resolved.verifiedName,
          aliasKey: resolved.aliasKey,
          fromCache: resolved.fromCache,
        };
      }

      throw new Error(`Account or alias not found: ${didOrSubject}`);
    },

    async resolveFromReconcile(candidate, extraRelays = [], resolveOptions = {}) {
      const relayUrls = [deliveryBaseUrl, ...extraRelays.map((u) => u.replace(/\/+$/g, ''))];
      return resolveReconcileCandidateToAlias(candidate, {
        vault: aliasVault,
        relayUrls,
        fetchImpl,
        tenantReadToken: resolveOptions.tenantReadToken,
        forceRefresh: resolveOptions.forceRefresh,
      });
    },

    async sendVaultDocument({
      senderPrivateJwk,
      senderPublicJwk,
      recipientDidOrSubject,
      docId,
      markdownText,
      attachment,
      verifiableCredentials = [],
      mode = 'fallback',
      dropAuth,
    }) {
      const { manifest, orgDomain } = await this.resolveRecipient(recipientDidOrSubject);
      const extracted = extractRecipientDidFromDocument(markdownText, 'markdown');
      assertRecipientMatches(extracted, manifest.subject_did);

      let blobRef;
      if (attachment?.bytes) {
        const encrypted = await encryptBlobBytes(attachment.bytes, {
          filename: attachment.filename || 'attachment.bin',
          mimeType: attachment.mimeType || 'application/octet-stream',
        });
        await uploadEncryptedBlobToRelays(manifest.relays, encrypted.ref.blob_id, encrypted.encryptedBytes, {
          mode,
          fetchImpl,
        });
        blobRef = encrypted.ref;
      }

      const payload = {
        markdown: markdownText,
        ...(blobRef ? { blob_ref: blobRef } : {}),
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

      return { ...delivery, orgDomain, recipientDid: manifest.subject_did, blobRef };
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

        let attachment = null;
        if (opened.payload?.blob_ref) {
          const ref = opened.payload.blob_ref;
          const encBytes = await downloadEncryptedBlobFromRelays(relays, ref.blob_id, { fetchImpl });
          const plainBytes = await decryptBlobBytes(encBytes, ref);
          attachment = { filename: ref.filename, mimeType: ref.mime_type, bytes: plainBytes };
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
          attachment,
          verifiedVcs,
          savedDriveFile,
          sources: item.sources,
        });
      }

      return { received, errors };
    },

    extractSdJwtClaims(sdJwtCompact) {
      const segments = String(sdJwtCompact ?? '').split('~');
      const issuerJwt = segments[0] ?? '';
      const jwtParts = issuerJwt.split('.');
      if (jwtParts.length !== 3) {
        throw new Error('Malformed SD-JWT compact string');
      }
      const decodePart = (b64) => {
        const padded = b64.replace(/-/g, '+').replace(/_/g, '/') + '='.repeat((4 - (b64.length % 4)) % 4);
        const bin = atob(padded);
        const bytes = new Uint8Array(bin.length);
        for (let i = 0; i < bin.length; i += 1) bytes[i] = bin.charCodeAt(i);
        return JSON.parse(new TextDecoder().decode(bytes));
      };
      const claims = { ...decodePart(jwtParts[1]) };
      if (claims.credentialSubject && typeof claims.credentialSubject === 'object') {
        Object.assign(claims, claims.credentialSubject);
      }
      const trailing = segments.slice(1);
      const last = trailing[trailing.length - 1] ?? '';
      const disclosures = (last.split('.').length === 3 ? trailing.slice(0, -1) : trailing).filter(Boolean);
      for (const raw of disclosures) {
        const arr = decodePart(raw);
        if (Array.isArray(arr) && arr.length === 3 && typeof arr[1] === 'string') {
          claims[arr[1]] = arr[2];
        }
      }
      return claims;
    },

    async bindCitizenVcAlias({
      credentialText,
      manifest,
      holderPrivateJwk,
      tenantId,
      tenantPepper,
      displayName,
    }) {
      if (!holderPrivateJwk) {
        throw new Error('VC alias binding requires the holder key (holderPrivateJwk) for SD-JWT key binding');
      }
      const claims = this.extractSdJwtClaims(credentialText);
      let aliasKey;
      let presentedCredential = credentialText;
      const bodyPayload = {
        trust_level: 'vc_attested',
        manifest,
      };
      if (typeof claims.corporate_number === 'string' && claims.corporate_number.trim()) {
        aliasKey = corporateAliasKey(claims.corporate_number);
      } else {
        if (!tenantId || !tenantPepper) {
          throw new Error('person:blind alias binding requires tenantId and tenantPepper');
        }
        const blind = await deriveBlindAliasFromCitizenVcClaims(claims, tenantPepper);
        aliasKey = blind.aliasKey;
        presentedCredential = stripSdJwtDisclosures(credentialText);
        bodyPayload.tenant_id = tenantId;
      }
      bodyPayload.alias_key = aliasKey;
      if (displayName) bodyPayload.display_name = displayName;
      presentedCredential = await presentSdJwtWithKeyBinding({
        sdJwt: presentedCredential,
        holderDid: manifest.subject_did,
        holderPrivateJwk,
        relayBaseUrl: deliveryBaseUrl,
        fetchImpl,
      });
      bodyPayload.attestation = { format: 'sd-jwt', credential: presentedCredential };

      const res = await fetchImpl(`${deliveryBaseUrl}/aliases/bind`, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(bodyPayload),
      });
      const data = await res.json();
      if (!res.ok) {
        throw new Error(`Alias bind failed: ${data.error ?? res.status}`);
      }
      return data;
    },

    openReconcileDeliveryModal(initial = {}) {
      if (typeof document === 'undefined') return;
      const existing = document.getElementById('sorane-delivery-reconcile-modal');
      if (existing) existing.remove();

      const overlay = document.createElement('div');
      overlay.id = 'sorane-delivery-reconcile-modal';
      overlay.style.cssText = 'position:fixed;inset:0;z-index:2147483640;background:rgba(15,23,42,0.55);display:flex;align-items:center;justify-content:center;padding:16px;';

      const dialog = document.createElement('div');
      dialog.setAttribute('role', 'dialog');
      dialog.setAttribute('aria-modal', 'true');
      dialog.style.cssText = 'width:min(540px,100%);background:#fff;color:#0f172a;border-radius:12px;padding:18px 20px;box-shadow:0 20px 50px rgba(0,0,0,0.25);font:14px/1.5 system-ui,-apple-system,sans-serif;';

      const initialQuery = initial.corporateNumber
        ? String(initial.corporateNumber)
        : (initial.aliasKey ? String(initial.aliasKey) : '');

      dialog.innerHTML = `
        <div style="display:flex;align-items:center;justify-content:space-between;margin-bottom:10px;">
          <strong style="font-size:15px;">DID 名前解決・暗号化配送宛先</strong>
          <button type="button" data-close style="border:0;background:transparent;font-size:18px;cursor:pointer;">✕</button>
        </div>
        <p style="margin:0 0 10px;font-size:12px;color:#475569;">
          13桁の法人番号・GitHub/Google アカウント・<code>corp:jp:...</code> から検証済み <code>did:jwk</code> を解決し、ローカル Vault にピン留めします。
        </p>
        <div style="display:flex;gap:8px;margin-bottom:10px;">
          <input data-query type="text" placeholder="80000-1201-0038 / github:user / tanaka@city.lg.jp" style="flex:1;padding:7px 10px;border:1px solid #cbd5e1;border-radius:6px;font:inherit;" />
          <button type="button" data-resolve style="padding:7px 14px;border:0;border-radius:6px;background:#0f766e;color:#fff;font-weight:600;cursor:pointer;">解決</button>
        </div>
        <div data-result style="min-height:48px;padding:10px;border-radius:8px;background:#f8fafc;border:1px solid #e2e8f0;font-size:12px;margin-bottom:12px;">
          宛先を入力して「解決」を押してください。
        </div>
        <div style="display:flex;gap:8px;justify-content:flex-end;">
          <button type="button" data-copy disabled style="padding:6px 12px;border:1px solid #cbd5e1;border-radius:6px;background:#fff;cursor:pointer;">recipient_did をコピー</button>
          <a href="./spot/#delivery" target="_blank" rel="noopener" style="padding:6px 12px;border-radius:6px;background:#1e293b;color:#fff;text-decoration:none;font-size:13px;">配送パネル (/spot/) を開く</a>
        </div>
      `;

      overlay.appendChild(dialog);
      document.body.appendChild(overlay);

      const queryInput = dialog.querySelector('[data-query]');
      const resultBox = dialog.querySelector('[data-result]');
      const copyBtn = dialog.querySelector('[data-copy]');
      queryInput.value = initialQuery;

      let lastDid = '';
      const close = () => overlay.remove();
      dialog.querySelector('[data-close]').addEventListener('click', close);
      overlay.addEventListener('click', (e) => {
        if (e.target === overlay) close();
      });

      const runResolve = async () => {
        const q = queryInput.value.trim();
        if (!q && !initial.corporateNumber) return;
        resultBox.textContent = '解決中…';
        try {
          const resolved = (initial.corporateNumber && q === String(initial.corporateNumber))
            ? (await this.resolveFromReconcile(initial)).resolved
            : await this.resolveRecipient(q);
          if (!resolved) {
            resultBox.textContent = `宛先が見つかりません: ${q}`;
            copyBtn.disabled = true;
            return;
          }
          lastDid = resolved.manifest.subject_did;
          copyBtn.disabled = false;
          const badge = resolved.trustLevel ? formatTrustBadgeLabel(resolved.trustLevel) : '解決済';
          const cacheNote = resolved.fromCache ? ' (ローカルVaultキャッシュ)' : ' (Relay解決・ピン留め済)';
          resultBox.innerHTML = `
            <div><strong>[${badge}]</strong> ${resolved.verifiedName ?? ''}${cacheNote}</div>
            <div style="margin-top:4px;word-break:break-all;font-family:monospace;">${lastDid}</div>
          `;
          window.dispatchEvent(new CustomEvent('sorane:delivery-recipient-resolved', {
            detail: { ...resolved, did: lastDid },
          }));
        } catch (err) {
          resultBox.textContent = `解決エラー: ${err instanceof Error ? err.message : String(err)}`;
          copyBtn.disabled = true;
        }
      };

      dialog.querySelector('[data-resolve]').addEventListener('click', runResolve);
      copyBtn.addEventListener('click', async () => {
        if (!lastDid || !navigator.clipboard) return;
        await navigator.clipboard.writeText(`recipient_did: "${lastDid}"`);
        copyBtn.textContent = 'コピー済み';
      });
      if (initialQuery) void runResolve();
    },
  };
}

if (typeof window !== 'undefined') {
  const bridge = createDeliveryBridge();
  window.soraneDelivery = bridge;
  window.addEventListener('sorane:reconcile-resolve-delivery', (event) => {
    const detail = (event && typeof event === 'object' && 'detail' in event) ? event.detail : {};
    bridge.openReconcileDeliveryModal(detail ?? {});
  });
  window.addEventListener('sorane:start-action', (event) => {
    const action = (event && typeof event === 'object' && 'detail' in event) ? event.detail?.action : '';
    if (action === 'delivery-resolve') {
      bridge.openReconcileDeliveryModal({});
    }
  });
}
