// SPDX-License-Identifier: AGPL-3.0-only
// Browser UI controller for Distributed Document Delivery v2 tab in www/spot/index.html.

import {
  collectInboxFromRelays,
  deliverEnvelopeToRelays,
} from './delivery-client.js';
import {
  assertRecipientMatches,
  createSignedManifest,
  extractRecipientDidFromDocument,
  generateEncryptionKeyPair,
  generateSigningKeyPair,
  keyHashFromDid,
  openDeliveryEnvelope,
  sealDeliveryEnvelope,
  type EndpointManifest,
  type P256Jwk,
  type RelayEndpoint,
} from './delivery-envelope.js';
import {
  createAliasVaultStore,
  formatTrustBadgeLabel,
  resolveAliasWithVaultCache,
} from './alias-vault.js';
import type { TrustLevel } from './alias-resolver.js';

interface DeliveryIdentityState {
  rootDid: string;
  rootPublicJwk: P256Jwk;
  rootPrivateJwk: P256Jwk;
  encId: string;
  encPublicJwk: P256Jwk;
  encPrivateJwk: P256Jwk;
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
  const lines = text
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter(Boolean);
  return lines.map((line, index) => {
    const provider: RelayEndpoint['provider'] = line.includes('firebase') || line.includes('web.app')
      ? 'firebase'
      : line.includes('github')
        ? 'github-drop'
        : line.includes('gitlab')
          ? 'gitlab-drop'
          : 'cloudflare';
    return { priority: index + 1, url: line, provider };
  });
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
    const enc = await generateEncryptionKeyPair('#enc-1');
    const relays = parseRelaysInput(relaysInput.value);
    const manifest = await createSignedManifest({
      rootPrivateJwk: root.privateJwk,
      rootPublicJwk: root.publicJwk,
      seq: 1,
      encryptionKeys: [{ id: enc.id, publicKeyJwk: enc.publicJwk }],
      relays,
    });
    identity = {
      rootDid: root.did,
      rootPublicJwk: root.publicJwk,
      rootPrivateJwk: root.privateJwk,
      encId: enc.id,
      encPublicJwk: enc.publicJwk,
      encPrivateJwk: enc.privateJwk,
      seq: 1,
      manifest,
    };
    saveIdentity(identity);
    renderIdentity();
    idStatus.textContent = 'did:jwk と署名付き Endpoint Manifest を生成しました。';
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
      encryptionKeys: [{ id: identity.encId, publicKeyJwk: identity.encPublicJwk }],
      relays,
    });
    identity.seq = nextSeq;
    identity.manifest = manifest;
    saveIdentity(identity);

    const keyHash = await keyHashFromDid(identity.rootDid);
    let okCount = 0;
    for (const relay of relays) {
      if (relay.provider === 'github-drop' || relay.provider === 'gitlab-drop') continue;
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
    const relays = parseRelaysInput(relaysInput.value);
    const primary = relays[0]?.url.replace(/\/+$/g, '') ?? '/api/delivery/v1';

    try {
      const res = await fetch(`${primary}/accounts/bind`, {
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
        idStatus.textContent = `紐づけ失敗: ${data.error ?? res.status}`;
        return;
      }
      idStatus.textContent = `${data.binding?.subject ?? provider} と ${identity.rootDid.slice(0, 28)}... を紐づけました。`;
    } catch (err) {
      idStatus.textContent = `通信エラー: ${err instanceof Error ? err.message : String(err)}`;
    }
  });

  byId<HTMLButtonElement>('btn-delivery-bind-oidc').addEventListener('click', async () => {
    if (!identity?.manifest) {
      idStatus.textContent = '先に鍵ベース DID と Manifest を生成してください。';
      return;
    }
    const expectedAudience = byId<HTMLInputElement>('delivery-oidc-client-id').value.trim();
    const idToken = byId<HTMLInputElement>('delivery-oidc-id-token').value.trim();
    const relays = parseRelaysInput(relaysInput.value);
    const primary = relays[0]?.url.replace(/\/+$/g, '') ?? '/api/delivery/v1';

    try {
      const res = await fetch(`${primary}/accounts/bind-oidc`, {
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
        idStatus.textContent = `Google OIDC 紐づけ失敗: ${data.error ?? res.status}`;
        return;
      }
      const orgLabel = data.binding?.org_domain ? ` [組織: ${data.binding.org_domain}]` : '';
      idStatus.textContent = `${data.binding?.subject ?? 'google'}${orgLabel} と ${identity.rootDid.slice(0, 28)}... を紐づけました。`;
    } catch (err) {
      idStatus.textContent = `通信エラー: ${err instanceof Error ? err.message : String(err)}`;
    }
  });

  const aliasVault = createAliasVaultStore();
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
        resolvedRecipientManifest = entry.manifest;
        docInput.value = `---\ntitle: 配布文書\nrecipient_did: "${entry.manifest.subject_did}"\n---\nここに文書本文を入力します。`;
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

  byId<HTMLButtonElement>('btn-delivery-resolve-recipient').addEventListener('click', async () => {
    const query = recipientInput.value.trim();
    if (!query) return;
    const relays = parseRelaysInput(relaysInput.value);
    const relayUrls = relays
      .filter((r) => r.provider !== 'github-drop' && r.provider !== 'gitlab-drop')
      .map((r) => r.url);

    try {
      let manifest: EndpointManifest | null = null;
      let orgDomain: string | undefined;
      let trustLevel: TrustLevel | undefined;
      let verifiedName: string | undefined;
      let fromCache = false;
      if (query.startsWith('did:jwk:')) {
        const keyHash = await keyHashFromDid(query);
        for (const relay of relays) {
          try {
            const res = await fetch(`${relay.url.replace(/\/+$/g, '')}/manifests/${keyHash}`);
            if (res.ok) {
              manifest = (await res.json()) as EndpointManifest;
              break;
            }
          } catch {
            // Try next mirror relay
          }
        }
      } else {
        const resolved = await resolveAliasWithVaultCache(query, {
          vault: aliasVault,
          relayUrls: relayUrls.length > 0 ? relayUrls : ['/api/delivery/v1'],
        });
        if (resolved) {
          manifest = resolved.manifest;
          orgDomain = resolved.orgDomain;
          trustLevel = resolved.trustLevel;
          verifiedName = resolved.verifiedName;
          fromCache = resolved.fromCache;
        }
      }

      if (!manifest) {
        sendStatus.textContent = `宛先が見つかりません: ${query}`;
        return;
      }
      resolvedRecipientManifest = manifest;
      docInput.value = `---\ntitle: 配布文書\nrecipient_did: "${manifest.subject_did}"\n---\nここに文書本文を入力します。`;
      const trustBadge = trustLevel ? ` [${formatTrustBadgeLabel(trustLevel)}]` : '';
      const nameBadge = verifiedName ? ` ${verifiedName}` : '';
      const orgBadge = orgDomain ? ` / 組織ドメイン: ${orgDomain}` : '';
      const cacheBadge = fromCache ? ' (ローカルVaultキャッシュ)' : '';
      sendStatus.textContent = `宛先解決完了${trustBadge}${nameBadge} (${manifest.relays.length} リレー${orgBadge})${cacheBadge}。文書の recipient_did に反映しました。`;
      renderVaultList();
    } catch (err) {
      sendStatus.textContent = `解決エラー: ${err instanceof Error ? err.message : String(err)}`;
    }
  });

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
      const sealed = await sealDeliveryEnvelope({
        senderPrivateJwk: identity.rootPrivateJwk,
        senderPublicJwk: identity.rootPublicJwk,
        recipientManifest: targetManifest,
        docId: `doc-${Date.now()}`,
        contentType: 'text/markdown',
        payload: { markdown: text },
      });
      const mode = sendModeSelect.value === 'fanout' ? 'fanout' : 'fallback';
      const result = await deliverEnvelopeToRelays(targetManifest, sealed, { mode });
      sendStatus.textContent = `送信完了 (${mode}): ${result.succeeded.length} ノード成功 / ID=${sealed.envelopeId.slice(0, 12)}...`;
    } catch (err) {
      sendStatus.textContent = `送信ブロック/エラー: ${err instanceof Error ? err.message : String(err)}`;
    }
  });

  byId<HTMLButtonElement>('btn-delivery-fetch-inbox').addEventListener('click', async () => {
    if (!identity) {
      inboxOutput.textContent = '先に鍵ベース DID を生成してください。';
      return;
    }
    const relays = parseRelaysInput(relaysInput.value);
    const { items, errors } = await collectInboxFromRelays(
      relays,
      identity.rootPrivateJwk,
      identity.rootPublicJwk,
    );
    if (items.length === 0) {
      inboxOutput.textContent = errors.length > 0
        ? `受信なし（一部ノードエラー: ${errors.map((e) => e.error).join(', ')}）`
        : '新着文書はありません。';
      return;
    }

    const lines: string[] = [];
    for (const item of items) {
      try {
        const opened = await openDeliveryEnvelope<{ markdown?: string }>(item.envelope, {
          recipientPrivateJwk: identity.encPrivateJwk,
          recipientDid: identity.rootDid,
        });
        lines.push(
          `[${new Date(opened.issuedAt * 1000).toISOString()}] 送信元: ${opened.senderDid.slice(0, 28)}... (取得元: ${item.sources.length} ノード)\n${opened.payload.markdown ?? JSON.stringify(opened.payload)}`,
        );
      } catch (err) {
        lines.push(`復号失敗 (${item.envelope_id.slice(0, 10)}): ${err instanceof Error ? err.message : String(err)}`);
      }
    }
    inboxOutput.textContent = lines.join('\n\n---\n\n');
  });
}
