// SPDX-License-Identifier: AGPL-3.0-only
import { corporateAliasKey, normalizeJapaneseOrgName } from './alias-normalization.js';
import { extractRecipientDidFromDocument } from './delivery-envelope.js';

export interface RecipientHints {
  did: string[];
  corporate_number: string[];
  alias: string[];
  name: string[];
}

export interface DeliveryDocumentCheck {
  detected: string | null;
  mime_type: string | null;
  rejection: string | null;
  recipients: RecipientHints;
}

type Inspect = (bytes: Uint8Array, name: string, mime: string) => string;

let inspector: Promise<Inspect> | undefined;

async function loadInspector(): Promise<Inspect> {
  const { loadWasm } = await import('../wasm-loader.js');
  const glueUrl = new URL('../pkg/ibis_office_app.js', import.meta.url);
  const manifestUrl = new URL('ibis_office_app_bg.manifest.json', glueUrl);
  const wasm = await import(glueUrl.href) as {
    default(options: { module_or_path: Promise<Response | WebAssembly.Module> }): Promise<unknown>;
    inspect_delivery_document: Inspect;
  };
  await wasm.default({ module_or_path: loadWasm(manifestUrl, () => {}) });
  return wasm.inspect_delivery_document;
}

export async function inspectDeliveryDocument(bytes: Uint8Array, name: string, mime: string): Promise<DeliveryDocumentCheck> {
  const host = globalThis as typeof globalThis & { ibisOfficeInspectDeliveryDocument?: Inspect };
  if (host.ibisOfficeInspectDeliveryDocument) {
    return JSON.parse(host.ibisOfficeInspectDeliveryDocument(bytes, name, mime)) as DeliveryDocumentCheck;
  }
  inspector ??= loadInspector().catch((error) => {
    inspector = undefined;
    throw error;
  });
  const inspect = await inspector;
  return JSON.parse(inspect(bytes, name, mime)) as DeliveryDocumentCheck;
}

export function checkedDocumentMime(check: DeliveryDocumentCheck): string {
  if (check.rejection || !check.mime_type) {
    throw new Error(`文書形式を確認できません (${check.rejection ?? 'unknown_format'}${check.detected ? `, ${check.detected}` : ''})`);
  }
  return check.mime_type;
}

export function documentRecipientQueries(...checks: RecipientHints[]): { queries: string[]; names: string[] } {
  const dids = [...new Set(checks.flatMap((hint) => hint.did))];
  const companies = [...new Set(checks.flatMap((hint) => hint.corporate_number.map(corporateAliasKey)))];
  const aliases = [...new Set(checks.flatMap((hint) => hint.alias))];
  const names = [...new Set(checks.flatMap((hint) => hint.name))];
  if ([dids, companies, aliases, names].some((group) => group.length > 1)) {
    throw new Error('文書に複数の宛先候補があります。宛先欄を確認してください。');
  }
  if (dids.some((did) => !did.startsWith('did:jwk:'))) {
    throw new Error('文書の宛先 DID は did:jwk で指定してください。');
  }
  return { queries: [...new Set([...companies, ...aliases, ...dids])], names };
}

export function pinnedRecipientAlias(name: string, entries: readonly { aliasKey: string; verifiedName: string; trustLevel: string; did: string }[]): string | undefined {
  const normalized = normalizeJapaneseOrgName(name);
  const matches = entries.filter((entry) => entry.trustLevel !== 'self_asserted'
    && entry.verifiedName && normalizeJapaneseOrgName(entry.verifiedName) === normalized);
  if (new Set(matches.map((entry) => entry.did)).size > 1) {
    throw new Error('宛先名に複数の登録が一致します。法人番号または DID を指定してください。');
  }
  return matches[0]?.aliasKey;
}

export function withVerifiedRecipient(markdown: string, did: string): string {
  const existing = extractRecipientDidFromDocument(markdown, 'markdown');
  if (existing) {
    if (existing !== did) throw new Error('文書の宛先 DID と照合結果が一致しません。');
    return markdown;
  }
  const field = `recipient_did: ${JSON.stringify(did)}`;
  const opening = markdown.match(/^---(\r?\n)(?=(?:[\s\S]*?\r?\n)?---(?:\r?\n|$))/);
  if (opening) {
    const start = opening[0].length;
    return markdown.slice(0, start) + field + opening[1] + markdown.slice(start);
  }
  return `---\n${field}\n---\n${markdown}`;
}
