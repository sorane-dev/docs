// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Offscreen semantic DOM & ARIA live bridge for the web canvas (`__soraneA11yUpdate`).
//!
//! Uses only direct DOM element construction (`createElement`, `textContent`,
//! `setAttribute`, `replaceChildren`) so all CSP / web-source security checks pass.

export type A11yNodeKind =
  | { type: 'heading'; level: number }
  | { type: 'paragraph' }
  | { type: 'table'; rows: number; cols: number }
  | { type: 'figure' }
  | { type: 'cell'; row: number; col: number }
  | { type: 'shape' }
  | { type: 'pdf_page'; number: number };

export interface A11yCanvasNode {
  key: string;
  kind: A11yNodeKind;
  label: string;
  value?: string | null;
  description?: string | null;
  selected?: boolean;
  active?: boolean;
  selection_utf8?: [number, number] | null;
}

export interface WorkspaceA11ySnapshot {
  format: string;
  container_role: string;
  title: string;
  live_announcement?: string | null;
  row_count?: number | null;
  col_count?: number | null;
  nodes: A11yCanvasNode[];
}

export interface A11yStyleLike {
  position: string;
  left: string;
  top: string;
  width: string;
  height: string;
  padding: string;
  margin: string;
  overflow: string;
  clipPath: string;
  whiteSpace: string;
  border: string;
  pointerEvents: string;
}

export interface A11yElementLike {
  id: string;
  textContent: string | null;
  style?: Partial<A11yStyleLike>;
  setAttribute(name: string, value: string): void;
  removeAttribute(name: string): void;
  getAttribute?(name: string): string | null;
  appendChild(child: any): unknown;
  replaceChildren(...children: any[]): void;
}

export interface A11yDocumentLike {
  body: A11yElementLike | null;
  getElementById(id: string): A11yElementLike | null;
  createElement(tagName: string): A11yElementLike;
  querySelector?(selectors: string): A11yElementLike | null;
}

export interface A11yHostGlobal {
  document?: A11yDocumentLike | null;
  __soraneA11yUpdate?: (payload: string) => boolean;
}

const ROOT_ID = 'sorane-a11y-root';
const CANVAS_ID = 'sorane-a11y-canvas';
const LIVE_ID = 'sorane-a11y-live';
const MAX_DOM_NODES = 256;

function trimNonEmpty(value: string | null | undefined): string | null {
  if (typeof value !== 'string') return null;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

function applySrOnlyStyle(el: A11yElementLike): void {
  if (!el.style) return;
  el.style.position = 'fixed';
  el.style.left = '-9999px';
  el.style.top = '0';
  el.style.width = '1px';
  el.style.height = '1px';
  el.style.padding = '0';
  el.style.margin = '-1px';
  el.style.overflow = 'hidden';
  el.style.clipPath = 'inset(50%)';
  el.style.whiteSpace = 'nowrap';
  el.style.border = '0';
  el.style.pointerEvents = 'none';
}

function mapContainerRole(containerRole: string): string {
  switch (containerRole) {
    case 'grid':
      return 'grid';
    case 'region':
      return 'region';
    default:
      return 'document';
  }
}

function isValidSnapshot(value: unknown): value is WorkspaceA11ySnapshot {
  if (!value || typeof value !== 'object') return false;
  const candidate = value as Record<string, unknown>;
  return (
    typeof candidate.format === 'string' &&
    typeof candidate.container_role === 'string' &&
    typeof candidate.title === 'string' &&
    Array.isArray(candidate.nodes)
  );
}

export class WebA11yDomController {
  private readonly doc: A11yDocumentLike | null;
  private rootEl: A11yElementLike | null = null;
  private canvasEl: A11yElementLike | null = null;
  private liveEl: A11yElementLike | null = null;
  private lastAnnouncement = '';
  private announcementUpdates = 0;

  constructor(doc: A11yDocumentLike | null = typeof document !== 'undefined' ? document : null) {
    this.doc = doc;
  }

  getAnnouncementCount(): number {
    return this.announcementUpdates;
  }

  getLastAnnouncement(): string {
    return this.lastAnnouncement;
  }

  private ensureMounted(): { canvas: A11yElementLike; live: A11yElementLike } | null {
    const doc = this.doc;
    if (!doc || !doc.body) return null;

    if (!this.rootEl) {
      const existingRoot = doc.getElementById(ROOT_ID);
      if (existingRoot) {
        this.rootEl = existingRoot;
      } else {
        const root = doc.createElement('div');
        root.id = ROOT_ID;
        applySrOnlyStyle(root);
        doc.body.appendChild(root);
        this.rootEl = root;
      }
    }

    if (!this.canvasEl) {
      const existingCanvas = doc.getElementById(CANVAS_ID);
      if (existingCanvas) {
        this.canvasEl = existingCanvas;
      } else {
        const canvas = doc.createElement('div');
        canvas.id = CANVAS_ID;
        canvas.setAttribute('tabindex', '-1');
        canvas.setAttribute('role', 'document');
        this.rootEl.appendChild(canvas);
        this.canvasEl = canvas;
      }
    }

    if (!this.liveEl) {
      const existingLive = doc.getElementById(LIVE_ID);
      if (existingLive) {
        this.liveEl = existingLive;
      } else {
        const live = doc.createElement('div');
        live.id = LIVE_ID;
        live.setAttribute('role', 'status');
        live.setAttribute('aria-live', 'polite');
        live.setAttribute('aria-atomic', 'true');
        this.rootEl.appendChild(live);
        this.liveEl = live;
      }
    }

    return { canvas: this.canvasEl, live: this.liveEl };
  }

  update(payload: string): boolean {
    let parsed: unknown;
    try {
      parsed = JSON.parse(payload);
    } catch {
      return false;
    }
    if (!isValidSnapshot(parsed)) {
      return false;
    }

    const mounted = this.ensureMounted();
    if (!mounted) {
      return false;
    }
    const { canvas, live } = mounted;
    const doc = this.doc!;

    const role = mapContainerRole(parsed.container_role);
    canvas.setAttribute('role', role);

    const title = trimNonEmpty(parsed.title) ?? 'soraneDocs canvas';
    canvas.setAttribute('aria-label', title);

    if (typeof parsed.row_count === 'number' && Number.isFinite(parsed.row_count)) {
      canvas.setAttribute('aria-rowcount', String(Math.max(0, Math.trunc(parsed.row_count))));
    } else {
      canvas.removeAttribute('aria-rowcount');
    }

    if (typeof parsed.col_count === 'number' && Number.isFinite(parsed.col_count)) {
      canvas.setAttribute('aria-colcount', String(Math.max(0, Math.trunc(parsed.col_count))));
    } else {
      canvas.removeAttribute('aria-colcount');
    }

    const gpuiCanvas = doc.querySelector?.('body > canvas') ?? null;
    if (gpuiCanvas) {
      gpuiCanvas.setAttribute('aria-owns', CANVAS_ID);
      gpuiCanvas.setAttribute('aria-label', title);
    }

    let activeDescendantId: string | null = null;
    const children: A11yElementLike[] = [];
    const limit = Math.min(parsed.nodes.length, MAX_DOM_NODES);

    for (let i = 0; i < limit; i++) {
      const node = parsed.nodes[i];
      if (!node || typeof node !== 'object' || !node.kind || typeof node.kind !== 'object') {
        continue;
      }
      const el = this.projectNode(doc, node, i);
      if (!el) continue;
      if (node.active) {
        activeDescendantId = el.id;
      }
      children.push(el);
    }

    canvas.replaceChildren(...children);
    if (activeDescendantId) {
      canvas.setAttribute('aria-activedescendant', activeDescendantId);
    } else {
      canvas.removeAttribute('aria-activedescendant');
    }

    const announcement = trimNonEmpty(parsed.live_announcement);
    if (announcement && announcement !== this.lastAnnouncement) {
      this.lastAnnouncement = announcement;
      this.announcementUpdates += 1;
      live.textContent = announcement;
    }

    return true;
  }

  private projectNode(
    doc: A11yDocumentLike,
    node: A11yCanvasNode,
    index: number,
  ): A11yElementLike | null {
    const id = `sorane-a11y-node-${index}`;
    const label = trimNonEmpty(node.label) ?? '';
    const value = trimNonEmpty(node.value);
    const desc = trimNonEmpty(node.description);
    const kind = node.kind;

    let el: A11yElementLike;
    switch (kind.type) {
      case 'heading': {
        const level = Math.min(6, Math.max(1, Number(kind.level) || 1));
        el = doc.createElement(`h${level}`);
        el.textContent = value ?? label;
        break;
      }
      case 'paragraph': {
        el = doc.createElement('p');
        el.textContent = value ?? label;
        break;
      }
      case 'table': {
        el = doc.createElement('div');
        el.setAttribute('role', 'table');
        if (label) el.setAttribute('aria-label', label);
        if (typeof kind.rows === 'number') el.setAttribute('aria-rowcount', String(kind.rows));
        if (typeof kind.cols === 'number') el.setAttribute('aria-colcount', String(kind.cols));
        el.textContent = desc && label ? `${label} (${desc})` : label || (desc ?? 'Table');
        break;
      }
      case 'figure': {
        el = doc.createElement('figure');
        el.setAttribute('role', 'img');
        if (label) el.setAttribute('aria-label', label);
        el.textContent = desc ?? label;
        break;
      }
      case 'cell': {
        el = doc.createElement('div');
        el.setAttribute('role', 'gridcell');
        el.setAttribute('aria-rowindex', String(kind.row));
        el.setAttribute('aria-colindex', String(kind.col));
        const parts = [label || `${kind.row}:${kind.col}`, value ?? 'empty'];
        if (desc) parts.push(desc);
        el.setAttribute('aria-label', parts.join(', '));
        el.setAttribute('aria-selected', node.selected ? 'true' : 'false');
        el.textContent = value ?? '';
        break;
      }
      case 'shape': {
        el = doc.createElement('div');
        el.setAttribute('role', 'group');
        if (label) el.setAttribute('aria-label', label);
        el.textContent = value ?? desc ?? label;
        break;
      }
      case 'pdf_page': {
        el = doc.createElement('section');
        el.setAttribute('role', 'region');
        if (label) el.setAttribute('aria-label', label);
        el.textContent = value ?? desc ?? label;
        break;
      }
      default:
        return null;
    }

    el.id = id;
    if (desc && kind.type !== 'cell') {
      el.setAttribute('aria-description', desc);
    }
    if (node.selected && kind.type !== 'cell') {
      el.setAttribute('aria-selected', 'true');
    }
    if (node.active) {
      el.setAttribute('aria-current', 'true');
    }
    return el;
  }
}

export function createA11yDomController(
  doc: A11yDocumentLike | null = typeof document !== 'undefined' ? document : null,
): WebA11yDomController {
  return new WebA11yDomController(doc);
}

export function installA11yDomBridge(
  host: A11yHostGlobal = globalThis as unknown as A11yHostGlobal,
): WebA11yDomController {
  const controller = createA11yDomController(host.document ?? null);
  host.__soraneA11yUpdate = (payload: string) => controller.update(payload);
  return controller;
}
