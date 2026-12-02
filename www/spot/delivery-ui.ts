// SPDX-License-Identifier: AGPL-3.0-only
// Browser UI controller for Distributed Document Delivery v2 tab in www/spot/index.html.

import {
  ackInboxEnvelopes,
  buildChallengeHeaders,
  collectInboxFromRelays,
  collectPairwiseInboxes,
  createPairwiseIdentityStore,
  createProcessedEnvelopeStore,
  deliverEnvelopeToRelays,
  downloadEncryptedBlobFromRelays,
  uploadEncryptedBlobToRelays,
} from './delivery-client.js';
import {
  assertRecipientMatches,
  createOrgOpenAuditEntry,
  createSignedManifest,
  decryptBlobBytes,
  encryptBlobBytes,
  extractRecipientDidFromDocument,
  generateEncryptionKeyPair,
  generateSigningKeyPair,
  keyHashFromDid,
  openDeliveryEnvelope,
  sealDeliveryEnvelope,
  verifySignedManifest,
  type DeliveryDocumentPayload,
  type DeliveryEncryptionAlg,
  type DeliveryPrivateJwk,
  type DeliveryPublicJwk,
  type DeliverySigningPrivateJwk,
  type DeliverySigningPublicJwk,
  type EndpointManifest,
  type RelayEndpoint,
} from './delivery-envelope.js';
import {
  createAliasVaultStore,
  formatTrustBadgeLabel,
  resolveAliasWithVaultCache,
  presentSdJwtWithKeyBinding,
  stripSdJwtDisclosures,
} from './alias-vault.js';
import { downloadBlob } from './export.js';
import { checkedDocumentMime, documentRecipientQueries, inspectDeliveryDocument, pinnedRecipientAlias, withVerifiedRecipient } from './delivery-document.js';
import {
  corporateAliasKey,
  derivePersonBlindAlias,
} from './alias-resolver.js';

interface DeliveryIdentityState {
  rootDid: string;
  rootPublicJwk: DeliverySigningPublicJwk;
  rootPrivateJwk: DeliverySigningPrivateJwk;
  signingKey?: {
    id: string;
    alg: string;
    publicKeyJwk: DeliverySigningPublicJwk;
    privateKeyJwk: DeliverySigningPrivateJwk;
  };
  encId: string;
  encAlg: DeliveryEncryptionAlg;
  encPublicJwk: DeliveryPublicJwk;
  encPrivateJwk: DeliveryPrivateJwk;
  seq: number;
  manifest: EndpointManifest | null;
}

const DELIVERY_IDENTITY_KEY = 'sorane.delivery.identity.v2';

function byId<T extends HTMLElement>(id: string): T {
  const el = document.getElementById(id);
  if (!el) throw new Error(`Missing element: #${id}`);
  return el as T;
}

function loadIdentity(): DeliveryIdentityState | null {
  try {
    const raw = localStorage.getItem(DELIVERY_IDENTITY_KEY);
    return raw ? (JSON.parse(raw) as DeliveryIdentityState) : null;
  } catch {
    return null;
  }
}

function saveIdentity(state: DeliveryIdentityState): void {
  localStorage.setItem(DELIVERY_IDENTITY_KEY, JSON.stringify(state));
}

function parseRelaysInput(text: string): RelayEndpoint[] {
  const origin = typeof location !== 'undefined' && location.origin && location.origin !== 'null'
    ? location.origin
    : '';
  const lines = text
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter(Boolean);
  return lines.map((rawLine, index) => {
    const line = rawLine.startsWith('/') && origin ? `${origin}${rawLine}` : rawLine;
    const provider: RelayEndpoint['provider'] = line.includes('firebase') || line.includes('web.app')
      ? 'firebase'
      : line.includes('drive.google.com') || line.includes('googleapis.com/drive') || line.startsWith('googledrive:')
        ? 'googledrive-drop'
        : line.includes('github')
          ? 'github-drop'
          : line.includes('gitlab')
            ? 'gitlab-drop'
            : 'cloudflare';
    return { priority: index + 1, url: line, provider };
  });
}

function httpRelayBases(relays: RelayEndpoint[]): string[] {
  const bases = relays
    .filter((r) => !r.url.startsWith('git:') && !r.url.startsWith('googledrive:') && r.provider !== 'googledrive-drop')
    .map((r) => r.url.replace(/\/+$/g, ''))
    .filter(Boolean);
  return bases.length > 0 ? [...new Set(bases)] : ['/api/delivery/v1'];
}

export function initDeliveryPanel(): void {
  const panel = document.getElementById('panel-delivery');
  if (!panel) return;

  let identity = loadIdentity();
  let resolvedRecipientManifest: EndpointManifest | null = null;

  const didOutput = byId<HTMLElement>('delivery-my-did');
  const relaysInput = byId<HTMLTextAreaElement>('delivery-my-relays');
  const idStatus = byId<HTMLElement>('delivery-id-status');
  const docInput = byId<HTMLTextAreaElement>('delivery-doc-text');
  const recipientInput = byId<HTMLInputElement>('delivery-recipient-lookup');
  const attachmentInput = byId<HTMLInputElement>('delivery-attachment-file');
  const sendModeSelect = byId<HTMLSelectElement>('delivery-send-mode');
  const sendStatus = byId<HTMLElement>('delivery-send-status');
  const inboxOutput = byId<HTMLElement>('delivery-inbox-list');

  const renderIdentity = (): void => {
    if (!identity) {
      didOutput.textContent = '未生成（「鍵ベース DID を生成」を押してください）';
      return;
    }
    didOutput.textContent = identity.rootDid;
  };

  renderIdentity();

  byId<HTMLButtonElement>('btn-delivery-gen-id').addEventListener('click', async () => {
    const root = await generateSigningKeyPair();
    const subSign = await generateSigningKeyPair();
    const enc = await generateEncryptionKeyPair('#enc-1');
    const relays = parseRelaysInput(relaysInput.value);
    const signingKey = {
      id: '#sign-op-1',
      alg: 'ES256',
      publicKeyJwk: subSign.publicJwk,
      privateKeyJwk: subSign.privateJwk,
    };
    const manifest = await createSignedManifest({
      rootPrivateJwk: root.privateJwk,
      rootPublicJwk: root.publicJwk,
      seq: 1,
      encryptionKeys: [{ id: enc.id, alg: enc.alg, publicKeyJwk: enc.publicJwk }],
      signingKeys: [{ id: signingKey.id, alg: signingKey.alg, publicKeyJwk: signingKey.publicKeyJwk }],
      relays,
    });
    identity = {
      rootDid: root.did,
      rootPublicJwk: root.publicJwk,
      rootPrivateJwk: root.privateJwk,
      signingKey,
      encId: enc.id,
      encAlg: enc.alg,
      encPublicJwk: enc.publicJwk,
      encPrivateJwk: enc.privateJwk,
      seq: 1,
      manifest,
    };
    saveIdentity(identity);
    renderIdentity();
    idStatus.textContent = `did:jwk と署名付き Endpoint Manifest（${enc.alg} + 運用署名サブ鍵）を生成しました。`;
  });

  byId<HTMLButtonElement>('btn-delivery-publish-manifest').addEventListener('click', async () => {
    if (!identity) {
      idStatus.textContent = '先に鍵ベース DID を生成してください。';
      return;
    }
    const relays = parseRelaysInput(relaysInput.value);
    const nextSeq = identity.seq + 1;
    const manifest = await createSignedManifest({
      rootPrivateJwk: identity.rootPrivateJwk,
      rootPublicJwk: identity.rootPublicJwk,
      seq: nextSeq,
      encryptionKeys: [{ id: identity.encId, alg: identity.encAlg, publicKeyJwk: identity.encPublicJwk }],
      ...(identity.signingKey
        ? {
            signingKeys: [{
              id: identity.signingKey.id,
              alg: identity.signingKey.alg,
              publicKeyJwk: identity.signingKey.publicKeyJwk,
            }],
          }
        : {}),
      relays,
    });
    identity.seq = nextSeq;
    identity.manifest = manifest;
    saveIdentity(identity);

    const keyHash = await keyHashFromDid(identity.rootDid);
    let okCount = 0;
    for (const relay of relays) {
      if (relay.provider === 'github-drop' || relay.provider === 'gitlab-drop' || relay.provider === 'googledrive-drop') continue;
      try {
        const base = relay.url.replace(/\/+$/g, '');
        const res = await fetch(`${base}/manifests/${keyHash}`, {
          method: 'PUT',
          headers: { 'content-type': 'application/json' },
          body: JSON.stringify(manifest),
        });
        if (res.ok) okCount++;
      } catch {
        // Continue publishing to remaining healthy relays
      }
    }
    idStatus.textContent = `Manifest (seq=${nextSeq}) を ${okCount}/${relays.length} ノードへ登録しました。`;
  });

  byId<HTMLButtonElement>('btn-delivery-bind-git').addEventListener('click', async () => {
    if (!identity?.manifest) {
      idStatus.textContent = '先に鍵ベース DID と Manifest を生成してください。';
      return;
    }
    const provider = byId<HTMLSelectElement>('delivery-git-provider').value as 'github' | 'gitlab';
    const host = byId<HTMLInputElement>('delivery-git-host').value.trim();
    const token = byId<HTMLInputElement>('delivery-git-token').value.trim();
    const bases = httpRelayBases(parseRelaysInput(relaysInput.value));

    let okCount = 0;
    let lastSubject: string = provider;
    let lastError = '';
    for (const base of bases) {
      try {
        const res = await fetch(`${base}/accounts/bind`, {
          method: 'POST',
          headers: { 'content-type': 'application/json' },
          body: JSON.stringify({
            provider,
            host: host || undefined,
            access_token: token,
            manifest: identity.manifest,
          }),
        });
        const data = (await res.json()) as { ok?: boolean; binding?: { subject: string }; error?: string };
        if (!res.ok) {
          lastError = String(data.error ?? res.status);
          continue;
        }
        okCount += 1;
        if (data.binding?.subject) lastSubject = data.binding.subject;
      } catch (err) {
        lastError = err instanceof Error ? err.message : String(err);
      }
    }
    if (okCount === 0) {
      idStatus.textContent = `紐づけ失敗: ${lastError || 'all relays failed'}`;
      return;
    }
    idStatus.textContent = `${lastSubject} と ${identity.rootDid.slice(0, 28)}... を ${okCount}/${bases.length} ノードへ紐づけました。`;
  });

  byId<HTMLButtonElement>('btn-delivery-bind-oidc').addEventListener('click', async () => {
    if (!identity?.manifest) {
      idStatus.textContent = '先に鍵ベース DID と Manifest を生成してください。';
      return;
    }
    const expectedAudience = byId<HTMLInputElement>('delivery-oidc-client-id').value.trim();
    const idToken = byId<HTMLInputElement>('delivery-oidc-id-token').value.trim();
    const bases = httpRelayBases(parseRelaysInput(relaysInput.value));

    let okCount = 0;
    let lastSubject = 'google';
    let lastOrgDomain = '';
    let lastError = '';
    for (const base of bases) {
      try {
        const res = await fetch(`${base}/accounts/bind-oidc`, {
          method: 'POST',
          headers: { 'content-type': 'application/json' },
          body: JSON.stringify({
            provider: 'google',
            id_token: idToken,
            expected_audience: expectedAudience,
            manifest: identity.manifest,
          }),
        });
        const data = (await res.json()) as {
          binding?: { subject: string; org_domain?: string };
          error?: string;
        };
        if (!res.ok) {
          lastError = String(data.error ?? res.status);
          continue;
        }
        okCount += 1;
        if (data.binding?.subject) lastSubject = data.binding.subject;
        if (data.binding?.org_domain) lastOrgDomain = data.binding.org_domain;
      } catch (err) {
        lastError = err instanceof Error ? err.message : String(err);
      }
    }
    if (okCount === 0) {
      idStatus.textContent = `Google OIDC 紐づけ失敗: ${lastError || 'all relays failed'}`;
      return;
    }
    const orgLabel = lastOrgDomain ? ` [組織: ${lastOrgDomain}]` : '';
    idStatus.textContent = `${lastSubject}${orgLabel} と ${identity.rootDid.slice(0, 28)}... を ${okCount}/${bases.length} ノードへ紐づけました。`;
  });

  byId<HTMLButtonElement>('btn-delivery-bind-corp').addEventListener('click', async () => {
    if (!identity?.manifest) {
      idStatus.textContent = '先に鍵ベース DID と Manifest を生成してください。';
      return;
    }
    const rawCorp = byId<HTMLInputElement>('delivery-corp-number').value.trim();
    const credential = byId<HTMLInputElement>('delivery-corp-vc').value.trim();
    if (!rawCorp || !credential) {
      idStatus.textContent = '13桁法人番号と SD-JWT VC を入力してください。';
      return;
    }
    const bases = httpRelayBases(parseRelaysInput(relaysInput.value));
    const aliasKey = corporateAliasKey(rawCorp);

    let okCount = 0;
    let boundAlias = aliasKey;
    let lastError = '';
    for (const base of bases) {
      try {
        const res = await fetch(`${base}/aliases/bind`, {
          method: 'POST',
          headers: { 'content-type': 'application/json' },
          body: JSON.stringify({
            alias_key: aliasKey,
            trust_level: 'vc_attested',
            attestation: {
              format: 'sd-jwt',
              credential: await presentSdJwtWithKeyBinding({
                sdJwt: credential,
                holderDid: identity.manifest.subject_did,
                holderPrivateJwk: identity.rootPrivateJwk,
                relayBaseUrl: base,
              }),
            },
            manifest: identity.manifest,
          }),
        });
        const data = (await res.json()) as { binding?: { alias_key: string }; error?: string };
        if (!res.ok) {
          lastError = String(data.error ?? res.status);
          continue;
        }
        okCount += 1;
        if (data.binding?.alias_key) boundAlias = data.binding.alias_key;
      } catch (err) {
        lastError = err instanceof Error ? err.message : String(err);
      }
    }
    if (okCount === 0) {
      idStatus.textContent = `法人紐づけ失敗: ${lastError || 'all relays failed'}`;
      return;
    }
    idStatus.textContent = `${boundAlias} [公的VC検証済] と ${identity.rootDid.slice(0, 28)}... を ${okCount}/${bases.length} ノードへ紐づけました。`;
  });

  byId<HTMLButtonElement>('btn-delivery-bind-blind').addEventListener('click', async () => {
    if (!identity?.manifest) {
      idStatus.textContent = '先に鍵ベース DID と Manifest を生成してください。';
      return;
    }
    const tenantId = byId<HTMLInputElement>('delivery-blind-tenant').value.trim();
    const pepper = byId<HTMLInputElement>('delivery-blind-pepper').value;
    const name = byId<HTMLInputElement>('delivery-blind-name').value.trim();
    const birthDate = byId<HTMLInputElement>('delivery-blind-birth').value.trim();
    const address = byId<HTMLInputElement>('delivery-blind-addr').value.trim();
    const sex = byId<HTMLInputElement>('delivery-blind-sex').value.trim() || '9';
    const rawVc = byId<HTMLInputElement>('delivery-blind-vc').value.trim();

    if (!tenantId || !pepper || !name || !birthDate || !address) {
      idStatus.textContent = 'テナントID・Pepper・氏名・生年月日・住所を入力してください。';
      return;
    }
    const bases = httpRelayBases(parseRelaysInput(relaysInput.value));

    try {
      const { aliasKey } = await derivePersonBlindAlias({ name, birthDate, address, sex }, pepper);
      let okCount = 0;
      let boundAlias = aliasKey;
      let boundTrust = 'self_asserted';
      let lastError = '';

      for (const base of bases) {
        try {
          const bodyPayload: Record<string, unknown> = {
            alias_key: aliasKey,
            tenant_id: tenantId,
            manifest: identity.manifest,
          };
          if (rawVc) {
            bodyPayload.trust_level = 'vc_attested';
            bodyPayload.attestation = {
              format: 'sd-jwt',
              credential: await presentSdJwtWithKeyBinding({
                sdJwt: stripSdJwtDisclosures(rawVc),
                holderDid: identity.manifest.subject_did,
                holderPrivateJwk: identity.rootPrivateJwk,
                relayBaseUrl: base,
              }),
            };
          }
          const res = await fetch(`${base}/aliases/bind`, {
            method: 'POST',
            headers: { 'content-type': 'application/json' },
            body: JSON.stringify(bodyPayload),
          });
          const data = (await res.json()) as { binding?: { alias_key: string; trust_level: string }; error?: string };
          if (!res.ok) {
            lastError = String(data.error ?? res.status);
            continue;
          }
          okCount += 1;
          if (data.binding?.alias_key) boundAlias = data.binding.alias_key;
          if (data.binding?.trust_level) boundTrust = data.binding.trust_level;
        } catch (err) {
          lastError = err instanceof Error ? err.message : String(err);
        }
      }
      if (okCount === 0) {
        idStatus.textContent = `個人紐づけ失敗: ${lastError || 'all relays failed'}`;
        return;
      }
      idStatus.textContent = `${boundAlias} (${boundTrust}) をテナント ${tenantId} (${okCount}/${bases.length} ノード) に登録しました。`;
    } catch (err) {
      idStatus.textContent = `個人紐づけエラー: ${err instanceof Error ? err.message : String(err)}`;
    }
  });

  byId<HTMLButtonElement>('btn-delivery-unbind-alias').addEventListener('click', async () => {
    if (!identity) {
      idStatus.textContent = '先に鍵ベース DID を生成してください。';
      return;
    }
    const alias = byId<HTMLInputElement>('delivery-unbind-alias').value.trim();
    if (!alias) {
      idStatus.textContent = '解除する AliasKey を入力してください。';
      return;
    }
    const bases = httpRelayBases(parseRelaysInput(relaysInput.value));

    let okCount = 0;
    let unboundAlias = alias;
    let lastError = '';
    for (const base of bases) {
      try {
        const headers = await buildChallengeHeaders(identity.rootPrivateJwk, identity.rootPublicJwk, base);
        const res = await fetch(`${base}/aliases/bind?alias=${encodeURIComponent(alias)}`, {
          method: 'DELETE',
          headers,
        });
        const data = (await res.json()) as { ok?: boolean; alias_key?: string; error?: string };
        if (!res.ok) {
          lastError = String(data.error ?? res.status);
          continue;
        }
        okCount += 1;
        if (data.alias_key) unboundAlias = data.alias_key;
      } catch (err) {
        lastError = err instanceof Error ? err.message : String(err);
      }
    }
    if (okCount === 0) {
      idStatus.textContent = `解除失敗: ${lastError || 'all relays failed'}`;
      return;
    }
    idStatus.textContent = `${unboundAlias} の紐づけを ${okCount}/${bases.length} ノードから解除しました。`;
  });

  const aliasVault = createAliasVaultStore();
  const processedStore = createProcessedEnvelopeStore(typeof localStorage !== 'undefined' ? localStorage : null);
  const pairwiseStore = createPairwiseIdentityStore(typeof localStorage !== 'undefined' ? localStorage : null);
  const vaultListEl = document.getElementById('delivery-vault-list');

  const renderVaultList = (): void => {
    if (!vaultListEl) return;
    const entries = aliasVault.list();
    if (entries.length === 0) {
      vaultListEl.textContent = 'ピン留め済み宛先（TOFU Vault）はまだありません。';
      return;
    }
    vaultListEl.innerHTML = '';
    for (const entry of entries) {
      const row = document.createElement('div');
      row.style.cssText = 'display:flex;align-items:center;gap:6px;margin-top:4px;flex-wrap:wrap;';
      const label = document.createElement('span');
      label.textContent = `[${formatTrustBadgeLabel(entry.trustLevel)}] ${entry.verifiedName} (${entry.aliasKey})`;
      const useBtn = document.createElement('button');
      useBtn.type = 'button';
      useBtn.className = 'secondary';
      useBtn.textContent = '選択';
      useBtn.addEventListener('click', () => {
        recipientInput.value = entry.aliasKey;
        try {
          docInput.value = withVerifiedRecipient(docInput.value, entry.manifest.subject_did);
        } catch (error) {
          sendStatus.textContent = String(error);
          return;
        }
        resolvedRecipientManifest = entry.manifest;
        sendStatus.textContent = `ローカルVaultキャッシュから ${entry.verifiedName} [${formatTrustBadgeLabel(entry.trustLevel)}] を選択しました。`;
      });
      const refreshBtn = document.createElement('button');
      refreshBtn.type = 'button';
      refreshBtn.className = 'secondary';
      refreshBtn.textContent = '更新';
      refreshBtn.addEventListener('click', async () => {
        const relays = parseRelaysInput(relaysInput.value)
          .filter((r) => r.provider !== 'github-drop' && r.provider !== 'gitlab-drop')
          .map((r) => r.url);
        await resolveAliasWithVaultCache(entry.aliasKey, {
          vault: aliasVault,
          relayUrls: relays.length > 0 ? relays : ['/api/delivery/v1'],
          forceRefresh: true,
        });
        renderVaultList();
      });
      const removeBtn = document.createElement('button');
      removeBtn.type = 'button';
      removeBtn.className = 'secondary';
      removeBtn.textContent = '解除';
      removeBtn.addEventListener('click', () => {
        aliasVault.remove(entry.aliasKey);
        renderVaultList();
      });
      row.append(label, useBtn, refreshBtn, removeBtn);
      vaultListEl.appendChild(row);
    }
  };
  renderVaultList();

  async function resolveDeliveryRecipient(query: string) {
    const relayUrls = httpRelayBases(parseRelaysInput(relaysInput.value));
    if (query.startsWith('did:jwk:')) {
      const keyHash = await keyHashFromDid(query);
      for (const url of relayUrls) {
        try {
          const response = await fetch(`${url}/manifests/${keyHash}`);
          if (response.ok) {
            const manifest = await verifySignedManifest(await response.json());
            if (manifest.subject_did === query) return { manifest };
          }
        } catch {
          // Try the next configured directory mirror.
        }
      }
      return null;
    }
    return resolveAliasWithVaultCache(query, { vault: aliasVault, relayUrls });
  }

  byId<HTMLButtonElement>('btn-delivery-read-recipient').addEventListener('click', async () => {
    const currentText = docInput.value;
    const file = attachmentInput.files?.[0];
    sendStatus.textContent = '文書の宛先を確認中…';
    try {
      const checks = [];
      if (currentText) {
        checks.push(await inspectDeliveryDocument(new TextEncoder().encode(currentText), 'document.md', 'text/markdown'));
      }
      if (file) {
        checks.push(await inspectDeliveryDocument(new Uint8Array(await file.arrayBuffer()), file.name, file.type));
      }
      for (const check of checks) checkedDocumentMime(check);
      const { queries, names } = documentRecipientQueries(...checks.map((check) => check.recipients));
      if (names[0]) {
        const alias = pinnedRecipientAlias(names[0], aliasVault.list());
        if (alias && !queries.includes(alias)) queries.push(alias);
      }
      if (!queries.length) {
        sendStatus.textContent = names.length ? `文書の宛先名: ${names[0]}。照合用の法人番号、エイリアス、DID を指定してください。` : '文書に宛先候補が見つかりません。';
        return;
      }
      const matches = await Promise.all(queries.map(resolveDeliveryRecipient));
      const match = matches[0];
      if (!match || matches.some((other) => other?.manifest.subject_did !== match.manifest.subject_did)) {
        throw new Error('文書中の宛先を同じディレクトリ登録に照合できません。');
      }
      if (docInput.value !== currentText || attachmentInput.files?.[0] !== file) {
        throw new Error('文書が変わりました。もう一度宛先を読み取ってください。');
      }
      recipientInput.value = queries[0];
      const name = 'verifiedName' in match ? match.verifiedName ?? match.manifest.subject_did : match.manifest.subject_did;
      sendStatus.textContent = `文書の宛先候補${names[0] ? ` (${names[0]})` : ''}: ${name}。表示を確認して「宛先解決」を押してください。`;
    } catch (error) {
      sendStatus.textContent = `宛先読取エラー: ${error instanceof Error ? error.message : String(error)}`;
    }
  });

  byId<HTMLButtonElement>('btn-delivery-resolve-recipient').addEventListener('click', async () => {
    const query = recipientInput.value.trim();
    if (!query) return;
    resolvedRecipientManifest = null;
    try {
      const resolved = await resolveDeliveryRecipient(query);
      if (!resolved) {
        sendStatus.textContent = `宛先が見つかりません: ${query}`;
        return;
      }
      if (recipientInput.value.trim() !== query) return;
      docInput.value = withVerifiedRecipient(docInput.value, resolved.manifest.subject_did);
      resolvedRecipientManifest = resolved.manifest;
      const trust = 'trustLevel' in resolved ? ` [${formatTrustBadgeLabel(resolved.trustLevel)}] ${resolved.verifiedName}` : '';
      sendStatus.textContent = `宛先解決完了${trust} (${resolved.manifest.relays.length} リレー)。文書の recipient_did に反映しました。`;
      renderVaultList();
    } catch (err) {
      sendStatus.textContent = `解決エラー: ${err instanceof Error ? err.message : String(err)}`;
    }
  });

  const buildDropAuth = () => {
    const gitProvider = (document.getElementById('delivery-git-provider') as HTMLSelectElement | null)?.value;
    const gitToken = (document.getElementById('delivery-git-token') as HTMLInputElement | null)?.value.trim() || undefined;
    const driveInput = (document.getElementById('delivery-drive-token') as HTMLInputElement | null)?.value.trim() || undefined;
    const googleVault = (window as unknown as { soraneGoogleVault?: { getAccessToken?: () => string | null } }).soraneGoogleVault;
    const googleAccessToken = driveInput || googleVault?.getAccessToken?.() || undefined;
    return {
      ...(gitProvider === 'github' && gitToken ? { githubToken: gitToken } : {}),
      ...(gitProvider === 'gitlab' && gitToken ? { gitlabToken: gitToken } : {}),
      ...(googleAccessToken ? { googleAccessToken } : {}),
    };
  };

  byId<HTMLButtonElement>('btn-delivery-send').addEventListener('click', async () => {
    if (!identity) {
      sendStatus.textContent = '先に鍵ベース DID を生成してください。';
      return;
    }
    const text = docInput.value;
    const extractedDid = extractRecipientDidFromDocument(text, 'markdown');
    if (!extractedDid) {
      sendStatus.textContent = 'エラー: 文書内に recipient_did が記載されていません。';
      return;
    }
    const targetManifest = resolvedRecipientManifest ?? (
      extractedDid === identity.rootDid ? identity.manifest : null
    );
    if (!targetManifest) {
      sendStatus.textContent = '宛先 Manifest が未解決です（「宛先解決」を実行してください）。';
      return;
    }

    try {
      assertRecipientMatches(extractedDid, targetManifest.subject_did);
      const mode = sendModeSelect.value === 'fanout' ? 'fanout' : 'fallback';
      const attachedFile = attachmentInput.files?.[0];
      const documentCheck = await inspectDeliveryDocument(new TextEncoder().encode(text), 'document.md', 'text/markdown');
      checkedDocumentMime(documentCheck);
      const payload: DeliveryDocumentPayload = { markdown: text };
      const plainBytes = attachedFile ? new Uint8Array(await attachedFile.arrayBuffer()) : undefined;
      const attachmentCheck = attachedFile && plainBytes
        ? await inspectDeliveryDocument(plainBytes, attachedFile.name, attachedFile.type) : undefined;
      const mimeType = attachmentCheck ? checkedDocumentMime(attachmentCheck) : undefined;
      const { queries, names } = documentRecipientQueries(documentCheck.recipients, ...(attachmentCheck ? [attachmentCheck.recipients] : []));
      if (names[0]) {
        const alias = pinnedRecipientAlias(names[0], aliasVault.list());
        if (alias && !queries.includes(alias)) queries.push(alias);
      }
      for (const query of queries) {
        if (query === targetManifest.subject_did) continue;
        const resolved = await resolveDeliveryRecipient(query);
        if (resolved?.manifest.subject_did !== targetManifest.subject_did) {
          throw new Error('文書または添付の宛先と送信先が一致しません。');
        }
      }
      if (docInput.value !== text || attachmentInput.files?.[0] !== attachedFile) {
        throw new Error('送信前の確認中に文書が変更されました。');
      }

      if (attachedFile && plainBytes && mimeType) {
        const encrypted = await encryptBlobBytes(plainBytes, { filename: attachedFile.name, mimeType });
        await uploadEncryptedBlobToRelays(targetManifest.relays, encrypted.ref.blob_id, encrypted.encryptedBytes, {
          mode,
          auth: { rootPrivateJwk: identity.rootPrivateJwk, rootPublicJwk: identity.rootPublicJwk },
          recipientBuckets: [await keyHashFromDid(targetManifest.subject_did)],
        });
        payload.blob_ref = encrypted.ref;
      }

      const sealed = await sealDeliveryEnvelope({
        senderPrivateJwk: identity.rootPrivateJwk,
        senderPublicJwk: identity.rootPublicJwk,
        recipientManifest: targetManifest,
        docId: `doc-${Date.now()}`,
        contentType: 'text/markdown',
        payload,
      });
      const result = await deliverEnvelopeToRelays(targetManifest, sealed, {
        mode,
        dropAuth: buildDropAuth(),
      });
      const blobNote = payload.blob_ref ? ` + 添付Blob(${payload.blob_ref.filename})` : '';
      sendStatus.textContent = `送信完了 (${mode}): ${result.succeeded.length} ノード成功${blobNote} / ID=${sealed.envelopeId.slice(0, 12)}...`;
    } catch (err) {
      sendStatus.textContent = `送信ブロック/エラー: ${err instanceof Error ? err.message : String(err)}`;
    }
  });

  byId<HTMLButtonElement>('btn-delivery-fetch-inbox').addEventListener('click', async () => {
    if (!identity) {
      inboxOutput.textContent = '先に鍵ベース DID を生成してください。';
      return;
    }
    const actionsEl = document.getElementById('delivery-inbox-actions');
    if (actionsEl) actionsEl.innerHTML = '';

    const relays = parseRelaysInput(relaysInput.value);
    const dropAuth = buildDropAuth();
    const { items: mainItems, errors, reackedCount } = await collectInboxFromRelays(
      relays,
      identity.rootPrivateJwk,
      identity.rootPublicJwk,
      { dropAuth, processedStore },
    );
    const pairwiseActive = pairwiseStore.list().some((p) => p.active);
    const pairwiseResults = pairwiseActive
      ? await collectPairwiseInboxes(pairwiseStore, { dropAuth, processedStore })
      : [];
    const pairwiseItems = pairwiseResults.flatMap((res) => {
      const peer = pairwiseStore.get(res.peerKey);
      return res.items.map((it) => ({
        ...it,
        pairwisePeerKey: res.peerKey,
        encPrivateJwk: peer?.encPrivateJwk ?? identity!.encPrivateJwk,
        did: res.did,
      }));
    });
    const pairwiseErrors = pairwiseResults.flatMap((res) => res.errors);
    const items = [
      ...mainItems.map((it) => ({ ...it, pairwisePeerKey: null as string | null, encPrivateJwk: identity!.encPrivateJwk, did: identity!.rootDid })),
      ...pairwiseItems,
    ];
    const allErrors = [...errors, ...pairwiseErrors];
    if (items.length === 0) {
      const reackNote = reackedCount > 0 ? `（再送防止 re-ack: ${reackedCount} 件）` : '';
      inboxOutput.textContent = allErrors.length > 0
        ? `受信なし${reackNote}（一部ノードエラー: ${allErrors.map((e) => e.error).join(', ')}）`
        : `新着文書はありません。${reackNote}`;
      return;
    }

    const triggerDownload = (filename: string, bytes: Uint8Array, mime: string) => {
      const copy = new Uint8Array(bytes.byteLength);
      copy.set(bytes);
      downloadBlob(new Blob([copy.buffer], { type: mime }), filename);
    };

    const pinnedEntries = aliasVault.list();
    const lines: string[] = [];
    const ackedIds: string[] = [];
    let pendingBlobCount = 0;
    for (const item of items) {
      try {
        const opened = await openDeliveryEnvelope<DeliveryDocumentPayload>(item.envelope, {
          recipientPrivateJwk: item.encPrivateJwk,
          recipientDid: item.did,
        });
        if (opened.payload.markdown !== undefined) {
          if (typeof opened.payload.markdown !== 'string') throw new Error('Markdown 本文の形式が不正です。');
          checkedDocumentMime(await inspectDeliveryDocument(new TextEncoder().encode(opened.payload.markdown), 'document.md', opened.contentType));
        }
        const pinnedSender = pinnedEntries.find((e) => e.did === opened.senderDid);
        const quarantine = !pinnedSender || pinnedSender.trustLevel === 'self_asserted';
        const senderTrustLabel = pinnedSender
          ? `${pinnedSender.verifiedName} [${formatTrustBadgeLabel(pinnedSender.trustLevel)}]`
          : '隔離/未確認送信元';
        const auditEntry = await createOrgOpenAuditEntry({
          envelopeId: item.envelope_id,
          docId: opened.docId,
          recipientDid: item.did,
          openedByPrivateJwk: identity.rootPrivateJwk,
          openedByPublicJwk: identity.rootPublicJwk,
          openedByKid: `${identity.rootDid}#root`,
        });

        if (!opened.payload.blob_ref && !item.pairwisePeerKey) {
          ackedIds.push(item.envelope_id);
        } else if (opened.payload.blob_ref) {
          pendingBlobCount++;
        }
        const pwNote = item.pairwisePeerKey ? ` [Pairwise: ${item.pairwisePeerKey}]` : '';
        lines.push(
          `[${new Date(opened.issuedAt * 1000).toISOString()}] 送信元: ${senderTrustLabel} (${opened.senderDid.slice(0, 24)}...)${pwNote} (取得元: ${item.sources.length} ノード) / マルウェア未検査\n${opened.payload.markdown ?? JSON.stringify(opened.payload)}`,
        );

        if (actionsEl) {
          const row = document.createElement('div');
          row.className = 'row';
          row.style.gap = '6px';
          if (opened.payload.markdown) {
            const mdBytes = new TextEncoder().encode(opened.payload.markdown);
            const saveMdBtn = document.createElement('button');
            saveMdBtn.type = 'button';
            saveMdBtn.className = 'secondary';
            saveMdBtn.textContent = `Markdown 保存 (${opened.docId}.md)`;
            saveMdBtn.addEventListener('click', () => {
              triggerDownload(`${opened.docId}.md`, mdBytes, 'text/markdown;charset=utf-8');
            });
            const openEditorBtn = document.createElement('button');
            openEditorBtn.type = 'button';
            openEditorBtn.className = 'secondary';
            openEditorBtn.textContent = 'soraneDocs で開く';
            openEditorBtn.addEventListener('click', () => {
              try {
                localStorage.setItem('sorane.delivery.pendingOpenMarkdown', JSON.stringify({
                  name: `${opened.docId}.md`,
                  content: opened.payload.markdown,
                }));
              } catch {
                // Ignore storage errors
              }
              window.open('../editor.html', '_blank', 'noopener');
            });
            row.append(saveMdBtn, openEditorBtn);
          }
          if (opened.payload.blob_ref) {
            const ref = opened.payload.blob_ref;
            const dlBlobBtn = document.createElement('button');
            dlBlobBtn.type = 'button';
            dlBlobBtn.className = 'secondary';
            dlBlobBtn.textContent = quarantine
              ? `⚠ 未確認送信元の添付を復号保存 (${ref.filename})`
              : `添付を復号保存 (${ref.filename})`;
            dlBlobBtn.addEventListener('click', async () => {
              dlBlobBtn.disabled = true;
              try {
                const encBytes = await downloadEncryptedBlobFromRelays(relays, ref.blob_id);
                const plainBytes = await decryptBlobBytes(encBytes, ref);
                const mime = checkedDocumentMime(await inspectDeliveryDocument(plainBytes, ref.filename, ref.mime_type));
                triggerDownload(ref.filename, plainBytes, mime);
                const acked = await ackInboxEnvelopes(
                  relays,
                  identity!.rootPrivateJwk,
                  identity!.rootPublicJwk,
                  [item.envelope_id],
                  { blobIds: [ref.blob_id], dropAuth, processedStore },
                );
                dlBlobBtn.textContent = acked.removed > 0
                  ? `保存・リレー削除済み (${ref.filename})`
                  : `保存済み (${ref.filename})`;
              } catch (error) {
                dlBlobBtn.textContent = `添付を保留: ${error instanceof Error ? error.message : String(error)}`;
                dlBlobBtn.disabled = false;
              }
            });
            const scanStatus = document.createElement('span');
            scanStatus.textContent = 'マルウェア未検査';
            row.append(dlBlobBtn, scanStatus);
          }
          const auditBtn = document.createElement('button');
          auditBtn.type = 'button';
          auditBtn.className = 'secondary';
          auditBtn.textContent = '監査ログ保存';
          auditBtn.addEventListener('click', () => {
            const auditBytes = new TextEncoder().encode(JSON.stringify(auditEntry, null, 2));
            triggerDownload(`${opened.docId}.audit.json`, auditBytes, 'application/json;charset=utf-8');
          });
          row.append(auditBtn);
          if (row.childElementCount > 0) {
            actionsEl.appendChild(row);
          }
        }
      } catch (err) {
        lines.push(`復号失敗 (${item.envelope_id.slice(0, 10)}): ${err instanceof Error ? err.message : String(err)}`);
      }
    }

    let ackCount = 0;
    if (ackedIds.length > 0) {
      const ackRes = await ackInboxEnvelopes(
        relays,
        identity.rootPrivateJwk,
        identity.rootPublicJwk,
        ackedIds,
        { dropAuth, processedStore },
      );
      ackCount = ackRes.removed;
    }

    const reackNote = reackedCount > 0 ? ` / 再送防止 re-ack: ${reackedCount} 件` : '';
    const ackNote = ackCount > 0
      ? `\n\n[受信確認 ack: ${ackCount} 件をリレーから削除済み${reackNote}]`
      : pendingBlobCount > 0
        ? `\n\n[添付あり ${pendingBlobCount} 件: 添付の復号保存後にリレーから削除されます${reackNote}]`
        : reackNote
          ? `\n\n[${reackNote.slice(3)}]`
          : '';
    inboxOutput.textContent = `${lines.join('\n\n---\n\n')}${ackNote}`;
  });
}
