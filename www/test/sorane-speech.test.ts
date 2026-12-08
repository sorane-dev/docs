// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
import test from 'node:test';
import assert from 'node:assert/strict';
import { installSpeechBridge, type SpeechHostGlobal } from '../sorane-speech.js';

test('capabilities report false when Web Speech APIs are absent', () => {
  const host: SpeechHostGlobal = {};
  installSpeechBridge(host);
  assert.deepEqual(host.ibisOfficeSpeechCapabilities?.(), { stt: false, tts: false });
  assert.equal(host.ibisOfficeSpeechStartListen?.('ja-JP'), false);
  assert.equal(host.ibisOfficeSpeechSpeak?.('こんにちは', 'ja-JP', 1.0), false);
});

test('SpeechRecognition emits interim, final, and end events via queue', () => {
  const created: FakeRecognition[] = [];
  class FakeRecognition {
    lang = '';
    interimResults = false;
    continuous = true;
    maxAlternatives = 0;
    onresult: ((e: unknown) => void) | null = null;
    onerror: ((e: unknown) => void) | null = null;
    onend: (() => void) | null = null;
    started = false;
    start() {
      this.started = true;
      created.push(this);
    }
    stop() {
      this.onend?.();
    }
    abort() {}
  }

  const host: SpeechHostGlobal = {
    webkitSpeechRecognition: FakeRecognition as unknown as SpeechHostGlobal['webkitSpeechRecognition'],
  };
  installSpeechBridge(host);
  assert.deepEqual(host.ibisOfficeSpeechCapabilities?.(), { stt: true, tts: false });
  assert.equal(host.ibisOfficeSpeechStartListen?.('ja-JP'), true);
  assert.equal(created.length, 1);
  const rec = created[0];
  assert.equal(rec.lang, 'ja-JP');
  assert.equal(rec.interimResults, true);
  assert.equal(rec.continuous, false);

  rec.onresult?.({
    results: [{ isFinal: false, 0: { transcript: 'PDF' } }],
  });
  rec.onresult?.({
    results: [{ isFinal: true, 0: { transcript: 'PDF出力' } }],
  });
  rec.onend?.();

  const events = (host.ibisOfficeSpeechDrainEvents?.() ?? []).map((s) => JSON.parse(s));
  assert.deepEqual(events, [
    { type: 'stt_interim', text: 'PDF' },
    { type: 'stt_final', text: 'PDF出力' },
    { type: 'stt_end' },
  ]);
  assert.deepEqual(host.ibisOfficeSpeechDrainEvents?.(), []);
});

test('speechSynthesis clamps rate, emits lifecycle events, and cancels cleanly', () => {
  let spoken: Array<{ text: string; lang: string; rate: number; onstart: (() => void) | null; onend: (() => void) | null }> = [];
  let cancelCount = 0;
  class FakeUtterance {
    text: string;
    lang = '';
    rate = 1;
    onstart: (() => void) | null = null;
    onend: (() => void) | null = null;
    onerror: ((e: { error?: string }) => void) | null = null;
    constructor(text: string) {
      this.text = text;
    }
  }
  const host: SpeechHostGlobal = {
    SpeechSynthesisUtterance: FakeUtterance as unknown as SpeechHostGlobal['SpeechSynthesisUtterance'],
    speechSynthesis: {
      speak(u) {
        spoken.push(u as unknown as (typeof spoken)[number]);
      },
      cancel() {
        cancelCount += 1;
      },
    },
  };
  installSpeechBridge(host);
  assert.deepEqual(host.ibisOfficeSpeechCapabilities?.(), { stt: false, tts: true });
  assert.equal(host.ibisOfficeSpeechSpeak?.('  テスト本文です  ', 'ja-JP', 3.5), true);
  assert.equal(spoken.length, 1);
  assert.equal(spoken[0].text, 'テスト本文です');
  assert.equal(spoken[0].rate, 2.0);
  spoken[0].onstart?.();
  spoken[0].onend?.();

  const events = (host.ibisOfficeSpeechDrainEvents?.() ?? []).map((s) => JSON.parse(s));
  assert.deepEqual(events, [{ type: 'tts_start' }, { type: 'tts_end' }]);

  host.ibisOfficeSpeechStopSpeak?.();
  assert.ok(cancelCount >= 2);
});
