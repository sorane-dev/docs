// SPDX-License-Identifier: AGPL-3.0-only
import { readFileSync, existsSync } from 'node:fs';
import { runInNewContext } from 'node:vm';
import { test } from 'node:test';
import assert from 'node:assert/strict';

const home = readFileSync(new URL('../../www/index.html', import.meta.url), 'utf8');
const editor = readFileSync(new URL('../../www/editor.html', import.meta.url), 'utf8');
const appCss = readFileSync(new URL('../../www/app.css', import.meta.url), 'utf8');
const startScript = readFileSync(new URL('../../www/sorane-start.js', import.meta.url), 'utf8');

test('index.html boots the WASM app directly with start-view and GitHub repo integration', () => {
  assert.match(home, /<script src="\.\/boot\.js"><\/script>/);
  assert.match(home, /<script src="\.\/sorane-start\.js"><\/script>/);
  assert.match(home, /<script type="module" src="\.\/main\.js"><\/script>/);
  assert.match(home, /<script type="module" src="\.\/sorane-github-vault\.js"><\/script>/);
  assert.match(editor, /<script src="\.\/sorane-start\.js"><\/script>/);
});

test('index.html and editor.html disable pointer events on the hidden IME textarea', () => {
  assert.match(home, /<link rel="stylesheet" href="\.\/app\.css">/);
  assert.match(editor, /<link rel="stylesheet" href="\.\/app\.css">/);
  assert.match(appCss, /body\s*>\s*textarea\s*\{[^}]*pointer-events:\s*none/);
});

test('sorane-start.js configures the featured samples and all bundled files exist', () => {
  const win = {};
  runInNewContext(startScript, {
    window: win,
    location: { search: '' },
    URLSearchParams,
  });
  const startView = win.ibisOfficeOptions?.startView;
  assert.ok(startView, 'startView config should be installed');
  assert.equal(win.ibisOfficeOptions?.defaultOpen, '/samples/slide-auto-layout-walkthrough.md');
  assert.equal(startView.selectAction?.action, 'auth-hub');
  const sampleNames = [
    'slide-auto-layout-walkthrough.md',
    'tech-architecture-showcase.md',
    'dynamic-motion-showcase.md',
    'software-spec-showcase.md',
    'spot-roster-template.sheet.md',
    'markdown-to-docx-proposal.md',
    'markdown-to-pptx-deck.md',
    'mynumber-law.lawtext',
    'mynumber-law-2023-comparison.jtd',
    'ai-eval-results-sample.jsonl',
    'ibis-office-wasm.sbom.cdx.json',
    'mermaid-showcase.md',
    'standard-linkage.csv',
    'financial-report-sample.xbrl',
    'project-plan-sample.xml',
    'urban-comfort-analysis.xlsx',
    'anim_stress_test.pptx',
    'dads-ds-guideline-template.md',
    'standards-protocol-showcase.md',
    'soranemark-v05-showcase.md',
  ];
  assert.equal(startView.items.length, sampleNames.length);
  for (const name of sampleNames) {
    assert.ok(startView.items.some((item) => item.url === `/samples/${name}`), `missing sample ${name}`);
    assert.ok(existsSync(new URL(`../../www/samples/${name}`, import.meta.url)), `file missing: ${name}`);
  }
});

test('sorane-start.js stays out of the way in host mode', () => {
  const hostWin = {};
  runInNewContext(startScript, {
    window: hostWin,
    location: { search: '?host=1' },
    URLSearchParams,
  });
  assert.equal(hostWin.ibisOfficeOptions, undefined);
});

test('the document gallery links to bundled samples and the editor', () => {
  const gallery = readFileSync(new URL('../../www/gallery/index.html', import.meta.url), 'utf8');
  const origin = 'https://docs.sorane.dev';
  assert.match(gallery, /rel="canonical" href="https:\/\/docs\.sorane\.dev\/gallery\/"/);
  const cards = [...gallery.matchAll(/<article\b[^>]*id="([^"]+)"[^>]*>([\s\S]*?)<\/article>/g)];
  const ids = new Set();
  const paths = new Set();
  for (const [, id, body] of cards) {
    assert.ok(!ids.has(id), `duplicate gallery anchor ${id}`);
    ids.add(id);
    const open = body.match(/href="(\/editor\?open=[^"]+)"/)?.[1];
    const download = body.match(/href="(\/samples\/[^"]+)" download/)?.[1];
    assert.ok(open && download, `missing actions for ${id}`);
    assert.equal(new URL(open, origin).searchParams.get('open'), download);
    assert.ok(existsSync(new URL(`../../www${download}`, import.meta.url)), `missing sample ${download}`);
    paths.add(download);
  }

  const win = {};
  runInNewContext(startScript, { window: win, location: { search: '' }, URLSearchParams });
  const startView = win.ibisOfficeOptions.startView;
  assert.ok(startView.panel.links.some(({ url }) => url === '/gallery/'));
  for (const item of startView.items) {
    assert.ok(paths.has(item.url), `featured sample missing from the gallery: ${item.url}`);
  }
});
