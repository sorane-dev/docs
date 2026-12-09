// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Standalone WebAssembly ASR worker plugin wrapping [`ibis_asr::whisper::WhisperEngine`].
//!
//! Built separately from `ibis-office-app` into `www/pkg/asr/` so `tract-onnx` and
//! `symphonia` add zero bytes to the main editor bundle or initial PWA precache.

use std::cell::RefCell;

use ibis_asr::Transcript;
use ibis_asr::whisper::WhisperEngine;
use serde::{Deserialize, Serialize};

const MAX_AUDIO_BYTES: usize = 64 * 1024 * 1024;

thread_local! {
    static ENGINE: RefCell<Option<WhisperEngine>> = const { RefCell::new(None) };
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TranscriptSegmentDto {
    pub start_secs: f32,
    pub end_secs: f32,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TranscriptDto {
    pub language: Option<String>,
    pub text: String,
    pub markdown: String,
    pub segments: Vec<TranscriptSegmentDto>,
}

impl From<&Transcript> for TranscriptDto {
    fn from(t: &Transcript) -> Self {
        Self {
            language: t.language.clone(),
            text: t.text.clone(),
            markdown: t.to_markdown(),
            segments: t
                .segments
                .iter()
                .map(|s| TranscriptSegmentDto {
                    start_secs: s.start_secs,
                    end_secs: s.end_secs,
                    text: s.text.clone(),
                })
                .collect(),
        }
    }
}

/// Initialize the Whisper-tiny engine from in-memory model bytes (SHA-256 verified).
#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn asr_init_models(
    encoder_bytes: &[u8],
    decoder_bytes: &[u8],
    tokenizer_bytes: &[u8],
) -> Result<(), String> {
    let engine = WhisperEngine::from_bytes(encoder_bytes, decoder_bytes, tokenizer_bytes)
        .map_err(|e| e.to_string())?;
    ENGINE.with(|cell| {
        *cell.borrow_mut() = Some(engine);
    });
    Ok(())
}

/// Returns `true` when the Whisper-tiny engine is initialized in this worker.
#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn asr_is_initialized() -> bool {
    ENGINE.with(|cell| cell.borrow().is_some())
}

/// Drop the cached engine instance to free linear memory.
#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn asr_reset() {
    ENGINE.with(|cell| {
        *cell.borrow_mut() = None;
    });
}

/// Decode and transcribe an audio file (WAV, MP3, AAC/M4A, FLAC, OGG) into a JSON [`TranscriptDto`].
#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn asr_transcribe_audio(
    bytes: &[u8],
    ext_hint: &str,
    language: &str,
) -> Result<String, String> {
    if bytes.is_empty() || bytes.len() > MAX_AUDIO_BYTES {
        return Err("Audio input is empty or exceeds the 64 MiB worker limit".into());
    }
    let ext = (!ext_hint.trim().is_empty()).then_some(ext_hint.trim());
    let lang = (!language.trim().is_empty()).then_some(language.trim());
    ENGINE.with(|cell| {
        let borrow = cell.borrow();
        let engine = borrow
            .as_ref()
            .ok_or_else(|| "ASR models are not initialized in worker".to_string())?;
        let transcript = engine
            .transcribe_audio_bytes(bytes, ext, lang)
            .map_err(|e| e.to_string())?;
        let dto = TranscriptDto::from(&transcript);
        serde_json::to_string(&dto).map_err(|e| e.to_string())
    })
}

/// Transcribe 16 kHz mono `f32` PCM samples into a JSON [`TranscriptDto`].
#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn asr_transcribe_16k_mono(samples: &[f32], language: &str) -> Result<String, String> {
    let lang = (!language.trim().is_empty()).then_some(language.trim());
    ENGINE.with(|cell| {
        let borrow = cell.borrow();
        let engine = borrow
            .as_ref()
            .ok_or_else(|| "ASR models are not initialized in worker".to_string())?;
        let transcript = engine
            .transcribe_16k_mono(samples, lang)
            .map_err(|e| e.to_string())?;
        let dto = TranscriptDto::from(&transcript);
        serde_json::to_string(&dto).map_err(|e| e.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_asr::TranscriptSegment;

    #[test]
    fn rejects_uninitialized_worker_and_oversized_audio() {
        asr_reset();
        assert!(!asr_is_initialized());
        let empty_err = asr_transcribe_audio(&[], "wav", "ja").unwrap_err();
        assert!(empty_err.contains("empty"));
        let not_init = asr_transcribe_audio(&[1, 2, 3, 4], "wav", "ja").unwrap_err();
        assert!(not_init.contains("not initialized"));
    }

    #[test]
    fn serializes_transcript_dto_with_markdown() {
        let transcript = Transcript {
            language: Some("ja".to_string()),
            segments: vec![TranscriptSegment {
                start_secs: 0.0,
                end_secs: 4.2,
                text: "テスト音声です".to_string(),
            }],
            text: "テスト音声です".to_string(),
        };
        let dto = TranscriptDto::from(&transcript);
        let json = serde_json::to_string(&dto).unwrap();
        let back: TranscriptDto = serde_json::from_str(&json).unwrap();
        assert_eq!(back.language.as_deref(), Some("ja"));
        assert_eq!(back.text, "テスト音声です");
        assert_eq!(back.markdown, "- **[00:00 – 00:04]** テスト音声です");
    }
}
