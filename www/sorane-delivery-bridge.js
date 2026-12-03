// SPDX-License-Identifier: AGPL-3.0-only
// Bridge connecting soraneDocs Web Vaults (Google Drive / GitHub) with
// Distributed Document Delivery v2 (COSE Sign-then-Encrypt + VC holder-binding).

import {
  assertRecipientMatches,
  decryptBlobBytes,
  didJwkFromPublicJwk,
  encryptBlobBytes,
  extractRecipientDidFromDocument,
  generateSigningKeyPair,
  keyHashFromDid,
  openDeliveryEnvelope,
  sealDeliveryEnvelope,
  verifyEmbeddedSdJwtHolderBinding,
  verifySignedManifest,
} from './spot/delivery-envelope.js';
import {
  ackInboxEnvelopes,
  collectInboxFromRelays,
  createDeliveryThread,
  deliverEnvelopeToRelays,
  downloadEncryptedBlobFromRelays,
  getDeliveryThread,
  listDeliveryThreads,
  postDeliveryThreadMessage,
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
import { checkedDocumentMime, documentRecipientQueries, inspectDeliveryDocument, pinnedRecipientAlias } from './spot/delivery-document.js';

export function createDeliveryBridge(options = {}) {
  const deliveryBaseUrl = (options.deliveryBaseUrl ?? '/api/delivery/v1').replace(/\/+$/g, '');
  const fetchImpl = options.fetchImpl ?? fetch;
  const googleVault = options.googleVault ?? (typeof window !== 'undefined' ? window.soraneGoogleVault : null);
  const aliasVault = options.aliasVault ?? createAliasVaultStore();
  const inspect = options.inspectDocument ?? inspectDeliveryDocument;

  async function checkDocument(bytes, filename, claimedMime) {
    const check = await inspect(bytes, filename, claimedMime);
    return { mimeType: checkedDocumentMime(check), recipients: check.recipients };
  }

  async function checkReceived(bytes, filename, claimedMime) {
    const { mimeType } = await checkDocument(bytes, filename, claimedMime);
    const scanStatus = options.scanDocument
      ? await options.scanDocument({ bytes: bytes.slice(), filename, mimeType })
      : 'not_scanned';
    if (scanStatus !== 'passed' && (scanStatus !== 'not_scanned' || options.requireMalwareScan)) {
      throw new Error('マルウェア検査ポリシーにより文書を保留しました。');
    }
    return { mimeType, scanStatus };
  }

  async function encryptChecked(attachment, defaultName, confirmRecipient) {
    const filename = attachment.filename || defaultName;
    const bytes = new Uint8Array(attachment.bytes);
    const { mimeType, recipients } = await checkDocument(bytes, filename, attachment.mimeType || '');
    await confirmRecipient(recipients);
    return encryptBlobBytes(bytes, { filename, mimeType });
  }


  return {
    aliasVault,

    extractRecipientDid(markdownText) {
      return extractRecipientDidFromDocument(markdownText, 'markdown');
    },

    async inspectRecipient({ bytes, filename, mimeType = '' }, extraRelays = []) {
      const checked = await checkDocument(new Uint8Array(bytes), filename, mimeType);
      const { queries, names } = documentRecipientQueries(checked.recipients);
      if (names[0]) {
        const alias = pinnedRecipientAlias(names[0], aliasVault.list());
        if (alias && !queries.includes(alias)) queries.push(alias);
      }
      const matches = await Promise.all(queries.map((query) => this.resolveRecipient(query, extraRelays)));
      const resolved = matches[0] ?? null;
      if (matches.some((match) => match.manifest.subject_did !== resolved.manifest.subject_did)) {
        throw new Error('文書中の宛先を同じディレクトリ登録に照合できません。');
      }
      return { ...checked, queries, names, resolved };
    },

    async checkRecipientHints(recipients, did) {
      const { queries, names } = documentRecipientQueries(recipients);
      if (names[0]) {
        const alias = pinnedRecipientAlias(names[0], aliasVault.list());
        if (alias && !queries.includes(alias)) queries.push(alias);
      }
      for (const query of queries) {
        if (query === did) continue;
        const resolved = await this.resolveRecipient(query);
        if (resolved.manifest.subject_did !== did) {
          throw new Error('文書または添付の宛先と送信先が一致しません。');
        }
      }
    },

    async resolveRecipient(didOrSubject, extraRelays = [], resolveOptions = {}) {
      if (didOrSubject.startsWith('did:jwk:')) {
        const keyHash = await keyHashFromDid(didOrSubject);
        const candidates = [deliveryBaseUrl, ...extraRelays.map((u) => u.replace(/\/+$/g, ''))];
        for (const base of candidates) {
          try {
            const res = await fetchImpl(`${base}/manifests/${keyHash}`);
            if (res.ok) {
              const manifest = await verifySignedManifest(await res.json());
              if (manifest.subject_did === didOrSubject) return { manifest, orgDomain: undefined };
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
      const markdownCheck = await checkDocument(new TextEncoder().encode(markdownText), 'document.md', 'text/markdown');
      await this.checkRecipientHints(markdownCheck.recipients, manifest.subject_did);

      let blobRef;
      if (attachment?.bytes) {
        const encrypted = await encryptChecked(attachment, 'attachment.bin',
          (hints) => this.checkRecipientHints(hints, manifest.subject_did));
        await uploadEncryptedBlobToRelays(manifest.relays, encrypted.ref.blob_id, encrypted.encryptedBytes, {
          mode,
          fetchImpl,
          auth: { rootPrivateJwk: senderPrivateJwk, rootPublicJwk: senderPublicJwk ?? senderPrivateJwk },
          recipientBuckets: [await keyHashFromDid(manifest.subject_did)],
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
      acknowledge = true,
      dropAuth,
    }) {
      const { items, errors } = await collectInboxFromRelays(relays, rootPrivateJwk, rootPublicJwk, {
        fetchImpl,
        dropAuth,
      });

      const received = [];
      const ackedEnvelopeIds = [];
      const ackedBlobIds = [];
      for (const item of items) {
        try {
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
          let scanStatus = 'not_scanned';
          if (opened.payload?.markdown !== undefined) {
            if (typeof opened.payload.markdown !== 'string') throw new Error('Markdown 本文の形式が不正です。');
            const checked = await checkReceived(new TextEncoder().encode(opened.payload.markdown), 'document.md', opened.contentType);
            scanStatus = checked.scanStatus;
          }
          if (opened.payload?.blob_ref) {
            const ref = opened.payload.blob_ref;
            const encBytes = await downloadEncryptedBlobFromRelays(relays, ref.blob_id, { fetchImpl });
            const plainBytes = await decryptBlobBytes(encBytes, ref);
            const checked = await checkReceived(plainBytes, ref.filename, ref.mime_type);
            attachment = { filename: ref.filename, mimeType: checked.mimeType, bytes: plainBytes, scanStatus: checked.scanStatus };
          }

          let savedDriveFile = null;
          if (saveToGoogleDrive && googleVault && opened.payload?.markdown) {
            savedDriveFile = await googleVault.saveFile({
              name: `${opened.docId}.md`,
              content: opened.payload.markdown,
              mimeType: 'text/markdown',
            });
          }

          if (attachment) ackedBlobIds.push(opened.payload.blob_ref.blob_id);
          ackedEnvelopeIds.push(opened.envelopeId);
          received.push({
            envelopeId: opened.envelopeId,
            senderDid: opened.senderDid,
            docId: opened.docId,
            payload: opened.payload,
            attachment,
            verifiedVcs,
            savedDriveFile,
            scanStatus,
            sources: item.sources,
          });
        } catch (error) {
          errors.push({ url: item.sources[0]?.url ?? deliveryBaseUrl, error: error instanceof Error ? error.message : String(error) });
        }
      }

      let acked = { removed: 0, blobsDeleted: 0 };
      if (acknowledge && ackedEnvelopeIds.length > 0) {
        acked = await ackInboxEnvelopes(relays, rootPrivateJwk, rootPublicJwk, ackedEnvelopeIds, {
          blobIds: ackedBlobIds,
          fetchImpl,
        });
      }

      return { received, errors, acked };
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
          // The name is the relay's `verified_name`, which a self-asserted binding sets freely: text only.
          const nameLine = document.createElement('div');
          const badgeEl = document.createElement('strong');
          badgeEl.textContent = `[${badge}]`;
          nameLine.append(badgeEl, ` ${resolved.verifiedName ?? ''}${cacheNote}`);
          const didLine = document.createElement('div');
          didLine.style.cssText = 'margin-top:4px;word-break:break-all;font-family:monospace;';
          didLine.textContent = lastDid;
          resultBox.replaceChildren(nameLine, didLine);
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

    async getOrCreateSessionThreadAuth(explicitAuth) {
      if (explicitAuth?.rootPrivateJwk && explicitAuth?.rootPublicJwk) {
        return explicitAuth;
      }
      if (!this._sessionThreadAuth) {
        const pair = await generateSigningKeyPair();
        this._sessionThreadAuth = {
          rootPrivateJwk: pair.privateJwk,
          rootPublicJwk: pair.publicJwk,
        };
      }
      return this._sessionThreadAuth;
    },

    async sendSchoolRecordSubmission({
      auth,
      recipientDidOrSubject,
      threadId,
      procedure = 'school-record-transfer',
      title = 'school-record.docx',
      fields = {},
      attachment,
      verifiableCredentials = [],
    }) {
      const resolvedAuth = await this.getOrCreateSessionThreadAuth(auth);
      const { manifest, orgDomain, trustLevel, verifiedName } = await this.resolveRecipient(recipientDidOrSubject);
      const senderDid = didJwkFromPublicJwk(resolvedAuth.rootPublicJwk);
      const senderBucket = await keyHashFromDid(senderDid);
      const recipientBucket = await keyHashFromDid(manifest.subject_did);

      let blobRef;
      if (attachment?.bytes) {
        const encrypted = await encryptChecked(attachment, title,
          (hints) => this.checkRecipientHints(hints, manifest.subject_did));
        await uploadEncryptedBlobToRelays(manifest.relays, encrypted.ref.blob_id, encrypted.encryptedBytes, {
          mode: 'fallback',
          fetchImpl,
          auth: resolvedAuth,
        });
        blobRef = encrypted.ref;
      }

      const resolvedThreadId = threadId || `thr_sr_${Date.now().toString(36)}`;
      const messageId = `msg_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 7)}`;
      const cardPayload = {
        kind: 'submission',
        procedure,
        title,
        fields,
        submitted_at: Date.now(),
        ...(blobRef ? { blob_ref: blobRef } : {}),
        ...(Array.isArray(verifiableCredentials) && verifiableCredentials.length > 0
          ? { verifiable_credentials: verifiableCredentials }
          : {}),
      };

      const sealed = await sealDeliveryEnvelope({
        senderPrivateJwk: resolvedAuth.rootPrivateJwk,
        senderPublicJwk: resolvedAuth.rootPublicJwk,
        recipientManifest: manifest,
        docId: resolvedThreadId,
        contentType: 'application/json',
        payload: cardPayload,
      });

      const thread = await createDeliveryThread(
        deliveryBaseUrl,
        resolvedAuth,
        {
          threadId: resolvedThreadId,
          procedure,
          participants: [senderBucket, recipientBucket],
          messageId,
          envelope: sealed.envelope,
        },
        { fetchImpl },
      );

      return {
        thread,
        threadId: thread.thread_id,
        messageId,
        recipientDid: manifest.subject_did,
        orgDomain,
        trustLevel,
        verifiedName,
        blobRef,
      };
    },

    async postSchoolRecordThreadCard({
      auth,
      threadId,
      messageId,
      kind,
      recipientDidOrSubject,
      payload,
      attachment,
      inviteBucket,
    }) {
      const resolvedAuth = await this.getOrCreateSessionThreadAuth(auth);
      let envelopeText = typeof payload === 'string' ? payload : JSON.stringify(payload);
      if (recipientDidOrSubject) {
        const { manifest } = await this.resolveRecipient(recipientDidOrSubject);
        let blobRef;
        if (attachment?.bytes) {
          const encrypted = await encryptChecked(attachment, 'school-record.docx',
            (hints) => this.checkRecipientHints(hints, manifest.subject_did));
          await uploadEncryptedBlobToRelays(manifest.relays, encrypted.ref.blob_id, encrypted.encryptedBytes, {
            mode: 'fallback',
            fetchImpl,
            auth: resolvedAuth,
          });
          blobRef = encrypted.ref;
        }
        const basePayload = typeof payload === 'string' ? { text: payload } : payload;
        const sealed = await sealDeliveryEnvelope({
          senderPrivateJwk: resolvedAuth.rootPrivateJwk,
          senderPublicJwk: resolvedAuth.rootPublicJwk,
          recipientManifest: manifest,
          docId: threadId,
          contentType: 'application/json',
          payload: blobRef ? { ...basePayload, blob_ref: blobRef } : basePayload,
        });
        envelopeText = sealed.envelope;
      }
      return postDeliveryThreadMessage(
        deliveryBaseUrl,
        resolvedAuth,
        {
          threadId,
          messageId: messageId || `msg_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 7)}`,
          kind,
          envelope: envelopeText,
          ...(inviteBucket ? { inviteBucket } : {}),
        },
        { fetchImpl },
      );
    },

    async fetchSchoolRecordThread({ auth, encPrivateJwk, threadId, since = 0 }) {
      const resolvedAuth = await this.getOrCreateSessionThreadAuth(auth);
      const { thread, items } = await getDeliveryThread(deliveryBaseUrl, resolvedAuth, threadId, {
        since,
        fetchImpl,
      });
      const ownDid = didJwkFromPublicJwk(resolvedAuth.rootPublicJwk);
      const cards = [];
      for (const item of items) {
        let parsedPayload = null;
        try {
          if (item.envelope.startsWith('sdd1:')) {
            // Cards sealed for the other party (e.g. our own submission) cannot be opened here.
            if (encPrivateJwk) {
              const opened = await openDeliveryEnvelope(item.envelope, {
                recipientPrivateJwk: encPrivateJwk,
                recipientDid: ownDid,
              });
              parsedPayload = opened.payload;
            }
          } else {
            parsedPayload = JSON.parse(item.envelope);
          }
        } catch {
          parsedPayload = null;
        }
        cards.push({ ...item, payload: parsedPayload });
      }
      return { thread, cards };
    },

    async listSchoolRecordThreads({ auth, status } = {}) {
      const resolvedAuth = await this.getOrCreateSessionThreadAuth(auth);
      return listDeliveryThreads(deliveryBaseUrl, resolvedAuth, { status, fetchImpl });
    },

    openFormAssistDeliveryModal(initial = {}) {
      return this.openSchoolRecordDeliveryModal({
        procedure: 'e-application',
        ...initial,
      });
    },

    openSchoolRecordDeliveryModal(initial = {}) {
      if (typeof document === 'undefined') return;
      const existing = document.getElementById('sorane-school-record-delivery-modal');
      if (existing) existing.remove();

      let fields = initial.fields && typeof initial.fields === 'object' ? initial.fields : {};
      if (typeof initial.fieldsJson === 'string' && initial.fieldsJson.trim()) {
        try {
          const parsed = JSON.parse(initial.fieldsJson);
          if (parsed && typeof parsed === 'object') fields = parsed;
        } catch {
          // keep fallback fields
        }
      }
      const procedure = typeof initial.procedure === 'string' && initial.procedure
        ? initial.procedure
        : 'school-record-transfer';
      const isSchoolRecord = procedure === 'school-record-transfer';
      const verifiableCredentials = Array.isArray(initial.verifiableCredentials)
        ? initial.verifiableCredentials.filter((v) => typeof v === 'string' && v.trim())
        : [];
      const missingFields = Array.isArray(initial.missingFields) ? initial.missingFields : [];
      const docTitle = typeof initial.title === 'string' && initial.title
        ? initial.title
        : (isSchoolRecord ? 'school-record.docx' : 'e-application');
      const attachmentBytes = initial.attachmentBytes instanceof Uint8Array && initial.attachmentBytes.length > 0
        ? initial.attachmentBytes
        : null;
      const attachment = attachmentBytes
        ? {
            bytes: attachmentBytes,
            filename: docTitle,
            mimeType: 'application/vnd.openxmlformats-officedocument.wordprocessingml.document',
          }
        : undefined;
      const fieldLabelMap = {
        name: '児童の氏名',
        pupil_name: '児童の氏名',
        birth_date: '生年月日',
        birthDate: '生年月日',
        next_school: '進学先',
        nextSchool: '進学先',
      };

      const overlay = document.createElement('div');
      overlay.id = 'sorane-school-record-delivery-modal';
      overlay.style.cssText = 'position:fixed;inset:0;z-index:2147483000;background:rgba(15,23,42,.52);display:flex;align-items:center;justify-content:center;padding:16px;';

      const dialog = document.createElement('div');
      dialog.style.cssText = 'width:min(580px,100%);max-height:90vh;overflow:auto;background:#fff;color:#0f172a;border-radius:12px;padding:20px;box-shadow:0 24px 64px rgba(0,0,0,.32);font-family:system-ui,sans-serif;';
      dialog.innerHTML = `
        <div style="display:flex;align-items:center;justify-content:space-between;margin-bottom:10px;">
          <strong data-modal-heading style="font-size:15px;"></strong>
          <button type="button" data-close style="border:0;background:transparent;font-size:18px;cursor:pointer;">✕</button>
        </div>
        <div data-doc-title style="font-size:12px;color:#475569;margin-bottom:4px;"></div>
        <div data-attachment-info style="font-size:12px;color:#0f766e;margin-bottom:10px;"></div>
        <div data-readiness style="padding:8px 10px;border-radius:8px;font-size:12px;margin-bottom:10px;"></div>
        <div data-fields style="display:grid;gap:6px;padding:10px;border-radius:8px;background:#f8fafc;border:1px solid #e2e8f0;font-size:12px;margin-bottom:12px;"></div>
        <label style="display:block;font-size:12px;font-weight:600;margin-bottom:4px;">送信先（学校・教育委員会・提出先機関の DID / 法人番号 / アカウント）</label>
        <div style="display:flex;gap:8px;margin-bottom:8px;">
          <input data-recipient type="text" placeholder="corp:jp:... / did:jwk:... / github:..." style="flex:1;padding:7px 10px;border:1px solid #cbd5e1;border-radius:6px;font:inherit;" />
          <button type="button" data-resolve style="padding:7px 12px;border:1px solid #cbd5e1;border-radius:6px;background:#fff;cursor:pointer;">宛先確認</button>
        </div>
        <div data-recipient-status style="font-size:12px;color:#475569;min-height:18px;margin-bottom:12px;"></div>
        <div style="display:flex;gap:8px;justify-content:flex-end;margin-bottom:14px;">
          <button type="button" data-send style="padding:8px 16px;border:0;border-radius:6px;background:#0f766e;color:#fff;font-weight:600;cursor:pointer;">確定して送信</button>
        </div>
        <div data-send-result style="display:none;padding:10px;border-radius:8px;background:#f0fdf4;border:1px solid #bbf7d0;font-size:12px;margin-bottom:12px;"></div>
        <div style="border-top:1px solid #e2e8f0;padding-top:10px;">
          <div style="display:flex;align-items:center;justify-content:space-between;margin-bottom:6px;">
            <strong style="font-size:13px;">スレッド・差し戻し確認</strong>
            <button type="button" data-refresh-threads style="padding:4px 10px;border:1px solid #cbd5e1;border-radius:6px;background:#fff;font-size:12px;cursor:pointer;">一覧更新</button>
          </div>
          <div data-threads-box style="font-size:12px;color:#475569;">送信済みのスレッドや差し戻しカードがここに表示されます。</div>
        </div>
      `;

      overlay.appendChild(dialog);
      document.body.appendChild(overlay);

      const close = () => overlay.remove();
      dialog.querySelector('[data-close]').addEventListener('click', close);
      overlay.addEventListener('click', (e) => {
        if (e.target === overlay) close();
      });

      dialog.querySelector('[data-modal-heading]').textContent = isSchoolRecord
        ? '指導要録の確認と暗号化送信'
        : '電子申請の確認と暗号化送信';
      dialog.querySelector('[data-doc-title]').textContent = `対象手続き: ${docTitle}`;
      const attachmentInfoEl = dialog.querySelector('[data-attachment-info]');
      const infoParts = [];
      if (attachmentBytes) {
        infoParts.push(`暗号化添付: ${docTitle} (${(attachmentBytes.length / 1024).toFixed(1)} KB)`);
      }
      if (verifiableCredentials.length > 0) {
        infoParts.push(`検証済み VC 同梱: ${verifiableCredentials.length}件`);
      }
      attachmentInfoEl.textContent = infoParts.length > 0
        ? infoParts.join(' / ')
        : '項目サマリーのみ送信';
      const readinessEl = dialog.querySelector('[data-readiness]');
      if (missingFields.length > 0) {
        readinessEl.style.background = '#fffbeb';
        readinessEl.style.border = '1px solid #fde68a';
        readinessEl.style.color = '#92400e';
        readinessEl.textContent = `未入力の項目があります (${missingFields.join(', ')})。このまま送信する場合は内容をご確認ください。`;
      } else {
        readinessEl.style.background = '#f0fdf4';
        readinessEl.style.border = '1px solid #bbf7d0';
        readinessEl.style.color = '#166534';
        readinessEl.textContent = '送信準備が整っています。送信先を確認して「確定して送信」を押してください。';
      }

      const fieldsEl = dialog.querySelector('[data-fields]');
      const rows = isSchoolRecord
        ? [
            ['児童の氏名', fields.name],
            ['生年月日', fields.birthDate],
            ['進学先', fields.nextSchool],
          ]
        : Object.entries(fields).map(([k, v]) => [fieldLabelMap[k] ?? k, String(v ?? '')]);
      for (const [label, val] of rows) {
        const row = document.createElement('div');
        row.style.cssText = 'display:flex;justify-content:space-between;gap:12px;';
        const k = document.createElement('span');
        k.style.fontWeight = '600';
        k.textContent = label;
        const v = document.createElement('span');
        v.textContent = typeof val === 'string' && val.trim() ? val.trim() : '（空欄）';
        row.append(k, v);
        fieldsEl.appendChild(row);
      }

      const recipientInput = dialog.querySelector('[data-recipient]');
      const recipientStatus = dialog.querySelector('[data-recipient-status]');
      const sendBtn = dialog.querySelector('[data-send]');
      const sendResult = dialog.querySelector('[data-send-result]');
      const threadsBox = dialog.querySelector('[data-threads-box]');

      if (typeof initial.recipient === 'string') {
        recipientInput.value = initial.recipient;
      }

      dialog.querySelector('[data-resolve]').addEventListener('click', async () => {
        const q = recipientInput.value.trim();
        if (!q) return;
        recipientStatus.textContent = '宛先を解決中…';
        try {
          const resolved = await this.resolveRecipient(q);
          const badge = resolved.trustLevel ? formatTrustBadgeLabel(resolved.trustLevel) : '解決済';
          recipientStatus.textContent = `[${badge}] ${resolved.verifiedName ?? ''} (${resolved.manifest.subject_did})`;
        } catch (err) {
          recipientStatus.textContent = `解決エラー: ${err instanceof Error ? err.message : String(err)}`;
        }
      });

      const refreshThreads = async () => {
        threadsBox.textContent = '読み込み中…';
        try {
          const threads = await this.listSchoolRecordThreads();
          if (!threads || threads.length === 0) {
            threadsBox.textContent = '表示できるスレッドはありません。';
            return;
          }
          threadsBox.textContent = '';
          for (const t of threads) {
            const cardWrap = document.createElement('div');
            cardWrap.style.cssText = 'padding:8px;border:1px solid #e2e8f0;border-radius:6px;margin-top:6px;';
            const item = document.createElement('div');
            item.style.cssText = 'display:flex;justify-content:space-between;align-items:center;gap:8px;';
            const meta = document.createElement('span');
            meta.textContent = `${t.thread_id} (${t.status})`;
            const btn = document.createElement('button');
            btn.type = 'button';
            btn.textContent = '詳細';
            btn.style.cssText = 'padding:3px 8px;border:1px solid #cbd5e1;border-radius:4px;background:#fff;cursor:pointer;font-size:11px;';
            const detailBox = document.createElement('div');
            detailBox.style.cssText = 'margin-top:6px;display:grid;gap:6px;';

            btn.addEventListener('click', async () => {
              const detail = await this.fetchSchoolRecordThread({ threadId: t.thread_id });
              const clarCards = detail.cards.filter((c) => c.kind === 'clarification_request');
              meta.textContent = `${t.thread_id} (${t.status}) — メッセージ ${detail.cards.length}件` + (clarCards.length ? ` / 差し戻し ${clarCards.length}件` : '');
              detailBox.textContent = '';
              for (const card of clarCards) {
                const payload = card.payload && typeof card.payload === 'object' ? card.payload : {};
                const fieldId = typeof payload.field_id === 'string' ? payload.field_id : '';
                const reason = typeof payload.reason === 'string' ? payload.reason : '差し戻し理由を確認してください';
                const clarEl = document.createElement('div');
                clarEl.style.cssText = 'padding:6px 8px;border-radius:6px;background:#fffbeb;border:1px solid #fde68a;font-size:11px;';
                const titleEl = document.createElement('div');
                titleEl.style.fontWeight = '600';
                titleEl.textContent = fieldId ? `差し戻し対象: ${fieldLabelMap[fieldId] ?? fieldId}` : '差し戻し確認';
                const reasonEl = document.createElement('div');
                reasonEl.style.marginTop = '2px';
                reasonEl.textContent = reason;
                const actionsEl = document.createElement('div');
                actionsEl.style.cssText = 'display:flex;gap:6px;margin-top:6px;';

                if (fieldId) {
                  const jumpBtn = document.createElement('button');
                  jumpBtn.type = 'button';
                  jumpBtn.textContent = '該当欄へ移動';
                  jumpBtn.style.cssText = 'padding:3px 8px;border:1px solid #d97706;border-radius:4px;background:#fff;color:#92400e;cursor:pointer;font-size:11px;';
                  jumpBtn.addEventListener('click', () => {
                    close();
                    if (typeof window !== 'undefined') {
                      window.soraneFocusStudentRecordField?.(fieldId);
                      window.dispatchEvent(new CustomEvent('sorane:school-record-focus-field', {
                        detail: { fieldId, threadId: t.thread_id },
                      }));
                    }
                  });
                  actionsEl.appendChild(jumpBtn);
                }

                const target = recipientInput.value.trim();
                const resubmitBtn = document.createElement('button');
                resubmitBtn.type = 'button';
                resubmitBtn.textContent = 'このスレッドに再提出';
                resubmitBtn.style.cssText = 'padding:3px 8px;border:0;border-radius:4px;background:#0f766e;color:#fff;cursor:pointer;font-size:11px;';
                resubmitBtn.addEventListener('click', async () => {
                  resubmitBtn.disabled = true;
                  try {
                    const posted = await this.postSchoolRecordThreadCard({
                      threadId: t.thread_id,
                      kind: 'submission',
                      recipientDidOrSubject: target || undefined,
                      attachment,
                      payload: {
                        kind: 'submission',
                        procedure,
                        title: docTitle,
                        fields,
                        resubmitted_at: Date.now(),
                        ...(verifiableCredentials.length > 0 ? { verifiable_credentials: verifiableCredentials } : {}),
                      },
                    });
                    meta.textContent = `${t.thread_id} (${posted.thread.status}) — 再提出済み`;
                  } finally {
                    resubmitBtn.disabled = false;
                  }
                });
                actionsEl.appendChild(resubmitBtn);

                clarEl.append(titleEl, reasonEl, actionsEl);
                detailBox.appendChild(clarEl);
              }
            });
            item.append(meta, btn);
            cardWrap.append(item, detailBox);
            threadsBox.appendChild(cardWrap);
          }
        } catch (err) {
          threadsBox.textContent = `スレッド取得エラー: ${err instanceof Error ? err.message : String(err)}`;
        }
      };

      dialog.querySelector('[data-refresh-threads]').addEventListener('click', refreshThreads);

      sendBtn.addEventListener('click', async () => {
        const target = recipientInput.value.trim();
        if (!target) {
          recipientStatus.textContent = '送信先を入力してください。';
          return;
        }
        sendBtn.disabled = true;
        sendResult.style.display = 'block';
        sendResult.style.background = '#f8fafc';
        sendResult.style.borderColor = '#e2e8f0';
        sendResult.textContent = '暗号化スレッドを作成して送信中…';
        try {
          const res = await this.sendSchoolRecordSubmission({
            recipientDidOrSubject: target,
            procedure,
            title: docTitle,
            fields,
            attachment,
            verifiableCredentials,
          });
          sendResult.style.background = '#f0fdf4';
          sendResult.style.borderColor = '#bbf7d0';
          sendResult.textContent = `送信完了: thread_id=${res.threadId} (状態: ${res.thread.status})`;
          void refreshThreads();
        } catch (err) {
          sendResult.style.background = '#fef2f2';
          sendResult.style.borderColor = '#fecaca';
          sendResult.textContent = `送信エラー: ${err instanceof Error ? err.message : String(err)}`;
        } finally {
          sendBtn.disabled = false;
        }
      });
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
  window.addEventListener('sorane:school-record-delivery', (event) => {
    const detail = (event && typeof event === 'object' && 'detail' in event) ? event.detail : {};
    bridge.openSchoolRecordDeliveryModal(detail ?? {});
  });
  window.addEventListener('sorane:form-assist-delivery', (event) => {
    const detail = (event && typeof event === 'object' && 'detail' in event) ? event.detail : {};
    bridge.openFormAssistDeliveryModal(detail ?? {});
  });
  window.addEventListener('sorane:start-action', (event) => {
    const action = (event && typeof event === 'object' && 'detail' in event) ? event.detail?.action : '';
    if (action === 'delivery-resolve') {
      bridge.openReconcileDeliveryModal({});
    } else if (action === 'school-record-delivery') {
      bridge.openSchoolRecordDeliveryModal({});
    } else if (action === 'form-assist-delivery') {
      bridge.openFormAssistDeliveryModal({});
    }
  });
}
