// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Standalone WebAssembly English spell-check worker plugin wrapping `harper-core`.
//!
//! Built separately from `ibis-office-app` into `www/pkg/spelling/` so `harper-core`
//! and its curated FST dictionary add zero bytes to the main editor bundle or initial
//! PWA precache.

use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::{Arc, OnceLock};

use harper_core::spell::{Dictionary, FstDictionary, suggest_correct_spelling_str};
use serde::{Deserialize, Serialize};

static DICT: OnceLock<Arc<FstDictionary>> = OnceLock::new();

thread_local! {
    static LEARNED_WORDS: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

fn dict() -> &'static Arc<FstDictionary> {
    DICT.get_or_init(FstDictionary::curated)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MisspellingDto {
    pub start: usize,
    pub end: usize,
    pub word: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suggestions: Vec<String>,
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '\'' || c == '\u{2019}'
}

fn is_known(word: &str) -> bool {
    if word.len() <= 1 {
        return true;
    }
    let lower = word.to_ascii_lowercase();
    let learned = LEARNED_WORDS.with(|cell| {
        let set = cell.borrow();
        set.contains(word) || set.contains(&lower)
    });
    if learned {
        return true;
    }
    let d = dict();
    if d.contains_word_str(word) || d.contains_word_str(&lower) {
        return true;
    }
    if let Some(stem) = word.strip_suffix("'s").or_else(|| word.strip_suffix("\u{2019}s")) {
        return d.contains_word_str(stem) || d.contains_word_str(&stem.to_ascii_lowercase());
    }
    false
}

fn check_single_text(text: &str, with_suggestions: bool) -> Vec<MisspellingDto> {
    let mut found = Vec::new();
    if text.trim().is_empty() {
        return found;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_alphabetic() {
            let start = i;
            while i < chars.len() && is_word_char(chars[i]) {
                i += 1;
            }
            let mut end = i;
            while end > start && !chars[end - 1].is_ascii_alphabetic() {
                end -= 1;
            }
            if end > start {
                let prev_digit = start > 0 && chars[start - 1].is_ascii_digit();
                let next_digit = end < chars.len() && chars[end].is_ascii_digit();
                if !prev_digit && !next_digit {
                    let word: String = chars[start..end].iter().collect();
                    if !is_known(&word) {
                        let suggestions = if with_suggestions {
                            suggest_correct_spelling_str(&word, 8, 2, dict().as_ref())
                        } else {
                            Vec::new()
                        };
                        found.push(MisspellingDto {
                            start,
                            end,
                            word,
                            suggestions,
                        });
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    found
}

/// Check a single text string and return JSON-serialized `Vec<MisspellingDto>` (with suggestions).
#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn spelling_check_text(text: &str) -> Result<String, String> {
    let issues = check_single_text(text, true);
    serde_json::to_string(&issues).map_err(|e| e.to_string())
}

/// Check a JSON array of texts (`Vec<String>`) in a single worker round-trip and return
/// JSON-serialized `Vec<Vec<MisspellingDto>>`.
#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn spelling_check_batch(texts_json: &str) -> Result<String, String> {
    let texts: Vec<String> =
        serde_json::from_str(texts_json).map_err(|e| format!("invalid batch JSON: {e}"))?;
    let results: Vec<Vec<MisspellingDto>> = texts
        .iter()
        .map(|text| check_single_text(text, true))
        .collect();
    serde_json::to_string(&results).map_err(|e| e.to_string())
}

/// Suggest corrections for a single misspelled word and return JSON-serialized `Vec<String>`.
#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn spelling_suggest_word(word: &str) -> Result<String, String> {
    let list = if word.trim().is_empty() {
        Vec::new()
    } else {
        suggest_correct_spelling_str(word, 8, 2, dict().as_ref())
    };
    serde_json::to_string(&list).map_err(|e| e.to_string())
}

/// Add a word to this worker's in-memory learned dictionary.
#[cfg_attr(target_family = "wasm", wasm_bindgen::prelude::wasm_bindgen)]
pub fn spelling_learn_word(word: &str) {
    let trimmed = word.trim();
    if !trimmed.is_empty() {
        LEARNED_WORDS.with(|cell| {
            cell.borrow_mut().insert(trimmed.to_string());
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_misspelling_with_suggestions_and_learns_word() {
        let json = spelling_check_text("This is a recieve test").unwrap();
        let issues: Vec<MisspellingDto> = serde_json::from_str(&json).unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].start, 10);
        assert_eq!(issues[0].end, 17);
        assert_eq!(issues[0].word, "recieve");
        assert!(issues[0].suggestions.iter().any(|s| s == "receive"));

        spelling_learn_word("recieve");
        let after_json = spelling_check_text("This is a recieve test").unwrap();
        let after: Vec<MisspellingDto> = serde_json::from_str(&after_json).unwrap();
        assert!(after.is_empty());
    }

    #[test]
    fn checks_batch_of_blocks() {
        let input = serde_json::to_string(&["Hello world", "Thsi is wrng"]).unwrap();
        let out = spelling_check_batch(&input).unwrap();
        let parsed: Vec<Vec<MisspellingDto>> = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed.len(), 2);
        assert!(parsed[0].is_empty());
        assert_eq!(parsed[1].len(), 2);
    }
}
