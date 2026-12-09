// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Platform speech bridge (Web Speech API on Web/PWA, SpeechRecognizer + TextToSpeech on Android)
//! powering mobile voice command search and viewing-mode read-aloud (TTS).

use gpui_kit::{Context, Task, Window};
use ibis_doc_model::{Block, FlowParagraph, FlowRunKind, SlideId};

use crate::editor::BaseEditor;

/// Playback speed presets for mobile viewing read-aloud.
pub const TTS_RATES: [f32; 3] = [1.0, 1.25, 1.5];

/// Available speech capabilities on the current runtime platform.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpeechCapabilities {
    pub stt: bool,
    pub tts: bool,
}

/// One speakable unit extracted from the open document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpeechSegment {
    pub text: String,
    pub paragraph_id: Option<u32>,
    pub slide_id: Option<SlideId>,
}

/// Normalized event emitted by the Web Speech API or native mobile speech bridges.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpeechEvent {
    SttInterim(String),
    SttFinal(String),
    SttEnd,
    SttError(String),
    TtsStart,
    TtsEnd,
    TtsError(String),
}

/// Per-window speech state stored on [`BaseEditor`].
#[derive(Default)]
pub struct SpeechState {
    pub listening: bool,
    pub speaking: bool,
    pub rate_index: usize,
    pub segments: Vec<SpeechSegment>,
    pub current_segment: usize,
    pub last_error: Option<String>,
    poll_task: Option<Task<()>>,
}

impl SpeechState {
    pub fn rate(&self) -> f32 {
        TTS_RATES[self.rate_index % TTS_RATES.len()]
    }

    pub fn rate_label(&self) -> &'static str {
        match self.rate_index % TTS_RATES.len() {
            1 => "1.25x",
            2 => "1.5x",
            _ => "1.0x",
        }
    }

    pub fn cycle_rate(&mut self) -> f32 {
        self.rate_index = (self.rate_index + 1) % TTS_RATES.len();
        self.rate()
    }
}

/// Current UI language tag for speech recognition and synthesis (BCP-47).
pub fn speech_lang() -> &'static str {
    match crate::i18n::language() {
        crate::i18n::Language::Japanese => "ja-JP",
        crate::i18n::Language::English => "en-US",
        crate::i18n::Language::German => "de-DE",
        crate::i18n::Language::Spanish => "es-ES",
        crate::i18n::Language::French => "fr-FR",
        crate::i18n::Language::Italian => "it-IT",
        crate::i18n::Language::Korean => "ko-KR",
        _ => "en-US",
    }
}

/// Parse a JSON event string produced by `www/sorane-speech.ts` or `IbisActivity.java`.
pub fn parse_speech_event(raw: &str) -> Option<SpeechEvent> {
    let value: serde_json::Value = serde_json::from_str(raw).ok()?;
    let kind = value.get("type")?.as_str()?;
    match kind {
        "stt_interim" => Some(SpeechEvent::SttInterim(
            value.get("text").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        )),
        "stt_final" => Some(SpeechEvent::SttFinal(
            value.get("text").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        )),
        "stt_end" => Some(SpeechEvent::SttEnd),
        "stt_error" => Some(SpeechEvent::SttError(
            value.get("error").and_then(|v| v.as_str()).unwrap_or("unknown").to_string(),
        )),
        "tts_start" => Some(SpeechEvent::TtsStart),
        "tts_end" => Some(SpeechEvent::TtsEnd),
        "tts_error" => Some(SpeechEvent::TtsError(
            value.get("error").and_then(|v| v.as_str()).unwrap_or("unknown").to_string(),
        )),
        _ => None,
    }
}

/// Query STT/TTS availability on the current platform.
pub fn capabilities() -> SpeechCapabilities {
    #[cfg(target_family = "wasm")]
    {
        wasm_bridge::capabilities()
    }
    #[cfg(target_os = "android")]
    {
        let (stt, tts) = gpui_android::speech_capabilities();
        SpeechCapabilities { stt, tts }
    }
    #[cfg(not(any(target_family = "wasm", target_os = "android")))]
    {
        SpeechCapabilities::default()
    }
}

fn platform_start_listen(lang: &str) -> bool {
    #[cfg(target_family = "wasm")]
    {
        wasm_bridge::start_listen(lang)
    }
    #[cfg(target_os = "android")]
    {
        gpui_android::speech_start_listen(lang)
    }
    #[cfg(not(any(target_family = "wasm", target_os = "android")))]
    {
        let _ = lang;
        false
    }
}

fn platform_stop_listen() {
    #[cfg(target_family = "wasm")]
    {
        wasm_bridge::stop_listen();
    }
    #[cfg(target_os = "android")]
    {
        gpui_android::speech_stop_listen();
    }
}

fn platform_speak(text: &str, lang: &str, rate: f32) -> bool {
    #[cfg(target_family = "wasm")]
    {
        wasm_bridge::speak(text, lang, rate)
    }
    #[cfg(target_os = "android")]
    {
        gpui_android::speech_speak(text, lang, rate)
    }
    #[cfg(not(any(target_family = "wasm", target_os = "android")))]
    {
        let _ = (text, lang, rate);
        false
    }
}

fn platform_stop_speak() {
    #[cfg(target_family = "wasm")]
    {
        wasm_bridge::stop_speak();
    }
    #[cfg(target_os = "android")]
    {
        gpui_android::speech_stop_speak();
    }
}

fn platform_drain_events() -> Vec<String> {
    #[cfg(target_family = "wasm")]
    {
        wasm_bridge::drain_events()
    }
    #[cfg(target_os = "android")]
    {
        gpui_android::drain_speech_events()
    }
    #[cfg(not(any(target_family = "wasm", target_os = "android")))]
    {
        Vec::new()
    }
}

#[cfg(target_family = "wasm")]
mod wasm_bridge {
    use super::SpeechCapabilities;
    use wasm_bindgen::{JsCast as _, JsValue};

    fn global_fn(name: &str) -> Option<js_sys::Function> {
        js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str(name))
            .ok()?
            .dyn_into::<js_sys::Function>()
            .ok()
    }

    pub fn capabilities() -> SpeechCapabilities {
        let Some(fun) = global_fn("ibisOfficeSpeechCapabilities") else {
            return SpeechCapabilities::default();
        };
        let Ok(val) = fun.call0(&JsValue::NULL) else {
            return SpeechCapabilities::default();
        };
        let stt = js_sys::Reflect::get(&val, &JsValue::from_str("stt"))
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let tts = js_sys::Reflect::get(&val, &JsValue::from_str("tts"))
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        SpeechCapabilities { stt, tts }
    }

    pub fn start_listen(lang: &str) -> bool {
        let Some(fun) = global_fn("ibisOfficeSpeechStartListen") else {
            return false;
        };
        fun.call1(&JsValue::NULL, &JsValue::from_str(lang))
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    }

    pub fn stop_listen() {
        if let Some(fun) = global_fn("ibisOfficeSpeechStopListen") {
            let _ = fun.call0(&JsValue::NULL);
        }
    }

    pub fn speak(text: &str, lang: &str, rate: f32) -> bool {
        let Some(fun) = global_fn("ibisOfficeSpeechSpeak") else {
            return false;
        };
        fun.call3(
            &JsValue::NULL,
            &JsValue::from_str(text),
            &JsValue::from_str(lang),
            &JsValue::from_f64(f64::from(rate)),
        )
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    }

    pub fn stop_speak() {
        if let Some(fun) = global_fn("ibisOfficeSpeechStopSpeak") {
            let _ = fun.call0(&JsValue::NULL);
        }
    }

    pub fn drain_events() -> Vec<String> {
        let Some(fun) = global_fn("ibisOfficeSpeechDrainEvents") else {
            return Vec::new();
        };
        let Ok(val) = fun.call0(&JsValue::NULL) else {
            return Vec::new();
        };
        let Ok(arr) = val.dyn_into::<js_sys::Array>() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(arr.length() as usize);
        for item in arr.iter() {
            if let Some(s) = item.as_string() {
                out.push(s);
            }
        }
        out
    }
}

fn paragraph_text(p: &FlowParagraph) -> String {
    let mut out = String::new();
    for run in &p.runs {
        match &run.kind {
            FlowRunKind::Text(s) => out.push_str(s),
            FlowRunKind::Tab => out.push(' '),
            FlowRunKind::LineBreak => out.push('\n'),
            _ => {}
        }
    }
    out
}

/// Split long text into natural sentence-sized chunks so TTS stays responsive and stops cleanly.
pub(crate) fn chunk_speech_text(text: &str, max_chars: usize) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.chars().count() <= max_chars {
        return vec![trimmed.to_string()];
    }
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_len = 0usize;
    for ch in trimmed.chars() {
        current.push(ch);
        current_len += 1;
        let boundary = matches!(ch, '。' | '！' | '？' | '.' | '!' | '?' | '\n');
        if (boundary && current_len >= max_chars / 2) || current_len >= max_chars {
            let piece = current.trim();
            if !piece.is_empty() {
                chunks.push(piece.to_string());
            }
            current.clear();
            current_len = 0;
        }
    }
    let rest = current.trim();
    if !rest.is_empty() {
        chunks.push(rest.to_string());
    }
    chunks
}

fn push_flow_speech_segments(blocks: &[Block], depth: usize, out: &mut Vec<SpeechSegment>) {
    if depth > 6 || out.len() >= 400 {
        return;
    }
    for block in blocks {
        if out.len() >= 400 {
            return;
        }
        match block {
            Block::Paragraph(p) => {
                let raw = paragraph_text(p);
                for chunk in chunk_speech_text(&raw, 220) {
                    out.push(SpeechSegment {
                        text: chunk,
                        paragraph_id: Some(p.id),
                        slide_id: None,
                    });
                }
            }
            Block::Table(table) => {
                for row in &table.rows {
                    for cell in &row.cells {
                        push_flow_speech_segments(&cell.blocks, depth + 1, out);
                    }
                }
            }
        }
    }
}

/// Speak a single text utterance immediately via the platform TTS engine if available.
pub fn speak_text(text: &str, rate: f32) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || !capabilities().tts {
        return false;
    }
    platform_stop_speak();
    platform_speak(trimmed, speech_lang(), rate)
}

/// Stop any active platform TTS utterance immediately.
pub fn stop_speaking() {
    if capabilities().tts {
        platform_stop_speak();
    }
}

impl BaseEditor {
    /// Extract speakable segments from the currently open document (flow, slides, or workbook).
    pub(crate) fn extract_speech_segments(&self) -> Vec<SpeechSegment> {
        let mut out = Vec::new();
        let pres = self.presentation();
        if let Some(flow) = pres.flow.as_ref() {
            push_flow_speech_segments(&flow.body, 0, &mut out);
            return out;
        }
        if pres.workbook.is_some() {
            if let Some(slide) = pres.slide(self.current_slide)
                && let Some(sheet) = ibis_doc_model::sheet_calc::sheet_of_slide(slide)
            {
                let mut rows: std::collections::BTreeMap<u32, Vec<(u32, String)>> = std::collections::BTreeMap::new();
                for cell in &sheet.cells {
                    let text = cell.text.trim();
                    if !text.is_empty() {
                        rows.entry(cell.row).or_default().push((cell.column, text.to_string()));
                    }
                }
                for (_, mut cols) in rows {
                    if out.len() >= 400 {
                        break;
                    }
                    cols.sort_by_key(|(c, _)| *c);
                    let line = cols.into_iter().map(|(_, t)| t).collect::<Vec<_>>().join("、");
                    for chunk in chunk_speech_text(&line, 220) {
                        out.push(SpeechSegment {
                            text: chunk,
                            paragraph_id: None,
                            slide_id: Some(self.current_slide),
                        });
                    }
                }
            }
            return out;
        }
        let start_idx = pres.slide_index(self.current_slide).unwrap_or(0);
        for slide in pres.slides.iter().skip(start_idx) {
            if out.len() >= 400 {
                break;
            }
            for shape in &slide.shapes {
                let Some(body) = shape.text_body() else { continue };
                for p in &body.paragraphs {
                    for chunk in chunk_speech_text(&p.text(), 220) {
                        out.push(SpeechSegment {
                            text: chunk,
                            paragraph_id: None,
                            slide_id: Some(slide.id),
                        });
                    }
                }
            }
            let notes = slide.notes.trim();
            if !notes.is_empty() {
                for chunk in chunk_speech_text(notes, 220) {
                    out.push(SpeechSegment {
                        text: chunk,
                        paragraph_id: None,
                        slide_id: Some(slide.id),
                    });
                }
            }
        }
        out
    }

    fn ensure_speech_poll_loop(&mut self, cx: &mut Context<Self>) {
        if self.speech.poll_task.is_some() {
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(120))
                    .await;
                let keep_going = this
                    .update(cx, |editor, cx| {
                        let active = editor.speech.listening || editor.speech.speaking;
                        if active {
                            cx.notify();
                        } else {
                            editor.speech.poll_task = None;
                        }
                        active
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        });
        self.speech.poll_task = Some(task);
    }

    /// Toggle voice recognition for the mobile command search sheet.
    pub fn toggle_voice_command_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = window;
        if self.speech.listening {
            self.stop_voice_command_search(cx);
            return;
        }
        self.stop_read_aloud(cx);
        self.speech.last_error = None;
        if platform_start_listen(speech_lang()) {
            self.speech.listening = true;
            self.ensure_speech_poll_loop(cx);
            cx.notify();
        }
    }

    /// Stop active voice command search recognition if running.
    pub fn stop_voice_command_search(&mut self, cx: &mut Context<Self>) {
        if self.speech.listening {
            self.speech.listening = false;
            platform_stop_listen();
            cx.notify();
        }
    }

    /// Toggle viewing-mode read-aloud (TTS) for the current document.
    pub fn toggle_read_aloud(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.speech.speaking {
            self.stop_read_aloud(cx);
            return;
        }
        self.stop_voice_command_search(cx);
        let segments = self.extract_speech_segments();
        if segments.is_empty() {
            return;
        }
        self.speech.segments = segments;
        self.speech.current_segment = 0;
        self.speech.last_error = None;
        self.speak_current_segment(window, cx);
    }

    /// Cycle read-aloud playback speed (`1.0x -> 1.25x -> 1.5x -> 1.0x`) and restart current segment if speaking.
    pub fn cycle_read_aloud_rate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.speech.cycle_rate();
        if self.speech.speaking {
            platform_stop_speak();
            self.speak_current_segment(window, cx);
        } else {
            cx.notify();
        }
    }

    /// Stop active TTS playback and clear queued segments.
    pub fn stop_read_aloud(&mut self, cx: &mut Context<Self>) {
        if self.speech.speaking || !self.speech.segments.is_empty() {
            self.speech.speaking = false;
            self.speech.segments.clear();
            self.speech.current_segment = 0;
            platform_stop_speak();
            cx.notify();
        }
    }

    fn speak_current_segment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(seg) = self.speech.segments.get(self.speech.current_segment).cloned() else {
            self.speech.speaking = false;
            self.speech.segments.clear();
            cx.notify();
            return;
        };
        if let Some(pid) = seg.paragraph_id {
            self.reveal_body_paragraph(pid, cx);
        } else if let Some(sid) = seg.slide_id
            && sid != self.current_slide
        {
            self.select_slide(sid, window, cx);
        }
        if platform_speak(&seg.text, speech_lang(), self.speech.rate()) {
            self.speech.speaking = true;
            self.ensure_speech_poll_loop(cx);
        } else {
            self.speech.speaking = false;
        }
        cx.notify();
    }

    /// Drain queued speech events from Web Speech API or Android native bridge.
    pub(crate) fn poll_speech_events(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.speech.listening && !self.speech.speaking {
            return;
        }
        let raw_events = platform_drain_events();
        if raw_events.is_empty() {
            return;
        }
        for raw in raw_events {
            let Some(event) = parse_speech_event(&raw) else { continue };
            match event {
                SpeechEvent::SttInterim(text) => {
                    self.apply_voice_search_query(&text, window, cx);
                }
                SpeechEvent::SttFinal(text) => {
                    self.speech.listening = false;
                    self.apply_voice_search_query(&text, window, cx);
                }
                SpeechEvent::SttEnd => {
                    self.speech.listening = false;
                }
                SpeechEvent::SttError(err) => {
                    self.speech.listening = false;
                    self.speech.last_error = Some(err);
                }
                SpeechEvent::TtsStart => {
                    self.speech.speaking = true;
                }
                SpeechEvent::TtsEnd => {
                    if self.speech.speaking {
                        self.speech.current_segment += 1;
                        if self.speech.current_segment < self.speech.segments.len() {
                            self.speak_current_segment(window, cx);
                        } else {
                            self.speech.speaking = false;
                            self.speech.segments.clear();
                            self.speech.current_segment = 0;
                        }
                    }
                }
                SpeechEvent::TtsError(err) => {
                    self.speech.speaking = false;
                    self.speech.segments.clear();
                    self.speech.last_error = Some(err);
                }
            }
        }
        cx.notify();
    }

    fn apply_voice_search_query(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Some(input) = self.mobile_sheet.as_ref().and_then(|s| s.search_input.clone()) {
            input.update(cx, |state, cx| {
                state.set_value(trimmed, window, cx);
            });
        }
        if self.toolbar_search_open == Some("menu-search") {
            self.set_menu_search_text(trimmed, window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SpeechEvent, SpeechState, chunk_speech_text, parse_speech_event};

    #[test]
    fn parses_speech_events_from_json() {
        assert_eq!(
            parse_speech_event(r#"{"type":"stt_interim","text":"見出し"}"#),
            Some(SpeechEvent::SttInterim("見出し".into()))
        );
        assert_eq!(
            parse_speech_event(r#"{"type":"stt_final","text":"PDF出力"}"#),
            Some(SpeechEvent::SttFinal("PDF出力".into()))
        );
        assert_eq!(parse_speech_event(r#"{"type":"stt_end"}"#), Some(SpeechEvent::SttEnd));
        assert_eq!(parse_speech_event(r#"{"type":"tts_start"}"#), Some(SpeechEvent::TtsStart));
        assert_eq!(parse_speech_event(r#"{"type":"tts_end"}"#), Some(SpeechEvent::TtsEnd));
        assert_eq!(
            parse_speech_event(r#"{"type":"tts_error","error":"network"}"#),
            Some(SpeechEvent::TtsError("network".into()))
        );
        assert_eq!(parse_speech_event("not json"), None);
    }

    #[test]
    fn cycles_tts_rates_cleanly() {
        let mut state = SpeechState::default();
        assert_eq!(state.rate(), 1.0);
        assert_eq!(state.rate_label(), "1.0x");
        assert_eq!(state.cycle_rate(), 1.25);
        assert_eq!(state.rate_label(), "1.25x");
        assert_eq!(state.cycle_rate(), 1.5);
        assert_eq!(state.rate_label(), "1.5x");
        assert_eq!(state.cycle_rate(), 1.0);
        assert_eq!(state.rate_label(), "1.0x");
    }

    #[test]
    fn chunks_long_paragraphs_on_sentence_boundaries() {
        let text = "これは最初の文です。これは二番目の文です。これは三番目の文です。";
        let chunks = chunk_speech_text(text, 20);
        assert!(chunks.len() >= 2);
        assert_eq!(chunks.concat(), text);
        assert!(chunk_speech_text("   ", 20).is_empty());
    }
}
