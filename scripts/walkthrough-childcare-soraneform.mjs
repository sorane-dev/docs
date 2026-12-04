// SPDX-License-Identifier: AGPL-3.0-only
// Applicant-side prototype. Only the recorded public blanks and synthetic subjects are accepted.
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { mkdtemp, readFile, realpath, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { zipSync, unzipSync } from 'fflate';
import { createLocalRecipient, openMcp, sha256 } from './soraneform-walkthrough-support.mjs';

const [samples, binary = 'target/debug/ibisOffice', flag] = process.argv.slice(2);
assert(samples && (flag === undefined || flag === '--test'),
  'Usage: node scripts/walkthrough-childcare-soraneform.mjs SAMPLE_DIR [ibisOffice] [--test]');
const formBytes = await readFile(new URL('../test/fixtures/soraneform/sumida-childcare.soraneform.json', import.meta.url));
const form = JSON.parse(formBytes);
assert.equal(form.submission.destination, 'local-demo');
const folder = await realpath(await mkdtemp(join(tmpdir(), 'soraneform-childcare-')));
const mcp = openMcp(binary, folder);
const { call } = mcp;
const guardians = {
  a: { reason: 'external_employment', proof: { name: '架空 太郎', birth_date: '1988-04-12', issuer: '架空工業' } },
  b: { reason: 'external_employment', proof: { name: '架空 花子', birth_date: '1990-07-20', issuer: '架空商事' } },
};
const names = { guardian_a: guardians.a.proof.name, guardian_b: guardians.b.proof.name, child: '架空 春', sibling: '架空 夏' };
const submissionId = randomUUID();

function binding(sheet, nodes, id = form.id) {
  return { id, version: form.version, title: form.title, format: 'xlsx', capability: 'read_write',
    matcher: { sheet }, nodes };
}

function field(path, label, cells, codec) {
  assert(cells.every((cell) => /^\$?[A-Z]{1,3}\$?[1-9][0-9]{0,6}$/.test(cell)), 'シート名をセル番地に書けません');
  return { kind: 'field', path, label, anchors: cells.map((value) => ({ type: 'xlsx_cell', value })),
    codec: { kind: codec }, constraints: { required: true } };
}

async function open(path) {
  return (await call('app_open_document', { path })).document_id;
}

async function plan(document_id, spec, payload) {
  const args = { document_id, spec, sheet: spec.matcher.sheet, payload };
  const result = await call('app_get_binding_plan', args);
  assert(!result.has_blocking_diagnostics, JSON.stringify(result.plan.diagnostics));
  assert(result.plan.fields.every(({ status }) => status === 'ready'), JSON.stringify(result.plan.fields));
  return { args, plan: result.plan };
}

async function apply(review) {
  await call('app_apply_binding_plan', { ...review.args, preview_id: review.plan.preview_id });
}

async function extract(document_id, spec) {
  const result = await call('app_get_binding_extract', { document_id, spec, sheet: spec.matcher.sheet });
  assert(result.valid, JSON.stringify(result.payload.diagnostics));
  return result.payload.data;
}

async function loadBlank(filename, expected) {
  const bytes = await readFile(resolve(samples, filename));
  assert.equal(sha256(bytes), expected, `${filename}: 原本の版が一致しません`);
  const path = join(folder, filename);
  await writeFile(path, bytes);
  return path;
}

const employment = binding('標準的な様式', [
  field('issuer', '発行事業所', ['Z4'], 'text'),
  field('name', '本人氏名', ['I19'], 'text'),
  field('birth_date', '本人の生年月日', ['AD19', 'AH19', 'AJ19'], 'split_date_ymd'),
], 'demo.employment-evidence');

async function syntheticCertificate(subject, key, original) {
  const document_id = await open(original);
  await apply(await plan(document_id, employment, subject));
  const filename = `employment-${key}.xlsx`;
  const path = join(folder, filename);
  await call('app_save_document', { document_id, path });
  await call('app_close_document', { document_id });
  const reopened = await open(path);
  const data = await extract(reopened, employment);
  assert.deepEqual(data, subject);
  await call('app_close_document', { document_id: reopened });
  return { filename, path, data, bytes: new Uint8Array(await readFile(path)) };
}

function evidenceFor(selection, certificates) {
  const accepted = [];
  const errors = [];
  for (const [id, { reason, proof: subject }] of Object.entries(guardians)) {
    if (reason !== form.evidence.required_when) continue;
    const key = selection.get(id);
    const cert = Object.hasOwn(certificates, key) ? certificates[key] : null;
    if (!cert) {
      errors.push(`${subject.name}：外勤のため就労証明書が必要です。`);
    } else if (cert.data.name !== subject.name || cert.data.birth_date !== subject.birth_date) {
      errors.push(`${subject.name}：選択した就労証明書の氏名または生年月日が一致しません。`);
    } else {
      accepted.push({ subject: id, ...cert });
    }
  }
  return { accepted, errors };
}

const escapeHtml = (value) => String(value).replaceAll('&', '&amp;').replaceAll('<', '&lt;')
  .replaceAll('>', '&gt;').replaceAll('"', '&quot;');
const list = (items) => '<ul>' + items.map((item) => '<li>' + escapeHtml(item) + '</li>').join('') + '</ul>';

function page(title, content) {
  return `<!doctype html><html lang="ja"><meta charset="utf-8"><meta name="viewport" content="width=device-width">
<title>${escapeHtml(title)}</title>
<style>
:root{color-scheme:light;font:17px/1.65 system-ui,sans-serif;background:#f4f7f8;color:#152e35}
main{max-width:52rem;margin:3rem auto;padding:2rem;background:white;border:1px solid #c6d7dc;border-radius:14px}
h1{line-height:1.25}table{width:100%;border-collapse:collapse}td,th{text-align:left;padding:.6rem;border-bottom:1px solid #c6d7dc}
label,fieldset{display:block;margin:.7rem 0}button,select{font:inherit;padding:.35rem .65rem}
button{background:#00636c;color:white;border:0;border-radius:5px;cursor:pointer}a{color:#005967}
[role=alert]{padding:.4rem 1rem;border-left:4px solid #a83226;background:#fff6f3}
code{overflow-wrap:anywhere}@media(max-width:620px){main{margin:0;padding:1rem}td,th{padding:.25rem}}
</style><main><p>合成データ・ローカル試用</p><h1>${escapeHtml(title)}</h1>${content}</main></html>`;
}

let server;
try {
  const applicant = await loadBlank(form.document.name, form.document.sha256);
  const certBlank = await loadBlank('employment.xlsx', form.evidence.blank_template_sha256);
  const certificates = {};
  for (const [key, guardian] of Object.entries(guardians)) {
    certificates[key] = await syntheticCertificate(guardian.proof, key, certBlank);
  }
  const recipient = await createLocalRecipient('墨田区保育施設利用申込の合成試験');
  let phase = 'source';
  let preview;
  let frontC33;
  let packet;
  let receipt;
  let busy = false;

  const token = randomUUID();
  const formTag = (route, body) => `<form method="post" action="/${route}"><input type="hidden" name="token" value="${token}">${body}</form>`;
  function show(errors = [], selection = new URLSearchParams()) {
    if (phase === 'source') return page('墨田区 保育施設利用申込', `
<p>令和9年用の公開 XLSX（表・裏）を照合しました。合成プロフィールから氏名だけを取得します。</p>
${formTag('sources','<button>候補を確認する</button>')}`);
    if (phase === 'evidence') {
      const rows = preview.flatMap(({ args, plan }) => plan.fields.map((item) => {
        const source = form.bindings.find(({ sheet }) => sheet === args.sheet).fields.find(({ path }) => path === item.path).source;
        return `<tr>${[item.label, item.proposed_display, `${args.sheet} ${item.anchor_summary}`, source].map((v) => `<td>${escapeHtml(v)}</td>`).join('')}</tr>`;
      })).join('');
      const choices = Object.entries(guardians).map(([key, person]) =>
        `<label>${escapeHtml(person.proof.name)}（外勤）<br><select name="${key}"><option value="">証明書を選択</option>${
          Object.entries(certificates).map(([id, cert]) => `<option value="${id}" ${selection.get(key) === id ? 'selected' : ''}>${escapeHtml(cert.data.name)}・${escapeHtml(cert.data.issuer)}</option>`).join('')
        }</select></label>`).join('');
      return page('入力候補と添付を確認', `
<table><thead><tr><th>項目</th><th>候補</th><th>入力先</th><th>出所</th></tr></thead><tbody>${rows}</tbody></table>
${errors.length ? `<div role="alert">${list(errors)}</div>` : ''}
${formTag('review', `<fieldset><legend>勤務先の証明書（合成）</legend>${choices}</fieldset><button>申請一式を確認する</button>`)}`);
    }
    if (phase === 'review') return page('試験提出の確認', `
<p>試験宛先の DID <code>${escapeHtml(recipient.did)}</code></p>
<p>表裏の候補を適用し、保存後の XLSX から値を再確認しました。</p>
<p><a href="/package">申請書と就労証明書2件をダウンロード（ZIP）</a></p>
<h2>実際の提出前に人が確認する項目</h2>${list(form.manual)}
${errors.length ? `<div role="alert">${list(errors)}</div>` : ''}
${formTag('send', '<label><input type="checkbox" name="understood" value="yes"> 未記入の箇所を確認し、ローカルの試験宛先へ送る</label><button>試験提出する</button>')}`);
    return page('リレー受領（試験）', `<p>試験受取クライアントで署名を確認し、復号した申請書と就労証明書2件を個別に照合しました。</p>
<p>提出 ID <code>${escapeHtml(receipt.submission_id)}</code></p>
<p>自治体への正式受付は未実施です。<a href="https://www.city.sumida.lg.jp/kosodate_kyouiku/kosodate_site/azukeru/hoikuen/nyuuen/denshishinsei.html" rel="noreferrer">墨田区の電子申請案内</a></p>`);
  }

  server = createServer(async (request, response) => {
    const html = (status, body) => response.writeHead(status, {
      'Content-Type': 'text/html; charset=utf-8', 'Cache-Control': 'no-store',
    }).end(body);
    if (request.method === 'GET' && request.url === '/') return html(200, show());
    if (request.method === 'GET' && request.url === '/package' && packet) {
      return response.writeHead(200, { 'Content-Type': 'application/zip', 'Cache-Control': 'no-store',
        'Content-Disposition': 'attachment; filename="childcare-demo.zip"' }).end(packet.bytes);
    }
    if (request.method !== 'POST') return html(404, 'Not found');
    if (busy) return html(409, show(['処理中です。']));
    busy = true;
    try {
      const chunks = [];
      let size = 0;
      for await (const chunk of request) {
        size += chunk.length;
        if (size > 4096) return html(413, 'Request too large');
        chunks.push(chunk);
      }
      const submitted = new URLSearchParams(Buffer.concat(chunks).toString('utf8'));
      if (submitted.get('token') !== token) return html(403, 'Invalid request');
      if (request.url === '/sources' && phase === 'source') {
        const document_id = await open(applicant);
        frontC33 = (await call('xlsx_get_cells', { document_id, sheet: form.bindings[0].sheet, range: 'C33' })).rows;
        preview = [];
        for (const { sheet, fields } of form.bindings) {
          const spec = binding(sheet, fields.map(({ path, label, cell }) => field(path, label, [cell], 'text')));
          const payload = Object.fromEntries(fields.map(({ path }) => [path, names[path]]));
          preview.push(await plan(document_id, spec, payload));
        }
        phase = 'evidence';
      } else if (request.url === '/review' && phase === 'evidence') {
        const { accepted, errors } = evidenceFor(submitted, certificates);
        if (errors.length) return html(422, show(errors, submitted));
        const filled = join(folder, 'application.xlsx');
        for (const item of preview) await apply(item);
        await call('app_save_document', { document_id: preview[0].args.document_id, path: filled });
        const reopened = await open(filled);
        const front = await call('xlsx_get_cells', { document_id: reopened, sheet: form.bindings[0].sheet, range: 'C33' });
        assert.deepEqual(front.rows, frontC33);
        for (const { args } of preview) assert.deepEqual(await extract(reopened, args.spec), args.payload);

        const files = { 'application.xlsx': new Uint8Array(await readFile(filled)) };
        for (const item of accepted) {
          assert.equal(sha256(await readFile(item.path)), sha256(item.bytes));
          files[item.filename] = item.bytes;
        }
        const bytes = zipSync(files);
        const metadata = {
          version: 'sorane-application/0.1', submission_id: submissionId,
          form_id: form.id, form_version: form.version, template_sha256: sha256(formBytes),
          document_sha256: sha256(bytes), document_kind: 'application_zip',
          attachments: accepted.map(({ subject, filename }) => ({ subject, filename, sha256: sha256(files[filename]) })),
          application_sha256: sha256(files['application.xlsx']),
        };
        packet = { bytes, metadata, files };
        phase = 'review';
      } else if (request.url === '/send' && phase === 'review') {
        if (submitted.get('understood') !== 'yes') return html(422, show(['未記入の箇所を確認してください。']));
        const { restored, receipt: delivered } = await recipient.send({
          bytes: packet.bytes, filename: 'childcare-demo.zip', mimeType: 'application/zip', metadata: packet.metadata,
        });
        const extracted = unzipSync(restored);
        assert.deepEqual(Object.keys(extracted).sort(), Object.keys(packet.files).sort());
        assert.equal(sha256(extracted['application.xlsx']), packet.metadata.application_sha256);
        for (const { filename, sha256: digest } of packet.metadata.attachments) {
          assert.equal(sha256(extracted[filename]), digest);
        }
        receipt = delivered;
        phase = 'sent';
      } else {
        return html(409, show(['手順の順序を確認してください。']));
      }
      return html(200, show());
    } catch (error) {
      console.error(error);
      return html(500, page('試行を中止しました', '<p>端末のログを確認し、最初から試してください。</p>'));
    } finally {
      busy = false;
    }
  });
  await new Promise((done) => server.listen(0, '127.0.0.1', done));
  const url = `http://127.0.0.1:${server.address().port}`;
  console.log(`申請者ウォークスルー: ${url}`);
  if (flag === '--test') {
    const { chromium } = await import('playwright-core');
    const browser = await chromium.launch();
    try {
      const tab = await browser.newPage();
      await tab.goto(url);
      await tab.getByRole('button', { name: '候補を確認する' }).click();
      await tab.getByText('申込書（裏） C33', { exact: true }).waitFor();
      await tab.getByRole('button', { name: '申請一式を確認する' }).click();
      assert.equal(await tab.getByRole('alert').getByRole('listitem').count(), 2);
      await tab.locator('select[name="a"]').selectOption('b');
      await tab.locator('select[name="b"]').selectOption('a');
      await tab.getByRole('button', { name: '申請一式を確認する' }).click();
      assert.match(await tab.getByRole('alert').innerText(), /一致しません/);
      assert.equal(await tab.getByRole('alert').getByRole('listitem').count(), 2);
      await tab.locator('select[name="a"]').selectOption('a');
      await tab.locator('select[name="b"]').selectOption('b');
      await tab.getByRole('button', { name: '申請一式を確認する' }).click();
      await tab.getByRole('link', { name: /ダウンロード/ }).waitFor();
      const download = await tab.request.get(url + '/package');
      assert.deepEqual(Object.keys(unzipSync(new Uint8Array(await download.body()))),
        ['application.xlsx', 'employment-a.xlsx', 'employment-b.xlsx']);
      await tab.getByRole('button', { name: '試験提出する' }).click();
      await tab.getByRole('alert').getByText('未記入の箇所を確認してください。').waitFor();
      await tab.getByRole('checkbox').check();
      await tab.getByRole('button', { name: '試験提出する' }).click();
      await tab.getByRole('heading', { name: 'リレー受領（試験）' }).waitFor();
      console.log('PASS: 表裏の反映・添付不足と取り違えの拒否・送信確認・復号後の3ファイル照合');
    } finally {
      await browser.close();
    }
  } else {
    await new Promise((done) => process.once('SIGINT', done));
  }
} finally {
  if (server?.listening) {
    await new Promise((done) => {
      server.close(done);
      server.closeAllConnections();
    });
  }
  await mcp.close();
  await rm(folder, { recursive: true, force: true });
}
