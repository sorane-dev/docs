// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
import test from 'node:test';
import assert from 'node:assert/strict';
import {
  createA11yDomController,
  installA11yDomBridge,
  type A11yDocumentLike,
  type A11yElementLike,
  type A11yHostGlobal,
  type WorkspaceA11ySnapshot,
} from '../sorane-a11y-dom.js';

class FakeElement implements A11yElementLike {
  readonly tagName: string;
  id = '';
  textContent: string | null = null;
  readonly style: Record<string, string> = {};
  readonly attrs = new Map<string, string>();
  children: FakeElement[] = [];

  constructor(tagName: string) {
    this.tagName = tagName.toLowerCase();
  }

  setAttribute(name: string, value: string): void {
    this.attrs.set(name, value);
    if (name === 'id') {
      this.id = value;
    }
  }

  removeAttribute(name: string): void {
    this.attrs.delete(name);
  }

  getAttribute(name: string): string | null {
    return this.attrs.get(name) ?? null;
  }

  appendChild(child: FakeElement): FakeElement {
    this.children.push(child);
    return child;
  }

  replaceChildren(...children: FakeElement[]): void {
    this.children = [...children];
  }
}

class FakeDocument implements A11yDocumentLike {
  readonly body = new FakeElement('body');
  readonly gpuiCanvas = new FakeElement('canvas');

  constructor(includeCanvas = true) {
    if (includeCanvas) {
      this.body.appendChild(this.gpuiCanvas);
    }
  }

  private findById(root: FakeElement, id: string): FakeElement | null {
    if (root.id === id) return root;
    for (const child of root.children) {
      const hit = this.findById(child, id);
      if (hit) return hit;
    }
    return null;
  }

  getElementById(id: string): FakeElement | null {
    return this.findById(this.body, id);
  }

  createElement(tagName: string): FakeElement {
    return new FakeElement(tagName);
  }

  querySelector(selector: string): FakeElement | null {
    if (selector === 'body > canvas') {
      return this.body.children.find((c) => c.tagName === 'canvas') ?? null;
    }
    return null;
  }
}

test('ignores malformed JSON or non-snapshot payloads gracefully', () => {
  const doc = new FakeDocument();
  const controller = createA11yDomController(doc);
  assert.equal(controller.update('{not valid json'), false);
  assert.equal(controller.update('null'), false);
  assert.equal(controller.update(JSON.stringify({ wrong: true })), false);
  assert.equal(doc.getElementById('sorane-a11y-root'), null);
});

test('projects DOCX headings, paragraphs, tables, and figures cleanly', () => {
  const doc = new FakeDocument();
  const host: A11yHostGlobal = { document: doc };
  const controller = installA11yDomBridge(host);

  const snapshot: WorkspaceA11ySnapshot = {
    format: 'docx',
    container_role: 'document',
    title: 'DS-671-2 アクセシビリティ指針',
    live_announcement: '見出し 1: 概要',
    nodes: [
      {
        key: 'docx:para:1',
        kind: { type: 'heading', level: 1 },
        label: '見出し 1',
        value: '概要',
        active: true,
      },
      {
        key: 'docx:para:2',
        kind: { type: 'paragraph' },
        label: '段落',
        value: 'コントラスト比は 4.5:1 以上を確保する。',
      },
      {
        key: 'docx:table:3',
        kind: { type: 'table', rows: 2, cols: 3 },
        label: 'チェック表',
        description: '2行3列',
      },
      {
        key: 'docx:fig:4',
        kind: { type: 'figure' },
        label: '構成図',
        description: 'アクセシビリティ構成図',
      },
    ],
  };

  assert.equal(host.__soraneA11yUpdate?.(JSON.stringify(snapshot)), true);

  const canvas = doc.getElementById('sorane-a11y-canvas')!;
  assert.ok(canvas);
  assert.equal(canvas.getAttribute('role'), 'document');
  assert.equal(canvas.getAttribute('aria-label'), 'DS-671-2 アクセシビリティ指針');
  assert.equal(canvas.getAttribute('aria-activedescendant'), 'sorane-a11y-node-0');
  assert.equal(doc.gpuiCanvas.getAttribute('aria-owns'), 'sorane-a11y-canvas');
  assert.equal(canvas.children.length, 4);
  assert.equal(canvas.children[0].tagName, 'h1');
  assert.equal(canvas.children[0].textContent, '概要');
  assert.equal(canvas.children[1].tagName, 'p');
  assert.equal(canvas.children[2].getAttribute('role'), 'table');
  assert.equal(canvas.children[2].getAttribute('aria-rowcount'), '2');
  assert.equal(canvas.children[2].getAttribute('aria-colcount'), '3');
  assert.equal(canvas.children[3].tagName, 'figure');
  assert.equal(canvas.children[3].getAttribute('role'), 'img');

  const live = doc.getElementById('sorane-a11y-live')!;
  assert.ok(live);
  assert.equal(live.getAttribute('aria-live'), 'polite');
  assert.equal(live.textContent, '見出し 1: 概要');
  assert.equal(controller.getAnnouncementCount(), 1);
});

test('projects XLSX grid dimensions, header context cells, and deduplicates polite live updates', () => {
  const doc = new FakeDocument();
  const controller = createA11yDomController(doc);

  const xlsxSnapshot: WorkspaceA11ySnapshot = {
    format: 'xlsx',
    container_role: 'grid',
    title: 'Sheet1',
    row_count: 10,
    col_count: 4,
    live_announcement: 'Sheet1 B2, 項目名, 42',
    nodes: [
      {
        key: 'xlsx:cell:0:1',
        kind: { type: 'cell', row: 1, col: 2 },
        label: 'B1',
        value: '項目名',
        selected: false,
        active: false,
      },
      {
        key: 'xlsx:cell:1:1',
        kind: { type: 'cell', row: 2, col: 2 },
        label: 'B2',
        value: '42',
        description: 'col 項目名, formula =SUM(B3:B5)',
        selected: true,
        active: true,
      },
    ],
  };

  assert.equal(controller.update(JSON.stringify(xlsxSnapshot)), true);
  const canvas = doc.getElementById('sorane-a11y-canvas')!;
  assert.equal(canvas.getAttribute('role'), 'grid');
  assert.equal(canvas.getAttribute('aria-rowcount'), '10');
  assert.equal(canvas.getAttribute('aria-colcount'), '4');
  assert.equal(canvas.getAttribute('aria-activedescendant'), 'sorane-a11y-node-1');
  assert.equal(canvas.children[1].getAttribute('role'), 'gridcell');
  assert.equal(canvas.children[1].getAttribute('aria-rowindex'), '2');
  assert.equal(canvas.children[1].getAttribute('aria-colindex'), '2');
  assert.equal(canvas.children[1].getAttribute('aria-selected'), 'true');
  assert.equal(controller.getAnnouncementCount(), 1);

  // Sending identical announcement again must not trigger duplicate live announcements.
  assert.equal(controller.update(JSON.stringify(xlsxSnapshot)), true);
  assert.equal(controller.getAnnouncementCount(), 1);

  // Changing announcement updates the polite live region once more.
  const nextSnapshot = { ...xlsxSnapshot, live_announcement: 'Sheet1 B3, 84' };
  assert.equal(controller.update(JSON.stringify(nextSnapshot)), true);
  assert.equal(controller.getAnnouncementCount(), 2);
  assert.equal(doc.getElementById('sorane-a11y-live')!.textContent, 'Sheet1 B3, 84');
});

test('projects PPTX shapes and PDF pages with region roles', () => {
  const doc = new FakeDocument(false);
  const controller = createA11yDomController(doc);

  const mixedSnapshot: WorkspaceA11ySnapshot = {
    format: 'pdf',
    container_role: 'region',
    title: 'slide-and-pdf',
    live_announcement: 'ページ 1',
    nodes: [
      {
        key: 'pptx:shape:1',
        kind: { type: 'shape' },
        label: 'タイトル',
        value: '導入効果',
        selected: true,
      },
      {
        key: 'pdf:page:1',
        kind: { type: 'pdf_page', number: 1 },
        label: 'ページ 1 / 5',
        value: '本文テキスト',
        active: true,
      },
    ],
  };

  assert.equal(controller.update(JSON.stringify(mixedSnapshot)), true);
  const canvas = doc.getElementById('sorane-a11y-canvas')!;
  assert.equal(canvas.getAttribute('role'), 'region');
  assert.equal(canvas.getAttribute('aria-rowcount'), null);
  assert.equal(canvas.getAttribute('aria-colcount'), null);
  assert.equal(canvas.children[0].getAttribute('role'), 'group');
  assert.equal(canvas.children[0].getAttribute('aria-selected'), 'true');
  assert.equal(canvas.children[1].tagName, 'section');
  assert.equal(canvas.children[1].getAttribute('role'), 'region');
  assert.equal(canvas.getAttribute('aria-activedescendant'), 'sorane-a11y-node-1');
});
