// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
// Web Speech API bridge (SpeechRecognition + speechSynthesis) for soraneDocs mobile UI.

export interface SpeechCapabilities {
  stt: boolean;
  tts: boolean;
}

export type SpeechBridgeEvent =
  | { type: 'stt_interim'; text: string }
  | { type: 'stt_final'; text: string }
  | { type: 'stt_end' }
  | { type: 'stt_error'; error: string }
  | { type: 'tts_start' }
  | { type: 'tts_end' }
  | { type: 'tts_error'; error: string };

interface MinimalSpeechRecognitionResult {
  isFinal?: boolean;
  0?: { transcript?: string };
}

interface MinimalSpeechRecognitionEvent {
  results?: ArrayLike<MinimalSpeechRecognitionResult>;
}

interface MinimalSpeechRecognitionErrorEvent {
  error?: string;
}

interface MinimalSpeechRecognition {
  lang: string;
  interimResults: boolean;
  continuous: boolean;
  maxAlternatives: number;
  onresult: ((event: MinimalSpeechRecognitionEvent) => void) | null;
  onerror: ((event: MinimalSpeechRecognitionErrorEvent) => void) | null;
  onend: (() => void) | null;
  start(): void;
  stop(): void;
  abort(): void;
}

type SpeechRecognitionCtor = new () => MinimalSpeechRecognition;

interface MinimalSpeechSynthesisUtterance {
  lang: string;
  rate: number;
  onstart: (() => void) | null;
  onend: (() => void) | null;
  onerror: ((event: { error?: string }) => void) | null;
}

type SpeechSynthesisUtteranceCtor = new (text: string) => MinimalSpeechSynthesisUtterance;

interface MinimalSpeechSynthesis {
  speak(utterance: MinimalSpeechSynthesisUtterance): void;
  cancel(): void;
}

export interface SpeechHostGlobal {
  SpeechRecognition?: SpeechRecognitionCtor;
  webkitSpeechRecognition?: SpeechRecognitionCtor;
  speechSynthesis?: MinimalSpeechSynthesis;
  SpeechSynthesisUtterance?: SpeechSynthesisUtteranceCtor;
  ibisOfficeSpeechCapabilities?: () => SpeechCapabilities;
  ibisOfficeSpeechStartListen?: (lang?: string) => boolean;
  ibisOfficeSpeechStopListen?: () => void;
  ibisOfficeSpeechSpeak?: (text: string, lang?: string, rate?: number) => boolean;
  ibisOfficeSpeechStopSpeak?: () => void;
  ibisOfficeSpeechDrainEvents?: () => string[];
}

export class WebSpeechController {
  private readonly host: SpeechHostGlobal;
  private readonly queue: string[] = [];
  private recognition: MinimalSpeechRecognition | null = null;
  private activeUtterance: MinimalSpeechSynthesisUtterance | null = null;

  constructor(host: SpeechHostGlobal) {
    this.host = host;
  }

  capabilities(): SpeechCapabilities {
    const stt = typeof (this.host.SpeechRecognition ?? this.host.webkitSpeechRecognition) === 'function';
    const tts =
      typeof this.host.speechSynthesis?.speak === 'function' &&
      typeof this.host.SpeechSynthesisUtterance === 'function';
    return { stt, tts };
  }

  private push(event: SpeechBridgeEvent): void {
    this.queue.push(JSON.stringify(event));
  }

  drainEvents(): string[] {
    if (this.queue.length === 0) return [];
    return this.queue.splice(0, this.queue.length);
  }

  startListen(lang = 'ja-JP'): boolean {
    const Ctor = this.host.SpeechRecognition ?? this.host.webkitSpeechRecognition;
    if (typeof Ctor !== 'function') return false;
    this.stopListen();

    try {
      const rec = new Ctor();
      rec.lang = lang || 'ja-JP';
      rec.interimResults = true;
      // Single-utterance mode works reliably across both Android Chrome and iOS Safari.
      rec.continuous = false;
      rec.maxAlternatives = 1;

      rec.onresult = (event: MinimalSpeechRecognitionEvent) => {
        const results = event?.results;
        if (!results || results.length === 0) return;
        let finalText = '';
        let interimText = '';
        for (let i = 0; i < results.length; i++) {
          const res = results[i];
          const transcript = res?.[0]?.transcript ?? '';
          if (!transcript) continue;
          if (res?.isFinal) {
            finalText += transcript;
          } else {
            interimText += transcript;
          }
        }
        const combined = (finalText + interimText).trim();
        if (!combined) return;
        if (finalText.trim() && !interimText.trim()) {
          this.push({ type: 'stt_final', text: combined });
        } else {
          this.push({ type: 'stt_interim', text: combined });
        }
      };

      rec.onerror = (event: MinimalSpeechRecognitionErrorEvent) => {
        const code = event?.error || 'unknown';
        if (code !== 'aborted') {
          this.push({ type: 'stt_error', error: code });
        }
      };

      rec.onend = () => {
        if (this.recognition === rec) {
          this.recognition = null;
        }
        this.push({ type: 'stt_end' });
      };

      this.recognition = rec;
      rec.start();
      return true;
    } catch (err) {
      this.recognition = null;
      this.push({ type: 'stt_error', error: err instanceof Error ? err.message : String(err) });
      return false;
    }
  }

  stopListen(): void {
    const rec = this.recognition;
    this.recognition = null;
    if (!rec) return;
    try {
      rec.onresult = null;
      rec.onerror = null;
      rec.onend = null;
      rec.stop();
    } catch {
      try {
        rec.abort();
      } catch {
        // Ignore cleanup errors.
      }
    }
  }

  speak(text: string, lang = 'ja-JP', rate = 1.0): boolean {
    const synth = this.host.speechSynthesis;
    const UtteranceCtor = this.host.SpeechSynthesisUtterance;
    if (!synth || typeof synth.speak !== 'function' || typeof UtteranceCtor !== 'function') {
      return false;
    }
    const trimmed = text.trim();
    if (!trimmed) return false;

    this.stopSpeak();
    try {
      const utterance = new UtteranceCtor(trimmed);
      utterance.lang = lang || 'ja-JP';
      utterance.rate = Math.min(2.0, Math.max(0.5, Number.isFinite(rate) ? rate : 1.0));
      utterance.onstart = () => {
        if (this.activeUtterance === utterance) {
          this.push({ type: 'tts_start' });
        }
      };
      utterance.onend = () => {
        if (this.activeUtterance === utterance) {
          this.activeUtterance = null;
          this.push({ type: 'tts_end' });
        }
      };
      utterance.onerror = (event) => {
        if (this.activeUtterance === utterance) {
          this.activeUtterance = null;
          const code = event?.error || 'unknown';
          if (code !== 'canceled' && code !== 'interrupted') {
            this.push({ type: 'tts_error', error: code });
          }
        }
      };
      this.activeUtterance = utterance;
      synth.speak(utterance);
      return true;
    } catch (err) {
      this.activeUtterance = null;
      this.push({ type: 'tts_error', error: err instanceof Error ? err.message : String(err) });
      return false;
    }
  }

  stopSpeak(): void {
    const prev = this.activeUtterance;
    this.activeUtterance = null;
    if (prev) {
      prev.onstart = null;
      prev.onend = null;
      prev.onerror = null;
    }
    try {
      this.host.speechSynthesis?.cancel();
    } catch {
      // Ignore cancellation errors.
    }
  }
}

export function installSpeechBridge(host: SpeechHostGlobal = globalThis as unknown as SpeechHostGlobal): WebSpeechController {
  const controller = new WebSpeechController(host);
  host.ibisOfficeSpeechCapabilities = () => controller.capabilities();
  host.ibisOfficeSpeechStartListen = (lang?: string) => controller.startListen(lang);
  host.ibisOfficeSpeechStopListen = () => controller.stopListen();
  host.ibisOfficeSpeechSpeak = (text: string, lang?: string, rate?: number) => controller.speak(text, lang, rate);
  host.ibisOfficeSpeechStopSpeak = () => controller.stopSpeak();
  host.ibisOfficeSpeechDrainEvents = () => controller.drainEvents();
  return controller;
}
