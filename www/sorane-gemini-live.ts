// SPDX-License-Identifier: AGPL-3.0-only
// Gemini Live API (BidiGenerateContent) WebSocket client + audio I/O + document tool prototype.

export const DEFAULT_GEMINI_LIVE_MODEL = 'gemini-2.5-flash-native-audio-preview-12-2025';

export interface LiveModelOption {
  key: string;
  label?: string;
}

export interface LiveModelCatalog {
  live_models?: LiveModelOption[];
  default_live_model?: string;
}

export interface LiveOpenedFile {
  id: string;
  name: string;
}

export interface LiveEditRecord {
  before: string;
  after: string;
  summary: string;
  undoDepth: number;
}

export interface LiveToolCall {
  id?: string;
  name?: string;
  args?: Record<string, unknown>;
}

export interface LiveToolResult {
  ok?: boolean;
  error?: string;
  message?: string;
  [key: string]: unknown;
}

export interface LiveEditApprovalProposal {
  tool: string;
  summary: string;
  before: string;
  after: string;
}

export interface LiveDocumentControllerOptions {
  getOpenedFile?: () => LiveOpenedFile | null;
  readFileText: (fileId: string) => Promise<string>;
  saveFileText: (params: { id?: string; name?: string; content: string }) => Promise<unknown>;
  onHydrate?: (name: string, content: string) => void;
  onEditRecorded?: (record: LiveEditRecord) => void;
  requireApproval?: boolean;
  confirmEdit?: (proposal: LiveEditApprovalProposal) => Promise<boolean> | boolean;
}

export function inspectAiOutboundContent(text: string): { allowed: boolean; reasons: string[] } {
  const reasons: string[] = [];
  if (
    /classification\s*:\s*["']?restricted\b/i.test(text)
    || /tlp\s*:\s*["']?(?:tlp:)?red\b/i.test(text)
    || /\bTLP:RED\b/i.test(text)
    || /\bTLP:AMBER\+STRICT\b/i.test(text)
  ) {
    reasons.push('restricted_classification');
  }
  if (/:::internal-only/i.test(text)) {
    reasons.push('internal_only_block');
  }
  if (/-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----/.test(text)) {
    reasons.push('private_key');
  }
  if (
    /\b(?:ghp|gho|github_pat)_[A-Za-z0-9_]{12,}\b/.test(text)
    || /\bsk-[A-Za-z0-9_-]{20,}\b/.test(text)
    || /\bAKIA[0-9A-Z]{16}\b/.test(text)
    || /\bAIza[0-9A-Za-z_-]{35}\b/.test(text)
  ) {
    reasons.push('secret_token');
  }
  if (
    /\b\d{4}-\d{4}-\d{4}\b/.test(text)
    || /(?:個人番号|マイナンバー)[^\d]{0,12}\d{12}/.test(text)
  ) {
    reasons.push('personal_number');
  }
  return { allowed: reasons.length === 0, reasons };
}

export interface OpenGeminiLiveModalOptions extends Omit<LiveDocumentControllerOptions, 'onEditRecorded'> {
  getLiveModels?: () => Promise<LiveModelCatalog>;
}

declare global {
  interface Window {
    ibisOfficeLiveToolCall?: (name: string, args: Record<string, unknown>) => Promise<unknown>;
    webkitAudioContext?: typeof AudioContext;
  }
}

export function selectPreferredLiveModel(liveModels?: LiveModelOption[] | null, defaultLiveModel?: string): string {
  const list = Array.isArray(liveModels) ? liveModels.filter((m): m is LiveModelOption => Boolean(m && typeof m.key === 'string' && m.key)) : [];
  if (typeof defaultLiveModel === 'string' && list.some((m) => m.key === defaultLiveModel)) {
    return defaultLiveModel;
  }
  return (
    list.find((m) => m.key === 'gemini-3.8-live')?.key
    ?? list.find((m) => m.key.includes('live') && !m.key.includes('extended-thinking'))?.key
    ?? list.find((m) => m.key.includes('native-audio'))?.key
    ?? list[0]?.key
    ?? DEFAULT_GEMINI_LIVE_MODEL
  );
}

export function bytesToBase64(bytes: Uint8Array): string {
  let binary = '';
  const chunkSize = 0x8000;
  for (let i = 0; i < bytes.length; i += chunkSize) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunkSize));
  }
  return btoa(binary);
}

export function base64ToBytes(base64: string): Uint8Array {
  const binary = atob(base64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}

export function downsampleFloat32ToPcm16Base64(float32: Float32Array, inputSampleRate: number, targetSampleRate = 16000): string {
  const ratio = inputSampleRate / targetSampleRate;
  const outLength = Math.max(1, Math.floor(float32.length / ratio));
  const pcm16 = new Int16Array(outLength);
  for (let i = 0; i < outLength; i++) {
    const start = Math.floor(i * ratio);
    const end = Math.min(float32.length, Math.floor((i + 1) * ratio));
    let sum = 0;
    let count = 0;
    for (let j = start; j < end; j++) {
      sum += float32[j];
      count++;
    }
    const sample = count > 0 ? sum / count : float32[start] || 0;
    const clamped = Math.max(-1, Math.min(1, sample));
    pcm16[i] = clamped < 0 ? clamped * 0x8000 : clamped * 0x7fff;
  }
  return bytesToBase64(new Uint8Array(pcm16.buffer));
}

export function pcm16Base64ToFloat32(base64: string): Float32Array {
  const bytes = base64ToBytes(base64);
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const samples = Math.floor(bytes.byteLength / 2);
  const float32 = new Float32Array(samples);
  for (let i = 0; i < samples; i++) {
    float32[i] = view.getInt16(i * 2, true) / 32768;
  }
  return float32;
}

export function getLiveDocumentToolDeclarations() {
  return [
    {
      name: 'read_active_document',
      description: 'Read the currently open soraneDocs Markdown document with line numbers and metadata.',
      behavior: 'NON_BLOCKING',
      parameters: {
        type: 'object',
        properties: {
          start_line: {
            type: 'integer',
            description: 'Optional 1-based start line (defaults to 1).',
          },
          line_count: {
            type: 'integer',
            description: 'Optional maximum number of lines to return (defaults to 200).',
          },
        },
      },
    },
    {
      name: 'replace_document_text',
      description: 'Replace a unique literal fragment in the active document and apply it immediately. If the document is empty, pass empty expected to set initial text.',
      behavior: 'NON_BLOCKING',
      parameters: {
        type: 'object',
        required: ['expected', 'replacement'],
        properties: {
          expected: {
            type: 'string',
            description: 'Exact existing text fragment to replace (empty string only when initializing an empty document).',
          },
          replacement: {
            type: 'string',
            description: 'New text to insert in place of expected.',
          },
        },
      },
    },
    {
      name: 'append_document_text',
      description: 'Append text (such as a new section, paragraph, or bullet list) to the end of the active document.',
      behavior: 'NON_BLOCKING',
      parameters: {
        type: 'object',
        required: ['text'],
        properties: {
          text: {
            type: 'string',
            description: 'Markdown text to append at the end of the document.',
          },
        },
      },
    },
    {
      name: 'undo_last_document_edit',
      description: 'Revert the most recent edit made during this voice session.',
      behavior: 'NON_BLOCKING',
      parameters: {
        type: 'object',
        properties: {},
      },
    },
  ];
}

export function buildLiveSetupMessage({
  model = DEFAULT_GEMINI_LIVE_MODEL,
  systemInstruction,
  tools = getLiveDocumentToolDeclarations(),
}: {
  model?: string;
  systemInstruction?: string;
  tools?: ReturnType<typeof getLiveDocumentToolDeclarations>;
} = {}) {
  const normalizedModel = model.startsWith('models/') ? model : `models/${model}`;
  return {
    setup: {
      model: normalizedModel,
      generationConfig: {
        responseModalities: ['AUDIO'],
      },
      inputAudioTranscription: {},
      outputAudioTranscription: {},
      contextWindowCompression: {
        slidingWindow: {},
      },
      systemInstruction: {
        parts: [
          {
            text: systemInstruction || [
              'あなたは soraneDocs（Powered by ibisOffice）の音声ドキュメント編集アシスタントです。',
              'soraneDocs は Word・Excel・PowerPoint・一太郎（.jtd）・PDF・法令（Lawtext / e-Gov XML）・Markdown・電子申請（Form Assist / Binding IR / 建築確認 / Delivery / VC）を端末内で扱えるアプリです。',
              '一太郎や Office 文書の閲覧・サンプル・変換に関する相談には、外部ソフトのインストール手順を案内せず、まず soraneDocs の機能・スタート画面のサンプル（一太郎サンプル mynumber-law-2023-comparison.jtd 等）・操作で解決してください。',
              'ユーザーと日本語で自然に掛け合いながら、手元の Markdown 文書を一緒にブラッシュアップしていきます。',
              '・部分修正や書き換えには replace_document_text を使ってください。',
              '・末尾への追記には append_document_text を使ってください。',
              '・直前の修正を取り消したいと言われたら undo_last_document_edit を使ってください。',
              '・まず内容を確認したいときや位置が曖昧なときは read_active_document で確認してください。',
              'ツール実行後は、どこをどう変えたかを簡潔に声で伝えてください。',
            ].join('\n'),
          },
        ],
      },
      tools: [{ functionDeclarations: tools }],
    },
  };
}

export function buildLiveAudioChunkMessage(pcm16Base64: string, sampleRate = 16000) {
  return {
    realtimeInput: {
      mediaChunks: [
        {
          mimeType: `audio/pcm;rate=${sampleRate}`,
          data: pcm16Base64,
        },
      ],
    },
  };
}

export function buildLiveTextTurnMessage(text: string, turnComplete = true) {
  return {
    clientContent: {
      turns: [{ role: 'user', parts: [{ text }] }],
      turnComplete,
    },
  };
}

export function buildLiveToolResponseMessage(functionResponses: Array<{ id?: string; name?: string; response: LiveToolResult }>) {
  return {
    toolResponse: {
      functionResponses,
    },
  };
}

function formatNumberedLines(content: string, startLine = 1, lineCount = 200) {
  const lines = content.split('\n');
  const start = Math.max(1, Math.floor(startLine));
  const count = Math.max(1, Math.min(400, Math.floor(lineCount)));
  const slice = lines.slice(start - 1, start - 1 + count);
  const numbered = slice.map((line, idx) => `${start + idx}: ${line}`).join('\n');
  return {
    total_lines: lines.length,
    start_line: start,
    returned_lines: slice.length,
    numbered_content: numbered,
  };
}

function findUniqueMatch(content: string, expected: string): { error: 'expected_not_unique' | 'expected_not_found' } | { error?: undefined; index: number; length: number } {
  const firstIdx = content.indexOf(expected);
  if (firstIdx !== -1) {
    if (content.indexOf(expected, firstIdx + 1) !== -1) {
      return { error: 'expected_not_unique' };
    }
    return { index: firstIdx, length: expected.length };
  }
  const normalizedExpected = expected.replace(/\r\n/g, '\n');
  if (normalizedExpected !== expected) {
    const normIdx = content.indexOf(normalizedExpected);
    if (normIdx !== -1) {
      if (content.indexOf(normalizedExpected, normIdx + 1) !== -1) {
        return { error: 'expected_not_unique' };
      }
      return { index: normIdx, length: normalizedExpected.length };
    }
  }
  return { error: 'expected_not_found' };
}

function findUniqueTrailingAnchor(text: string): string {
  if (!text) return '';
  for (let len = Math.min(text.length, 64); len <= text.length; len = Math.min(text.length, len * 2)) {
    const suffix = text.slice(text.length - len);
    const first = text.indexOf(suffix);
    if (first === text.length - len) {
      return suffix;
    }
    if (len === text.length) break;
  }
  return text;
}

export function createLiveDocumentController({
  getOpenedFile,
  readFileText,
  saveFileText,
  onHydrate,
  onEditRecorded,
  requireApproval = false,
  confirmEdit,
}: LiveDocumentControllerOptions) {
  let cachedFileId = '';
  let cachedText: string | null = null;
  const undoStack: Array<{ before: string; after: string; summary: string }> = [];

  const recordEdit = (before: string, after: string, summary: string) => {
    undoStack.push({ before, after, summary });
    if (undoStack.length > 20) undoStack.shift();
    onEditRecorded?.({ before, after, summary, undoDepth: undoStack.length });
  };

  const readWasmOrDrive = async () => {
    if (typeof window !== 'undefined' && typeof window.ibisOfficeLiveToolCall === 'function') {
      try {
        const delegated = (await window.ibisOfficeLiveToolCall('read_active_document', {})) as LiveToolResult | null | undefined;
        if (delegated && typeof delegated === 'object' && delegated.ok && typeof delegated.content === 'string') {
          return { source: 'wasm_editor', name: getOpenedFile?.()?.name || 'Active Document', content: delegated.content };
        }
      } catch {
        // Fall through to Drive fallback
      }
    }
    const active = getOpenedFile?.();
    if (!active?.id) return null;
    if (cachedFileId !== active.id) {
      cachedFileId = active.id;
      cachedText = null;
    }
    if (cachedText === null) {
      cachedText = await readFileText(active.id);
    }
    return { source: 'google_drive', fileId: active.id, name: active.name, content: cachedText };
  };

  const applyReplace = async (
    tool: string,
    expected: string,
    replacement: string,
    beforeContent: string,
    summary: string,
  ): Promise<LiveToolResult> => {
    const previewAfter = expected === ''
      ? replacement
      : (() => {
          const match = findUniqueMatch(beforeContent, expected);
          if ('error' in match) return replacement;
          return beforeContent.slice(0, match.index) + replacement + beforeContent.slice(match.index + match.length);
        })();
    if (requireApproval) {
      const approved = confirmEdit
        ? await confirmEdit({ tool, summary, before: beforeContent, after: previewAfter })
        : false;
      if (!approved) {
        return { error: 'user_rejected_edit', message: 'ユーザーが AI による文書変更を承認しませんでした。' };
      }
    }

    if (typeof window !== 'undefined' && typeof window.ibisOfficeLiveToolCall === 'function') {
      try {
        const delegated = (await window.ibisOfficeLiveToolCall('replace_document_text', { expected, replacement })) as LiveToolResult | null | undefined;
        if (delegated !== undefined && delegated !== null) {
          if (delegated.ok) {
            const afterContent = expected === ''
              ? replacement
              : beforeContent.replace(expected, replacement);
            recordEdit(beforeContent, afterContent, summary);
          }
          return delegated;
        }
      } catch (err) {
        return { error: err instanceof Error ? err.message : String(err) };
      }
    }

    const active = getOpenedFile?.();
    if (!active?.id) {
      return { error: 'no_active_google_drive_document', message: '文書がまだ開かれていません。先に文書を開くか作成してください。' };
    }

    let updated;
    if (expected === '') {
      if (beforeContent.trim().length > 0) {
        return { error: 'expected_required', message: '文書が空ではないため、置換対象の expected を指定してください。' };
      }
      updated = replacement;
    } else {
      const match = findUniqueMatch(beforeContent, expected);
      if ('error' in match && match.error === 'expected_not_found') {
        return { error: 'expected_not_found', message: '指定された expected が文書内に見つかりません。read_active_document で最新内容を確認してください。' };
      }
      if ('error' in match && match.error === 'expected_not_unique') {
        return { error: 'expected_not_unique', message: 'expected が複数箇所に一致しました。前後の文脈をもう少し長く指定してください。' };
      }
      if ('error' in match) {
        return { error: match.error };
      }
      updated = beforeContent.slice(0, match.index) + replacement + beforeContent.slice(match.index + match.length);
    }

    await saveFileText({ id: active.id, name: active.name, content: updated });
    cachedText = updated;
    onHydrate?.(active.name, updated);
    recordEdit(beforeContent, updated, summary);
    return {
      ok: true,
      file_id: active.id,
      name: active.name,
      length: updated.length,
    };
  };

  return {
    canUndo() {
      return undoStack.length > 0;
    },
    async undoLastEdit() {
      const last = undoStack.pop();
      if (!last) {
        return { error: 'nothing_to_undo', message: '元に戻せる編集履歴がありません。' };
      }
      const doc = await readWasmOrDrive();
      if (!doc) {
        return { error: 'no_active_document', message: '開いている文書がありません。' };
      }
      if (typeof window !== 'undefined' && typeof window.ibisOfficeLiveToolCall === 'function') {
        const anchor = findUniqueTrailingAnchor(doc.content);
        if (doc.content.length <= 32_768) {
          const delegated = (await window.ibisOfficeLiveToolCall('replace_document_text', {
            expected: doc.content,
            replacement: last.before,
          })) as LiveToolResult | null | undefined;
          if (delegated && delegated.ok) {
            onEditRecorded?.({ before: doc.content, after: last.before, summary: '元に戻しました', undoDepth: undoStack.length });
            return { ok: true, reverted: last.summary, undoDepth: undoStack.length };
          }
        } else if (anchor && doc.content === last.after) {
          // If content matches exact post-edit state and is large, fall through or report
        }
      }
      const active = getOpenedFile?.();
      if (active?.id) {
        await saveFileText({ id: active.id, name: active.name, content: last.before });
        cachedText = last.before;
        onHydrate?.(active.name, last.before);
        onEditRecorded?.({ before: doc.content, after: last.before, summary: '元に戻しました', undoDepth: undoStack.length });
        return { ok: true, reverted: last.summary, undoDepth: undoStack.length };
      }
      return { error: 'undo_failed', message: '元に戻す処理を実行できませんでした。' };
    },
    async readInitialContext() {
      const doc = await readWasmOrDrive();
      if (!doc) return null;
      return {
        name: doc.name,
        source: doc.source,
        length: doc.content.length,
        preview: doc.content.slice(0, 4000),
        truncated: doc.content.length > 4000,
      };
    },
    async executeToolCall(call: LiveToolCall): Promise<LiveToolResult> {
      const name = call?.name || '';
      const args = (call?.args && typeof call.args === 'object') ? call.args : {};

      if (name === 'undo_last_document_edit') {
        return this.undoLastEdit();
      }

      const doc = await readWasmOrDrive();
      if (!doc) {
        return { error: 'no_active_google_drive_document', message: '文書がまだ開かれていません。先に文書を開くか作成してください。' };
      }

      if (name === 'read_active_document') {
        const check = inspectAiOutboundContent(doc.content);
        if (!check.allowed) {
          return {
            error: 'sensitive_content_blocked',
            reasons: check.reasons,
            message: '機密区分 RESTRICTED・内部限定・秘密鍵または個人番号が検出されたため、外部 AI への送信を遮断しました。',
          };
        }
        const startLine = typeof args.start_line === 'number' ? args.start_line : 1;
        const lineCount = typeof args.line_count === 'number' ? args.line_count : 200;
        const formatted = formatNumberedLines(doc.content, startLine, lineCount);
        return {
          ok: true,
          name: doc.name,
          source: doc.source,
          content: doc.content,
          ...formatted,
        };
      }

      if (name === 'replace_document_text') {
        const expected = typeof args.expected === 'string' ? args.expected : '';
        const replacement = typeof args.replacement === 'string' ? args.replacement : '';
        const summary = expected
          ? `置換 (${expected.slice(0, 24).replace(/\n/g, ' ')} → ${replacement.slice(0, 24).replace(/\n/g, ' ')})`
          : `初期テキスト設定 (${replacement.length}文字)`;
        return applyReplace(name, expected, replacement, doc.content, summary);
      }

      if (name === 'append_document_text') {
        const text = typeof args.text === 'string' ? args.text : '';
        if (!text) {
          return { error: 'empty_append_text', message: '追記する text を指定してください。' };
        }
        const sep = doc.content.length === 0 || doc.content.endsWith('\n') ? '' : '\n';
        const anchor = findUniqueTrailingAnchor(doc.content);
        const replacement = anchor ? `${anchor}${sep}${text}` : text;
        const summary = `末尾追記 (${text.slice(0, 28).replace(/\n/g, ' ')})`;
        return applyReplace(name, anchor, replacement, doc.content, summary);
      }

      return { error: 'unknown_tool', message: `未対応のツールです: ${name}` };
    },
  };
}

let closeLivePanel: (() => void) | undefined;

export function openGeminiLiveModal({
  getOpenedFile,
  getLiveModels,
  readFileText,
  saveFileText,
  onHydrate,
}: OpenGeminiLiveModalOptions): void {
  closeLivePanel?.();

  // Floating bottom-right panel so the user can watch the editor update live while talking.
  const panel = document.createElement('div');
  panel.id = 'sorane-gemini-live-panel';
  panel.setAttribute('role', 'dialog');
  panel.setAttribute('aria-label', 'Gemini Live 音声アシスタント');
  panel.style.cssText = 'position:fixed;left:12px;right:12px;bottom:12px;z-index:2100;width:auto;max-width:440px;margin-left:auto;max-height:min(75dvh,620px);background:#fff;border:1px solid #cbd5e1;border-radius:14px;box-shadow:0 20px 50px rgba(15,23,42,.24);padding:14px 16px;display:flex;flex-direction:column;gap:10px;font:13px/1.5 system-ui,-apple-system,sans-serif;color:#0f172a';

  const header = document.createElement('div');
  header.style.cssText = 'display:flex;align-items:center;justify-content:space-between;gap:8px';
  const title = document.createElement('h2');
  title.textContent = 'Gemini Live 音声編集';
  title.style.cssText = 'margin:0;font-size:15px;font-weight:700';
  const closeBtn = document.createElement('button');
  closeBtn.type = 'button';
  closeBtn.textContent = '✕';
  closeBtn.setAttribute('aria-label', '閉じる');
  closeBtn.style.cssText = 'border:0;background:transparent;font-size:16px;cursor:pointer;color:#64748b;padding:2px 6px';
  header.append(title, closeBtn);
  panel.append(header);

  const activeFile = getOpenedFile?.();
  const docStatus = document.createElement('div');
  docStatus.style.cssText = 'font-size:12px;color:#334155;background:#f8fafc;border:1px solid #e2e8f0;border-radius:8px;padding:6px 10px';
  docStatus.textContent = activeFile?.id
    ? `対象文書: ${activeFile.name}`
    : 'エディターで開いている Markdown 文書、または Google Drive 文書を口頭で編集できます';
  panel.append(docStatus);

  const controls = document.createElement('div');
  controls.style.cssText = 'display:flex;flex-wrap:wrap;gap:6px;align-items:center';
  const CUSTOM_MODEL_VALUE = '__custom__';
  const modelSelect = document.createElement('select');
  modelSelect.setAttribute('aria-label', 'Live モデル名');
  modelSelect.style.cssText = 'flex:1;min-width:170px;padding:6px 8px;border:1px solid #cbd5e1;border-radius:8px;font:11px monospace;background:#fff';
  const modelInput = document.createElement('input');
  modelInput.type = 'text';
  modelInput.value = DEFAULT_GEMINI_LIVE_MODEL;
  modelInput.placeholder = 'カスタムモデル名を入力';
  modelInput.setAttribute('aria-label', 'カスタム Live モデル名');
  modelInput.style.cssText = 'display:none;width:100%;padding:6px 8px;border:1px solid #cbd5e1;border-radius:8px;font:11px monospace';

  const setModelOptions = (models: LiveModelOption[], preferredKey?: string) => {
    modelSelect.textContent = '';
    const list = Array.isArray(models) && models.length > 0
      ? models
      : [{ key: DEFAULT_GEMINI_LIVE_MODEL, label: DEFAULT_GEMINI_LIVE_MODEL }];
    for (const item of list) {
      if (!item?.key) continue;
      const opt = document.createElement('option');
      opt.value = item.key;
      opt.textContent = item.label && item.label !== item.key ? `${item.label} (${item.key})` : item.key;
      modelSelect.append(opt);
    }
    const customOpt = document.createElement('option');
    customOpt.value = CUSTOM_MODEL_VALUE;
    customOpt.textContent = 'カスタム入力…';
    modelSelect.append(customOpt);
    const chosen = selectPreferredLiveModel(list, preferredKey);
    modelSelect.value = chosen;
    modelInput.style.display = 'none';
  };
  setModelOptions([{ key: DEFAULT_GEMINI_LIVE_MODEL, label: '既定モデル（読込中…）' }], DEFAULT_GEMINI_LIVE_MODEL);
  modelSelect.onchange = () => {
    modelInput.style.display = modelSelect.value === CUSTOM_MODEL_VALUE ? 'block' : 'none';
  };
  const getSelectedModel = () => (
    modelSelect.value === CUSTOM_MODEL_VALUE
      ? (modelInput.value.trim() || DEFAULT_GEMINI_LIVE_MODEL)
      : (modelSelect.value || DEFAULT_GEMINI_LIVE_MODEL)
  );

  const connectBtn = document.createElement('button');
  connectBtn.type = 'button';
  connectBtn.textContent = '会話開始';
  connectBtn.disabled = true;
  connectBtn.style.cssText = 'border:0;background:#1a73e8;color:#fff;border-radius:8px;padding:6px 12px;cursor:pointer;font:inherit;font-weight:600';

  const shareDocBtn = document.createElement('button');
  shareDocBtn.type = 'button';
  shareDocBtn.textContent = '現在の文書を共有';
  shareDocBtn.disabled = true;
  shareDocBtn.style.cssText = 'border:1px solid #cbd5e1;background:#fff;color:#334155;border-radius:8px;padding:6px 10px;cursor:pointer;font:inherit';

  const muteBtn = document.createElement('button');
  muteBtn.type = 'button';
  muteBtn.textContent = 'ミュート';
  muteBtn.disabled = true;
  muteBtn.style.cssText = 'border:1px solid #cbd5e1;background:#fff;color:#334155;border-radius:8px;padding:6px 10px;cursor:pointer;font:inherit';

  const stopBtn = document.createElement('button');
  stopBtn.type = 'button';
  stopBtn.textContent = '切断';
  stopBtn.disabled = true;
  stopBtn.style.cssText = 'border:1px solid #fecaca;background:#fff5f5;color:#b91c1c;border-radius:8px;padding:6px 10px;cursor:pointer;font:inherit';

  controls.append(modelSelect, connectBtn, shareDocBtn, muteBtn, stopBtn, modelInput);
  panel.append(controls);

  const zdrConsentLabel = document.createElement('label');
  zdrConsentLabel.style.cssText = 'display:flex;align-items:flex-start;gap:6px;font-size:11px;color:#334155;background:#fffbeb;border:1px solid #fde68a;border-radius:8px;padding:6px 8px;cursor:pointer';
  const zdrConsentCheck = document.createElement('input');
  zdrConsentCheck.type = 'checkbox';
  zdrConsentCheck.dataset.zdrConsent = '';
  zdrConsentCheck.checked = false;
  const zdrConsentText = document.createElement('span');
  zdrConsentText.textContent = '機密区分 RESTRICTED・個人情報を含まず、外部 AI（Google Gemini API）送信条件・学習不使用ポリシーを確認しました';
  zdrConsentLabel.append(zdrConsentCheck, zdrConsentText);
  panel.append(zdrConsentLabel);
  zdrConsentCheck.onchange = () => {
    const connected = Boolean(ws && ws.readyState === WebSocket.OPEN);
    connectBtn.disabled = !zdrConsentCheck.checked || connected;
    shareDocBtn.disabled = !zdrConsentCheck.checked || !connected;
  };

  const meterRow = document.createElement('div');
  meterRow.style.cssText = 'display:flex;align-items:center;gap:8px;font-size:11px;color:#64748b';
  const statusLine = document.createElement('span');
  statusLine.textContent = '状態: 未接続';
  statusLine.style.cssText = 'flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap';
  const levelTrack = document.createElement('div');
  levelTrack.style.cssText = 'width:72px;height:6px;background:#e2e8f0;border-radius:999px;overflow:hidden';
  const levelBar = document.createElement('div');
  levelBar.style.cssText = 'width:0%;height:100%;background:#22c55e;transition:width 80ms linear';
  levelTrack.append(levelBar);

  const undoBtn = document.createElement('button');
  undoBtn.type = 'button';
  undoBtn.textContent = '元に戻す';
  undoBtn.disabled = true;
  undoBtn.style.cssText = 'border:1px solid #cbd5e1;background:#fff;color:#334155;border-radius:6px;padding:3px 8px;cursor:pointer;font:11px inherit';

  meterRow.append(statusLine, levelTrack, undoBtn);
  panel.append(meterRow);

  const logBox = document.createElement('div');
  logBox.style.cssText = 'flex:1;min-height:170px;max-height:280px;overflow-y:auto;background:#0f172a;color:#e2e8f0;border-radius:10px;padding:10px;font-size:12px;display:flex;flex-direction:column;gap:6px';
  panel.append(logBox);

  const textForm = document.createElement('form');
  textForm.style.cssText = 'display:flex;gap:6px';
  const textInput = document.createElement('input');
  textInput.type = 'text';
  textInput.placeholder = 'テキストで指示・補足を送る…';
  textInput.disabled = true;
  textInput.style.cssText = 'flex:1;padding:7px 9px;border:1px solid #cbd5e1;border-radius:8px;font:inherit';
  const sendBtn = document.createElement('button');
  sendBtn.type = 'submit';
  sendBtn.textContent = '送信';
  sendBtn.disabled = true;
  sendBtn.style.cssText = 'border:0;background:#0f172a;color:#fff;border-radius:8px;padding:7px 12px;cursor:pointer;font:inherit';
  textForm.append(textInput, sendBtn);
  panel.append(textForm);

  document.body.append(panel);

  const appendLog = (kind: 'tool' | 'user' | 'system' | 'ai', text: string) => {
    const row = document.createElement('div');
    row.style.cssText = kind === 'tool'
      ? 'color:#93c5fd;font-family:monospace;font-size:11px'
      : kind === 'user'
        ? 'color:#fde68a'
        : kind === 'system'
          ? 'color:#94a3b8;font-size:11px'
          : 'color:#f8fafc';
    row.textContent = text;
    logBox.append(row);
    logBox.scrollTop = logBox.scrollHeight;
  };

  if (typeof getLiveModels === 'function') {
    void Promise.resolve()
      .then(() => getLiveModels())
      .then((catalog) => {
        if (!panel.isConnected) return;
        const liveList = Array.isArray(catalog?.live_models) ? catalog.live_models : [];
        if (liveList.length > 0) {
          setModelOptions(liveList, catalog?.default_live_model);
          appendLog('system', `利用可能な Live モデルを ${liveList.length} 件取得しました（選択中: ${getSelectedModel()}）`);
        } else {
          setModelOptions([], DEFAULT_GEMINI_LIVE_MODEL);
        }
      })
      .catch(() => {
        if (!panel.isConnected) return;
        setModelOptions([], DEFAULT_GEMINI_LIVE_MODEL);
      });
  }

  let session = 0;
  let ws: WebSocket | null = null;
  let audioCtx: AudioContext | null = null;
  let micStream: MediaStream | null = null;
  let micSource: MediaStreamAudioSourceNode | null = null;
  let micProcessor: ScriptProcessorNode | null = null;
  let muted = false;
  let nextPlayTime = 0;
  let activeSources: AudioBufferSourceNode[] = [];

  const docController = createLiveDocumentController({
    getOpenedFile,
    readFileText,
    saveFileText,
    onHydrate,
    requireApproval: true,
    confirmEdit: ({ tool, summary }) => window.confirm(
      `AI ツール (${tool}) による文書変更を適用しますか？\n${summary}`,
    ),
    onEditRecorded: ({ summary, undoDepth }) => {
      undoBtn.disabled = undoDepth === 0;
      if (summary) appendLog('tool', `📝 ${summary}`);
    },
  });

  undoBtn.onclick = async () => {
    undoBtn.disabled = true;
    const res = await docController.undoLastEdit();
    if (res.ok) {
      appendLog('system', `直前の編集を取り消しました: ${res.reverted}`);
      if (ws && ws.readyState === WebSocket.OPEN) {
        ws.send(JSON.stringify(buildLiveTextTurnMessage('直前の編集はユーザーが取り消しました。', false)));
      }
    } else {
      appendLog('system', `取り消し失敗: ${res.message || res.error}`);
    }
    undoBtn.disabled = !docController.canUndo();
  };

  const clearPlaybackQueue = () => {
    for (const src of activeSources) {
      try {
        src.stop();
      } catch {
        // ignore
      }
    }
    activeSources = [];
    if (audioCtx) {
      nextPlayTime = audioCtx.currentTime;
    }
  };

  const playPcm24k = (base64: string) => {
    if (!audioCtx) return;
    const float32 = pcm16Base64ToFloat32(base64);
    if (float32.length === 0) return;
    const buffer = audioCtx.createBuffer(1, float32.length, 24000);
    buffer.copyToChannel(float32 as Float32Array<ArrayBuffer>, 0);
    const source = audioCtx.createBufferSource();
    source.buffer = buffer;
    source.connect(audioCtx.destination);
    const startAt = Math.max(audioCtx.currentTime, nextPlayTime);
    source.start(startAt);
    nextPlayTime = startAt + buffer.duration;
    activeSources.push(source);
    source.onended = () => {
      activeSources = activeSources.filter((s) => s !== source);
    };
  };

  const cleanup = () => {
    session++;
    clearPlaybackQueue();
    muted = false;
    muteBtn.textContent = 'ミュート';
    muteBtn.disabled = true;
    levelBar.style.width = '0%';
    if (micProcessor) {
      try { micProcessor.disconnect(); } catch {}
      micProcessor = null;
    }
    if (micSource) {
      try { micSource.disconnect(); } catch {}
      micSource = null;
    }
    if (micStream) {
      for (const t of micStream.getTracks()) t.stop();
      micStream = null;
    }
    if (audioCtx) {
      try { void audioCtx.close(); } catch {}
      audioCtx = null;
    }
    if (ws) {
      try { ws.close(); } catch {}
      ws = null;
    }
    connectBtn.disabled = !zdrConsentCheck.checked;
    shareDocBtn.disabled = true;
    stopBtn.disabled = true;
    textInput.disabled = true;
    sendBtn.disabled = true;
    statusLine.textContent = '状態: 切断済み';
  };

  const close = () => {
    cleanup();
    panel.remove();
    if (closeLivePanel === close) closeLivePanel = undefined;
  };
  closeLivePanel = close;
  closeBtn.onclick = close;
  muteBtn.onclick = () => {
    muted = !muted;
    muteBtn.textContent = muted ? 'ミュート解除' : 'ミュート';
    muteBtn.style.background = muted ? '#fef3c7' : '#fff';
    if (muted) levelBar.style.width = '0%';
  };
  stopBtn.onclick = () => {
    cleanup();
    appendLog('system', 'セッションを終了しました。');
  };

  shareDocBtn.onclick = async () => {
    if (!zdrConsentCheck.checked || !ws || ws.readyState !== WebSocket.OPEN) return;
    const initialCtx = await docController.readInitialContext().catch(() => null);
    if (!initialCtx) {
      appendLog('system', '共有できる文書が開かれていません。');
      return;
    }
    const check = inspectAiOutboundContent(initialCtx.preview);
    if (!check.allowed) {
      appendLog('system', `送信を遮断しました (${check.reasons.join(', ')})。RESTRICTED・内部限定・秘密鍵・個人番号は外部 AI へ送信できません。`);
      return;
    }
    const ctxSummary = [
      `現在開いている文書: ${initialCtx.name} (${initialCtx.source}, ${initialCtx.length}文字)`,
      initialCtx.truncated ? '以下は冒頭4000文字のプレビューです:' : '現在の内容:',
      '```markdown',
      initialCtx.preview,
      '```',
    ].join('\n');
    ws.send(JSON.stringify(buildLiveTextTurnMessage(ctxSummary, false)));
    appendLog('system', `文書コンテキストを明示的に共有しました (${initialCtx.name})`);
  };

  textForm.onsubmit = (e) => {
    e.preventDefault();
    const text = textInput.value.trim();
    if (!text || !ws || ws.readyState !== WebSocket.OPEN) return;
    const check = inspectAiOutboundContent(text);
    if (!check.allowed) {
      appendLog('system', `送信を遮断しました (${check.reasons.join(', ')})。RESTRICTED・内部限定・秘密鍵・個人番号は送信できません。`);
      return;
    }
    ws.send(JSON.stringify(buildLiveTextTurnMessage(text, true)));
    appendLog('user', `あなた: ${text}`);
    textInput.value = '';
  };

  connectBtn.onclick = async () => {
    if (!zdrConsentCheck.checked) {
      appendLog('system', '外部 AI（Google Gemini API）送信条件・学習不使用ポリシーの確認チェックをオンにしてください。');
      return;
    }
    cleanup();
    const currentSession = session;
    const isCurrent = () => session === currentSession;
    connectBtn.disabled = true;
    statusLine.textContent = '状態: マイクと WebSocket を初期化中…';

    try {
      const AudioCtx = window.AudioContext || window.webkitAudioContext;
      const context = new AudioCtx();
      audioCtx = context;
      await context.resume();
      if (!isCurrent()) return;
      nextPlayTime = context.currentTime;

      const stream = await navigator.mediaDevices.getUserMedia({
        audio: {
          echoCancellation: true,
          noiseSuppression: true,
          autoGainControl: true,
        },
      });
      if (!isCurrent()) {
        for (const track of stream.getTracks()) track.stop();
        return;
      }
      micStream = stream;
      const wsProto = location.protocol === 'https:' ? 'wss:' : 'ws:';
      const socket = new WebSocket(`${wsProto}//${location.host}/api/google/gemini/live`);
      ws = socket;

      socket.onopen = () => {
        if (!isCurrent()) return;
        statusLine.textContent = '状態: Live API セッション初期化中…';
        socket.send(JSON.stringify(buildLiveSetupMessage({ model: getSelectedModel() })));
      };

      socket.onmessage = async (event) => {
        let rawText = '';
        if (typeof event.data === 'string') {
          rawText = event.data;
        } else if (event.data instanceof Blob) {
          rawText = await event.data.text();
        }
        if (!isCurrent() || !rawText) return;
        let msg;
        try {
          msg = JSON.parse(rawText);
        } catch {
          return;
        }

        if (msg.setupComplete) {
          statusLine.textContent = '状態: 接続中（話しかけてください）';
          muteBtn.disabled = false;
          shareDocBtn.disabled = !zdrConsentCheck.checked;
          stopBtn.disabled = false;
          textInput.disabled = false;
          sendBtn.disabled = false;
          appendLog('system', 'Live API に接続しました。文書内容は自動送信されません（必要な場合のみ「現在の文書を共有」を押してください）。');

          micSource = context.createMediaStreamSource(stream);
          micProcessor = context.createScriptProcessor(4096, 1, 1);
          micProcessor.onaudioprocess = (audioEvent) => {
            if (!isCurrent() || socket.readyState !== WebSocket.OPEN || muted) return;
            const input = audioEvent.inputBuffer.getChannelData(0);
            let sumSq = 0;
            for (let i = 0; i < input.length; i += 4) sumSq += input[i] * input[i];
            const rms = Math.sqrt(sumSq / Math.max(1, input.length / 4));
            levelBar.style.width = `${Math.min(100, Math.round(rms * 400))}%`;
            const pcmBase64 = downsampleFloat32ToPcm16Base64(input, context.sampleRate, 16000);
            socket.send(JSON.stringify(buildLiveAudioChunkMessage(pcmBase64, 16000)));
          };
          micSource.connect(micProcessor);
          micProcessor.connect(context.destination);
          return;
        }

        const sc = msg.serverContent;
        if (sc) {
          if (sc.interrupted) {
            clearPlaybackQueue();
          }
          if (sc.inputTranscription?.text) {
            appendLog('user', `🎤 ${sc.inputTranscription.text}`);
          }
          if (sc.outputTranscription?.text) {
            appendLog('ai', `🔊 ${sc.outputTranscription.text}`);
          }
          const parts = sc.modelTurn?.parts || [];
          for (const part of parts) {
            if (part.inlineData?.data && String(part.inlineData.mimeType || '').startsWith('audio/pcm')) {
              playPcm24k(part.inlineData.data);
            }
          }
        }

        const calls = msg.toolCall?.functionCalls;
        if (Array.isArray(calls) && calls.length > 0) {
          const functionResponses = [];
          for (const call of calls) {
            appendLog('tool', `🔧 ツール実行: ${call.name}`);
            const result = await docController.executeToolCall(call);
            if (!isCurrent()) return;
            if (result.error) {
              appendLog('tool', `✗ エラー: ${result.message || result.error}`);
            }
            functionResponses.push({
              id: call.id,
              name: call.name,
              response: result,
            });
          }
          if (ws && ws.readyState === WebSocket.OPEN) {
            ws.send(JSON.stringify(buildLiveToolResponseMessage(functionResponses)));
          }
        }
      };

      ws.onerror = () => {
        if (!isCurrent()) return;
        appendLog('system', 'WebSocket エラーが発生しました。');
      };

      ws.onclose = (ev) => {
        if (!isCurrent()) return;
        appendLog('system', `接続終了 (code=${ev.code}${ev.reason ? `, reason=${ev.reason}` : ''})`);
        cleanup();
      };
    } catch (err) {
      if (!isCurrent()) return;
      appendLog('system', `開始失敗: ${err instanceof Error ? err.message : String(err)}`);
      cleanup();
    }
  };
}
