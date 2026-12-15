// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Cached Whisper-tiny speech-to-text inference helpers (when built with `--features asr`).

#[cfg(all(not(target_family = "wasm"), feature = "asr"))]
use std::path::PathBuf;
#[cfg(all(not(target_family = "wasm"), feature = "asr"))]
use std::sync::{Arc, Mutex, OnceLock};

#[cfg(all(not(target_family = "wasm"), feature = "asr"))]
use ibis_asr::models::missing_models as missing_in_dir;

#[cfg(all(not(target_family = "wasm"), feature = "asr"))]
type EngineCacheSlot = Option<(PathBuf, Arc<ibis_asr::whisper::WhisperEngine>)>;

#[cfg(all(not(target_family = "wasm"), feature = "asr"))]
static CACHED_ENGINE: OnceLock<Mutex<EngineCacheSlot>> = OnceLock::new();

#[cfg(all(not(target_family = "wasm"), feature = "asr"))]
fn engine_cache() -> &'static Mutex<EngineCacheSlot> {
    CACHED_ENGINE.get_or_init(|| Mutex::new(None))
}

/// Drops any cached [`ibis_asr::whisper::WhisperEngine`] instance (e.g. after removing models).
#[cfg(all(not(target_family = "wasm"), feature = "asr"))]
pub fn invalidate_cached_engine() {
    if let Ok(mut guard) = engine_cache().lock() {
        *guard = None;
    }
}

/// Loads (or returns the cached) Whisper-tiny engine from [`super::asr_setup::models_dir`].
#[cfg(all(not(target_family = "wasm"), feature = "asr"))]
pub fn load_engine() -> Result<Arc<ibis_asr::whisper::WhisperEngine>, String> {
    let dir = super::asr_setup::models_dir()
        .ok_or_else(|| "no application data directory for ASR models".to_string())?;
    if !missing_in_dir(&dir).is_empty() {
        return Err(
            "Whisper-tiny models are not installed. Open Help > Speech Recognition Setup to download them."
                .to_string(),
        );
    }
    {
        let guard = engine_cache()
            .lock()
            .map_err(|_| "ASR engine cache poisoned".to_string())?;
        if let Some((cached_dir, engine)) = guard.as_ref()
            && cached_dir == &dir
        {
            return Ok(Arc::clone(engine));
        }
    }
    let engine = Arc::new(
        ibis_asr::whisper::WhisperEngine::from_dir(&dir).map_err(|e| e.to_string())?,
    );
    if let Ok(mut guard) = engine_cache().lock() {
        *guard = Some((dir, Arc::clone(&engine)));
    }
    Ok(engine)
}

/// Transcribes encoded audio bytes (WAV, MP3, AAC/M4A, Ogg/Vorbis, FLAC) using the cached Whisper-tiny engine.
#[cfg(all(not(target_family = "wasm"), feature = "asr"))]
pub fn transcribe_audio_bytes(
    bytes: &[u8],
    ext_hint: Option<&str>,
    language: Option<&str>,
) -> Result<ibis_asr::Transcript, String> {
    let engine = load_engine()?;
    engine
        .transcribe_audio_bytes(bytes, ext_hint, language)
        .map_err(|e| e.to_string())
}

/// Reads an audio file from disk and transcribes it using the cached Whisper-tiny engine.
#[cfg(all(not(target_family = "wasm"), feature = "asr"))]
pub fn transcribe_audio_file(
    path: &std::path::Path,
    language: Option<&str>,
) -> Result<ibis_asr::Transcript, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let ext = path.extension().and_then(|s| s.to_str());
    transcribe_audio_bytes(&bytes, ext, language)
}
