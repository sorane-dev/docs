// SPDX-License-Identifier: AGPL-3.0-only
// Exercise the native Assistant with a deterministic local provider and export its proposal.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { mkdtemp, readFile, realpath, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { openMcp, sha256 } from './soraneform-walkthrough-support.mjs';

const [original, output, binary = 'target/debug/ibisOffice'] = process.argv.slice(2);
assert(original && output, 'Usage: node scripts/capture-childcare-soraneform-proposal.mjs ORIGINAL_XLSX OUTPUT_JSON [ibisOffice]');
const fixture = (name) => new URL('../test/fixtures/soraneform/' + name, import.meta.url);
const form = JSON.parse(await readFile(fixture('sumida-childcare.soraneform.json')));
const response = JSON.parse(await readFile(fixture('sumida-proposal.replay.json')));
const workbook = await readFile(original);
assert.equal(response.document_sha256, form.document.sha256);
assert.equal(sha256(workbook), form.document.sha256, '公開原本のハッシュが一致しません');

const folder = await realpath(await mkdtemp(join(tmpdir(), 'sf-native-')));
const socket = join(folder, 'ai.sock');
const xlsx = join(folder, form.document.name);
await writeFile(xlsx, workbook);
let readObserved = false;
const provider = createServer(async (request, res) => {
  try {
    if (request.method !== 'POST' || request.url !== '/v1/chat/completions') {
      res.writeHead(404).end();
      return;
    }
    const input = JSON.parse(await new Response(request).text());
    const results = input.messages.filter(({ role }) => role === 'tool');
    let delta;
    if (results.length) {
      const values = Object.fromEntries(results.map((result) => [
        result.tool_call_id, JSON.parse(result.content).rows[0][0],
      ]));
      assert.equal(values.read_guardian, '父');
      assert.match(values.read_relative, /^同居親族について/);
      readObserved = true;
      const rows = response.fields.map(({ path, sheet, cell }) => `| ${path} | ${sheet} | ${cell} |`).join('\n');
      delta = { content: [
        '表裏の見出しから作った試用の対応案です。入力欄の結合と位置を確認してください。',
        '', '| 項目 | シート | 候補セル |', '| --- | --- | --- |', rows,
        '', '外勤のチェックは手入力です。事務欄と個人番号欄は転記対象から外します。',
        '', '```json', JSON.stringify(response, null, 2), '```',
      ].join('\n') };
    } else {
      assert(input.tools.some(({ function: tool }) => tool.name === 'xlsx_get_cells'));
      const reads = [
        { id: 'read_guardian', sheet: '申込書（表）', range: 'C9' },
        { id: 'read_relative', sheet: '申込書（裏）', range: 'B31' },
      ];
      delta = { tool_calls: reads.map(({ id, sheet, range }, index) => ({
        index, id, type: 'function',
        function: { name: 'xlsx_get_cells', arguments: JSON.stringify({ sheet, range }) },
      })) };
    }
    res.writeHead(200, { 'Content-Type': 'text/event-stream' });
    res.end('data: ' + JSON.stringify({ choices: [
      { index: 0, delta, finish_reason: results.length ? 'stop' : 'tool_calls' },
    ] }) + '\n\ndata: [DONE]\n\n');
  } catch {
    res.writeHead(422).end('The replay expected a successful native workbook label read.');
  }
});
await new Promise((done) => provider.listen(0, '127.0.0.1', done));
const gui = spawn(resolve(binary), ['--assistant-socket', socket, xlsx], {
  stdio: ['ignore', 'ignore', 'inherit'],
  env: {
    ...process.env,
    IBIS_AI_PROVIDER: 'openai',
    IBIS_AI_BASE_URL: `http://127.0.0.1:${provider.address().port}/v1`,
    IBIS_AI_API_KEY: 'soraneform-replay',
    IBIS_AI_MODEL: 'soraneform-replay',
  },
});
const exited = new Promise((done) => gui.once('close', done));
let launchError;
gui.on('error', (error) => { launchError = error; });
const mcp = openMcp(binary, folder, ['--assistant-socket', socket]);

async function awaitState(read, check) {
  for (let attempt = 0; attempt < 50; attempt++) {
    if (launchError) throw launchError;
    const value = await read();
    if (check(value)) return value;
    await delay(200);
  }
  throw new Error('soraneDocs Assistant の応答がタイムアウトしました');
}

try {
  const status = await awaitState(() => mcp.call('assistant_status', {}), ({ document_ready }) => document_ready);
  assert.equal(status.kind, 'gui');
  assert.equal(status.path, xlsx);
  const { run_id } = await mcp.call('assistant_prompt', {
    text: '墨田区の保育施設利用申込を soraneForm にするため、原本の見出しと入力欄を読んで対応案を JSON で示してください。原本を編集しないでください。',
    harness: 'builtin',
  });
  const result = await awaitState(() => mcp.call('assistant_result', { run_id }),
    ({ summary }) => !['running', 'queued'].includes(summary.state));
  assert.equal(result.summary.state, 'completed', JSON.stringify(result.summary));
  assert.equal(result.summary.event.review, false);
  assert(readObserved);
  const message = result.events.findLast(({ event }) => event === 'message').text;
  const json = message.match(/```json\s*([\s\S]+?)\s*```/);
  assert(json, 'Assistant の変換案に JSON がありません');
  const proposal = JSON.parse(json[1]);
  assert.deepEqual(proposal, response);
  assert.equal(sha256(await readFile(xlsx)), form.document.sha256);
  await writeFile(output, JSON.stringify(proposal, null, 2) + '\n', { flag: 'wx' });
  console.log('PASS: native Assistant read labels on both worksheets, returned the replayed proposal, and preserved the original.');
} finally {
  await mcp.close();
  gui.kill();
  await exited;
  await new Promise((done) => {
    provider.close(done);
    provider.closeAllConnections();
  });
  await rm(folder, { recursive: true, force: true });
}
