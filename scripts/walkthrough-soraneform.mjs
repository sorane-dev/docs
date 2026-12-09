// SPDX-License-Identifier: AGPL-3.0-only
// Run the applicant walkthrough with synthetic inputs and an in-memory soraneSend relay.
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { copyFile, mkdtemp, readFile, realpath, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createInterface as createPrompt } from 'node:readline/promises';
import { fileURLToPath } from 'node:url';
import { createLocalRecipient, openMcp, sha256 } from './soraneform-walkthrough-support.mjs';

const [binary = 'target/debug/ibisOffice', flag] = process.argv.slice(2);
assert(flag === undefined || flag === '--yes', 'Usage: node scripts/walkthrough-soraneform.mjs [ibisOffice] [--yes]');
const fixtures = fileURLToPath(new URL('../test/fixtures/', import.meta.url));
const demo = join(fixtures, 'soraneform');
const inputs = join(fixtures, 'structured-preview');
const fixture = await readFile(join(demo, 'site-entry.soraneform.json'));
const form = JSON.parse(fixture);
const { binding: spec } = form;
const sheet = spec.matcher.sheet;
const workbook = join(inputs, form.document.name);
assert.equal(sha256(await readFile(workbook)), form.document.sha256, '様式のハッシュが一致しません');
assert.equal(form.submission.destination, 'local-demo');

const folder = await realpath(await mkdtemp(join(tmpdir(), 'soraneform-')));
const { call, close } = openMcp(binary, folder);

async function confirm(question) {
  if (flag === '--yes') return true;
  const prompt = createPrompt({ input: process.stdin, output: process.stdout });
  try {
    return (await prompt.question(`${question} [y/N] `)).trim().toLowerCase() === 'y';
  } finally {
    prompt.close();
  }
}

async function walkthrough() {
  const copy = join(folder, form.document.name);
  await copyFile(workbook, copy);
  const { document_id } = await call('app_open_document', { path: copy });
  const args = { document_id, sheet, spec };
  await call('app_get_binding_schema', { spec });
  console.log(`様式を取得: ${spec.title} / ${spec.version}。原本の SHA-256 を照合しました。`);

  // The committed binding is an example of an approved mapping proposal.
  // The wallet fixture is a disclosed presentation, with issuer/holder trust unchecked.
  const sourceNames = {
    vault_profile: '本人プロフィール',
    wallet_presentation: 'Wallet の合成提示（未検証）',
    training_record: '本人が選んだ合成修了記録',
  };
  console.log('この様式が要求する情報: 氏名、研修名、修了年月日、管理番号（任意）');
  if (!await confirm('表示した項目の候補を、本人プロフィール・Wallet 提示・修了記録から探しますか？')) return;
  const wallet = await readFile(join(inputs, 'training.sd-jwt'), 'utf8');
  const namedCells = JSON.parse(await readFile(join(inputs, 'prefill-sd-jwt.json'), 'utf8'));
  const mappings = namedCells.mappings.map(({ target, label }) => ({
    target, label,
    source_path: form.acquisition[target].candidates.find(({ source }) => source === 'wallet_presentation')?.selector,
  }));
  const walletPreview = await call('xlsx_get_prefill_preview', {
    document_id, sheet, format: 'sd-jwt', source: wallet, mappings,
  });
  assert.equal(walletPreview.credential_trust, 'not_checked');
  assert.equal(walletPreview.changes.find(({ target }) => target === 'record_number').status, 'not_in_source');
  console.log('Wallet の提示には管理番号が含まれません。修了記録に別の候補があります。');

  const profile = JSON.parse(await readFile(join(demo, 'profile.json'), 'utf8'));
  const trainingRecord = JSON.parse(await readFile(join(inputs, 'training.json'), 'utf8'));
  const jsonSources = { vault_profile: profile, training_record: trainingRecord };
  const data = {};
  const selectedSources = {};
  for (const { path, constraints } of spec.nodes) {
    for (const { source, selector } of form.acquisition[path].candidates) {
      const value = source === 'wallet_presentation'
        ? walletPreview.changes.find(({ target, status }) => target === path && status === 'ready')?.proposed_value
        : jsonSources[source][selector.slice(1)];
      if (value != null) {
        data[path] = value;
        selectedSources[path] = sourceNames[source];
        break;
      }
    }
    if (constraints.required) assert(data[path], `必須項目が未入力: ${path}`);
  }
  const { plan, has_blocking_diagnostics } = await call('app_get_binding_plan', { ...args, payload: data });
  assert(!has_blocking_diagnostics, JSON.stringify(plan.diagnostics));
  assert.equal(plan.fields.length, Object.keys(data).length);
  assert(plan.fields.every(({ status }) => status === 'ready'));
  console.table(plan.fields.map(({ path, label, anchor_summary, current_display, proposed_display }) => ({
    項目: label, セル: anchor_summary, 現在: current_display, 候補: proposed_display, 出所: selectedSources[path],
  })));
  if (!await confirm('表示した候補を新しい申請書に反映しますか？')) return;
  if (flag === '--yes') {
    await call('app_apply_binding_plan', {
      ...args, payload: { ...data, applicant_name: '変更後' }, preview_id: plan.preview_id,
    }, true);
  }
  await call('app_apply_binding_plan', {
    ...args, payload: data, preview_id: plan.preview_id, selected_paths: Object.keys(data),
  });
  const path = join(folder, 'filled.xlsx');
  await call('app_save_document', { document_id, path });
  const saved = await call('app_open_document', { path });
  const extracted = await call('app_get_binding_extract', { ...args, document_id: saved.document_id });
  assert(extracted.valid, JSON.stringify(extracted.payload.diagnostics));
  assert.deepEqual(extracted.payload.data, data);
  assert.equal(sha256(await readFile(workbook)), form.document.sha256);
  const bytes = new Uint8Array(await readFile(path));

  const recipient = await createLocalRecipient('入構申請（サンプル）');
  const metadata = {
    version: 'sorane-application/0.1', submission_id: randomUUID(),
    form_id: spec.id, form_version: spec.version, template_sha256: sha256(fixture),
    document_sha256: sha256(bytes),
  };
  console.log('提出先: 架空施設（ローカル試用）', recipient.did);
  console.log('提出物: filled.xlsx と様式・提出 ID・ファイル照合用のメタデータ');
  if (!await confirm('この宛先と内容で提出しますか？')) return;

  const { receipt } = await recipient.send({
    bytes, filename: 'filled.xlsx',
    mimeType: 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
    metadata,
  });
  console.log('リレー受領', receipt);
  console.log('試験用受取クライアントで署名・復号・提出メタデータ・XLSX の一致を確認しました。');
}

try {
  await walkthrough();
} finally {
  await close();
  await rm(folder, { recursive: true, force: true });
}
