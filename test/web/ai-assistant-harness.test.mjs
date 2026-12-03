// SPDX-License-Identifier: AGPL-3.0-only
import assert from 'node:assert/strict';
import test from 'node:test';
import { buildLiveSetupMessage } from '../../www/sorane-gemini-live.js';
import { HELP_FILES } from '../../worker/help-content.js';

test('Gemini Live default systemInstruction carries soraneDocs identity and Ichitaro guardrail', () => {
  const setup = buildLiveSetupMessage();
  const text = setup.setup.systemInstruction.parts[0].text;
  assert.match(text, /soraneDocs/);
  assert.match(text, /一太郎/);
  assert.match(text, /mynumber-law-2023-comparison\.jtd/);
  assert.match(text, /電子申請/);
  assert.match(text, /外部ソフトのインストール手順を案内せず/);
});

test('Synced worker HELP_FILES include electronic-filing and ai-assistant-and-mcp guides for ja and en', () => {
  for (const locale of ['ja', 'en']) {
    const paths = new Set(HELP_FILES[locale].map((f) => f.path));
    assert.ok(paths.has('help/electronic-filing.md'), `missing electronic-filing.md for ${locale}`);
    assert.ok(paths.has('help/ai-assistant-and-mcp.md'), `missing ai-assistant-and-mcp.md for ${locale}`);
    assert.ok(paths.has('help/office-and-lawtext.md'), `missing office-and-lawtext.md for ${locale}`);
  }
});
