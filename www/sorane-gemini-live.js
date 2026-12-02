// SPDX-License-Identifier: AGPL-3.0-only
// Gemini Live API (BidiGenerateContent) WebSocket client + audio I/O + document tool prototype.

export const DEFAULT_GEMINI_LIVE_MODEL = 'gemini-2.5-flash-native-audio-preview-12-2025';

export function bytesToBase64(bytes) {
  let binary = '';
  const chunkSize = 0x8000;
  for (let i = 0; i < bytes.length; i += chunkSize) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunkSize));
  }
  return btoa(binary);
}

export function base64ToBytes(base64) {
  const binary = atob(base64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}

export function downsampleFloat32ToPcm16Base64(float32, inputSampleRate, targetSampleRate = 16000) {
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

export function pcm16Base64ToFloat32(base64) {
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
      description: 'Read the currently open soraneDocs document content and metadata.',
      behavior: 'NON_BLOCKING',
      parameters: {
        type: 'object',
        properties: {},
      },
    },
    {
      name: 'replace_document_text',
      description: 'Replace a unique literal fragment in the active document and save it. If the document is empty, pass empty expected to set initial text.',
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
  ];
}

export function buildLiveSetupMessage({
  model = DEFAULT_GEMINI_LIVE_MODEL,
  systemInstruction,
  tools = getLiveDocumentToolDeclarations(),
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
              'あなたは soraneDocs の音声ドキュメント作成アシスタントです。',
              'ユーザーと日本語で自然に掛け合いながら、手元の文書を一緒に作り上げていきます。',
              '文書の確認や書き換えが必要なときは、read_active_document や replace_document_text ツールを使って実際に文書を更新し、',
              '何を変更したかを簡潔に声で伝えてください。',
            ].join('\n'),
          },
        ],
      },
      tools: [{ functionDeclarations: tools }],
    },
  };
}

export function buildLiveAudioChunkMessage(pcm16Base64, sampleRate = 16000) {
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

export function buildLiveTextTurnMessage(text) {
  return {
    clientContent: {
      turns: [{ role: 'user', parts: [{ text }] }],
      turnComplete: true,
    },
  };
}

export function buildLiveToolResponseMessage(functionResponses) {
  return {
    toolResponse: {
      functionResponses,
    },
  };
}

export function createLiveDocumentController({
  getOpenedFile,
  readFileText,
  saveFileText,
  onHydrate,
}) {
  let cachedFileId = '';
  let cachedText = null;

  return {
    async executeToolCall(call) {
      const name = call?.name || '';
      const args = (call?.args && typeof call.args === 'object') ? call.args : {};

      if (typeof window !== 'undefined' && typeof window.ibisOfficeLiveToolCall === 'function') {
        try {
          const delegated = await window.ibisOfficeLiveToolCall(name, args);
          if (delegated !== undefined) return delegated;
        } catch (err) {
          return { error: err instanceof Error ? err.message : String(err) };
        }
      }

      const active = getOpenedFile?.();
      if (!active?.id) {
        return { error: 'no_active_google_drive_document', message: 'Google Drive 上の文書がまだ開かれていません。先に文書を開くか作成してください。' };
      }

      if (cachedFileId !== active.id) {
        cachedFileId = active.id;
        cachedText = null;
      }

      const loadCurrent = async () => {
        if (cachedText === null) {
          cachedText = await readFileText(active.id);
        }
        return cachedText;
      };

      if (name === 'read_active_document') {
        try {
          const content = await loadCurrent();
          return {
            ok: true,
            file_id: active.id,
            name: active.name,
            content,
          };
        } catch (err) {
          return { error: 'read_failed', message: err instanceof Error ? err.message : String(err) };
        }
      }

      if (name === 'replace_document_text') {
        const expected = typeof args.expected === 'string' ? args.expected : '';
        const replacement = typeof args.replacement === 'string' ? args.replacement : '';
        try {
          const current = await loadCurrent();
          let updated;
          if (expected === '') {
            if (current.trim().length > 0) {
              return { error: 'expected_required', message: '文書が空ではないため、置換対象の expected を指定してください。' };
            }
            updated = replacement;
          } else {
            const firstIdx = current.indexOf(expected);
            if (firstIdx === -1) {
              return { error: 'expected_not_found', message: '指定された expected が文書内に見つかりません。read_active_document で最新内容を確認してください。' };
            }
            if (current.indexOf(expected, firstIdx + 1) !== -1) {
              return { error: 'expected_not_unique', message: 'expected が複数箇所に一致しました。前後の文脈をもう少し長く指定してください。' };
            }
            updated = current.slice(0, firstIdx) + replacement + current.slice(firstIdx + expected.length);
          }

          await saveFileText({ id: active.id, name: active.name, content: updated });
          cachedText = updated;
          onHydrate?.(active.name, updated);
          return {
            ok: true,
            file_id: active.id,
            name: active.name,
            length: updated.length,
          };
        } catch (err) {
          return { error: 'save_failed', message: err instanceof Error ? err.message : String(err) };
        }
      }

      return { error: 'unknown_tool', message: `未対応のツールです: ${name}` };
    },
  };
}

export function openGeminiLiveModal({
  getOpenedFile,
  readFileText,
  saveFileText,
  onHydrate,
}) {
  const existing = document.getElementById('sorane-gemini-live-modal');
  if (existing) existing.remove();

  const overlay = document.createElement('div');
  overlay.id = 'sorane-gemini-live-modal';
  overlay.style.cssText = 'position:fixed;inset:0;z-index:2100;background:rgba(15,23,42,.52);display:flex;align-items:center;justify-content:center;padding:16px;font:14px/1.5 system-ui,-apple-system,sans-serif;color:#0f172a';

  const dialog = document.createElement('div');
  dialog.setAttribute('role', 'dialog');
  dialog.setAttribute('aria-modal', 'true');
  dialog.style.cssText = 'width:min(620px,100%);max-height:88vh;overflow:hidden;background:#fff;border-radius:14px;box-shadow:0 24px 60px rgba(15,23,42,.28);padding:18px 20px;display:flex;flex-direction:column;gap:12px';

  const header = document.createElement('div');
  header.style.cssText = 'display:flex;align-items:center;justify-content:space-between;gap:12px';
  const title = document.createElement('h2');
  title.textContent = 'Gemini Live 音声アシスタント（試作）';
  title.style.cssText = 'margin:0;font-size:16px;font-weight:700';
  const closeBtn = document.createElement('button');
  closeBtn.type = 'button';
  closeBtn.textContent = '✕';
  closeBtn.setAttribute('aria-label', '閉じる');
  closeBtn.style.cssText = 'border:0;background:transparent;font-size:18px;cursor:pointer;color:#64748b;padding:4px 8px';
  header.append(title, closeBtn);
  dialog.append(header);

  const activeFile = getOpenedFile?.();
  const docStatus = document.createElement('div');
  docStatus.style.cssText = 'font-size:12px;color:#475569;background:#f8fafc;border:1px solid #e2e8f0;border-radius:8px;padding:8px 10px';
  docStatus.textContent = activeFile?.id
    ? `連携中の文書: ${activeFile.name}（音声で内容の読み取り・書き換えが可能）`
    : '連携中の文書: なし（Google Drive 上の文書を開くと音声から編集できます）';
  dialog.append(docStatus);

  const controls = document.createElement('div');
  controls.style.cssText = 'display:flex;flex-wrap:wrap;gap:8px;align-items:center';
  const modelInput = document.createElement('input');
  modelInput.type = 'text';
  modelInput.value = DEFAULT_GEMINI_LIVE_MODEL;
  modelInput.setAttribute('aria-label', 'Live モデル名');
  modelInput.style.cssText = 'flex:1;min-width:220px;padding:7px 10px;border:1px solid #cbd5e1;border-radius:8px;font:12px monospace';

  const connectBtn = document.createElement('button');
  connectBtn.type = 'button';
  connectBtn.textContent = '会話開始（マイク接続）';
  connectBtn.style.cssText = 'border:0;background:#1a73e8;color:#fff;border-radius:8px;padding:8px 14px;cursor:pointer;font:inherit;font-weight:600';

  const stopBtn = document.createElement('button');
  stopBtn.type = 'button';
  stopBtn.textContent = '切断';
  stopBtn.disabled = true;
  stopBtn.style.cssText = 'border:1px solid #cbd5e1;background:#fff;color:#334155;border-radius:8px;padding:8px 12px;cursor:pointer;font:inherit';

  controls.append(modelInput, connectBtn, stopBtn);
  dialog.append(controls);

  const statusLine = document.createElement('div');
  statusLine.style.cssText = 'font-size:12px;color:#64748b';
  statusLine.textContent = '状態: 未接続';
  dialog.append(statusLine);

  const logBox = document.createElement('div');
  logBox.style.cssText = 'flex:1;min-height:200px;max-height:340px;overflow-y:auto;background:#0f172a;color:#e2e8f0;border-radius:10px;padding:12px;font-size:13px;display:flex;flex-direction:column;gap:8px';
  dialog.append(logBox);

  const textForm = document.createElement('form');
  textForm.style.cssText = 'display:flex;gap:8px';
  const textInput = document.createElement('input');
  textInput.type = 'text';
  textInput.placeholder = 'テキストで指示・補足を送る…';
  textInput.disabled = true;
  textInput.style.cssText = 'flex:1;padding:8px 10px;border:1px solid #cbd5e1;border-radius:8px;font:inherit';
  const sendBtn = document.createElement('button');
  sendBtn.type = 'submit';
  sendBtn.textContent = '送信';
  sendBtn.disabled = true;
  sendBtn.style.cssText = 'border:0;background:#0f172a;color:#fff;border-radius:8px;padding:8px 14px;cursor:pointer;font:inherit';
  textForm.append(textInput, sendBtn);
  dialog.append(textForm);

  overlay.append(dialog);
  document.body.append(overlay);

  const appendLog = (kind, text) => {
    const row = document.createElement('div');
    row.style.cssText = kind === 'tool'
      ? 'color:#93c5fd;font-family:monospace;font-size:12px'
      : kind === 'user'
        ? 'color:#fde68a'
        : kind === 'system'
          ? 'color:#94a3b8;font-size:12px'
          : 'color:#f8fafc';
    row.textContent = text;
    logBox.append(row);
    logBox.scrollTop = logBox.scrollHeight;
  };

  let ws = null;
  let audioCtx = null;
  let micStream = null;
  let micSource = null;
  let micProcessor = null;
  let nextPlayTime = 0;
  let activeSources = [];

  const docController = createLiveDocumentController({
    getOpenedFile,
    readFileText,
    saveFileText,
    onHydrate,
  });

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

  const playPcm24k = (base64) => {
    if (!audioCtx) return;
    const float32 = pcm16Base64ToFloat32(base64);
    if (float32.length === 0) return;
    const buffer = audioCtx.createBuffer(1, float32.length, 24000);
    buffer.copyToChannel(float32, 0);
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
    clearPlaybackQueue();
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
    connectBtn.disabled = false;
    stopBtn.disabled = true;
    textInput.disabled = true;
    sendBtn.disabled = true;
    statusLine.textContent = '状態: 切断済み';
  };

  closeBtn.onclick = () => {
    cleanup();
    overlay.remove();
  };
  overlay.onclick = (e) => {
    if (e.target === overlay) {
      cleanup();
      overlay.remove();
    }
  };
  stopBtn.onclick = () => {
    cleanup();
    appendLog('system', 'セッションを終了しました。');
  };

  textForm.onsubmit = (e) => {
    e.preventDefault();
    const text = textInput.value.trim();
    if (!text || !ws || ws.readyState !== WebSocket.OPEN) return;
    ws.send(JSON.stringify(buildLiveTextTurnMessage(text)));
    appendLog('user', `あなた: ${text}`);
    textInput.value = '';
  };

  connectBtn.onclick = async () => {
    cleanup();
    connectBtn.disabled = true;
    statusLine.textContent = '状態: マイクと WebSocket を初期化中…';

    try {
      const AudioCtx = window.AudioContext || window.webkitAudioContext;
      audioCtx = new AudioCtx();
      await audioCtx.resume();
      nextPlayTime = audioCtx.currentTime;

      micStream = await navigator.mediaDevices.getUserMedia({ audio: true });
      const wsProto = location.protocol === 'https:' ? 'wss:' : 'ws:';
      ws = new WebSocket(`${wsProto}//${location.host}/api/google/gemini/live`);

      ws.onopen = () => {
        statusLine.textContent = '状態: Live API セッション初期化中…';
        ws.send(JSON.stringify(buildLiveSetupMessage({ model: modelInput.value.trim() || DEFAULT_GEMINI_LIVE_MODEL })));
      };

      ws.onmessage = async (event) => {
        let rawText = '';
        if (typeof event.data === 'string') {
          rawText = event.data;
        } else if (event.data instanceof Blob) {
          rawText = await event.data.text();
        }
        if (!rawText) return;
        let msg;
        try {
          msg = JSON.parse(rawText);
        } catch {
          return;
        }

        if (msg.setupComplete) {
          statusLine.textContent = '状態: 接続中（話しかけてください）';
          stopBtn.disabled = false;
          textInput.disabled = false;
          sendBtn.disabled = false;
          appendLog('system', 'Live API に接続しました。マイクで話しかけられます。');

          micSource = audioCtx.createMediaStreamSource(micStream);
          micProcessor = audioCtx.createScriptProcessor(4096, 1, 1);
          micProcessor.onaudioprocess = (audioEvent) => {
            if (!ws || ws.readyState !== WebSocket.OPEN) return;
            const input = audioEvent.inputBuffer.getChannelData(0);
            const pcmBase64 = downsampleFloat32ToPcm16Base64(input, audioCtx.sampleRate, 16000);
            ws.send(JSON.stringify(buildLiveAudioChunkMessage(pcmBase64, 16000)));
          };
          micSource.connect(micProcessor);
          micProcessor.connect(audioCtx.destination);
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
            appendLog('tool', `🔧 ツール実行: ${call.name}(${JSON.stringify(call.args || {})})`);
            const result = await docController.executeToolCall(call);
            appendLog('tool', `✓ 結果: ${JSON.stringify(result).slice(0, 160)}`);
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
        appendLog('system', 'WebSocket エラーが発生しました。');
      };

      ws.onclose = (ev) => {
        appendLog('system', `接続終了 (code=${ev.code}${ev.reason ? `, reason=${ev.reason}` : ''})`);
        cleanup();
      };
    } catch (err) {
      appendLog('system', `開始失敗: ${err instanceof Error ? err.message : String(err)}`);
      cleanup();
    }
  };
}
