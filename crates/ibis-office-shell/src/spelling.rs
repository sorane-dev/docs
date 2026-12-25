// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! スペルチェック: the words of a text the system's spell checker does not
//! know (`NSSpellChecker` on macOS, with the user's own dictionary), and what
//! it suggests for them. Other platforms check nothing yet.

/// A word the checker does not know: where it is in the text, in characters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Misspelling {
    pub start: usize,
    pub end: usize,
    pub word: String,
}

/// Whether the system can check spelling.
pub fn available() -> bool {
    true
}

/// The words of `text` not known in `language` (`None`: the system's own choice from the text).
pub(crate) fn check(text: &str, language: Option<&str>) -> Vec<Misspelling> {
    #[cfg(target_os = "macos")]
    return mac::check(text, language);
    #[cfg(target_os = "ios")]
    return ios::check(text, language);
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        let _ = language;
        offline::check(text)
    }
}

/// The words of `text` not known, as `check` finds them but in the language the settings choose (when `language` is
/// not given) and without the kinds of words they leave out (UPPERCASE, with numbers, addresses).
pub fn check_by_settings(text: &str, language: Option<&str>) -> Vec<Misspelling> {
    let settings = crate::autocorrect::settings();
    // The system names a language with an underscore (`en_US`).
    let chosen = (!settings.spell_language.is_empty()).then(|| settings.spell_language.replace('-', "_"));
    let mut found = check(text, language.or(chosen.as_deref()));
    found.retain(|m| keeps(&settings, &m.word));
    found
}

/// Whether the settings let the unknown `word` be marked.
fn keeps(settings: &crate::autocorrect::AutoCorrect, word: &str) -> bool {
    let letters = word.chars().filter(|c| c.is_alphabetic());
    let upper = letters.clone().count() > 1 && letters.clone().all(char::is_uppercase);
    let numbers = word.chars().any(|c| c.is_ascii_digit());
    let address = word.contains("://") || word.starts_with("www.") || word.contains('@') || word.contains('/') || word.contains('\\');
    !(settings.spell_ignore_upper && upper || settings.spell_ignore_numbers && numbers || settings.spell_ignore_internet && address)
}

/// What the checker suggests for the word at characters `start..end` of `text`.
pub fn suggestions(text: &str, start: usize, end: usize, language: Option<&str>) -> Vec<String> {
    #[cfg(target_os = "macos")]
    return mac::suggestions(text, start, end, language);
    #[cfg(target_os = "ios")]
    return ios::suggestions(text, start, end, language);
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        let _ = language;
        offline::suggestions(text, start, end)
    }
}

/// 辞書に追加: `word` learned by the system's dictionary of the user. In tests the
/// word is only noted (`learned_in_tests`): the user's own dictionary is not touched.
pub fn learn(word: &str) {
    #[cfg(any(test, feature = "scenarios"))]
    {
        LEARNED.with(|l| l.borrow_mut().push(word.to_string()));
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        offline::learn(word);
        return;
    }
    #[cfg(all(target_os = "macos", not(any(test, feature = "scenarios"))))]
    mac::learn(word);
    #[cfg(all(target_os = "ios", not(any(test, feature = "scenarios"))))]
    ios::learn(word);
    #[cfg(all(not(any(target_os = "macos", target_os = "ios")), not(any(test, feature = "scenarios"))))]
    offline::learn(word);
}

#[cfg(any(test, feature = "scenarios"))]
ibis_tls::thread_local! {
    static LEARNED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The words `learn` was asked for in this test.
#[cfg(any(test, feature = "scenarios"))]
pub fn learned_in_tests() -> Vec<String> {
    LEARNED.with(|l| l.borrow().clone())
}

/// The offset in UTF-16 units that characters `chars` of `text` come to (for the Apple spell checkers, `mac` / `ios`).
#[cfg(any(target_os = "macos", target_os = "ios", test))]
pub(crate) fn utf16_offset(text: &str, chars: usize) -> usize {
    text.chars().take(chars).map(char::len_utf16).sum()
}

/// The character count that UTF-16 offset `units` of `text` is.
#[cfg(any(target_os = "macos", target_os = "ios", test))]
pub(crate) fn char_offset(text: &str, units: usize) -> usize {
    let mut seen = 0;
    for (i, c) in text.chars().enumerate() {
        if seen >= units {
            return i;
        }
        seen += c.len_utf16();
    }
    text.chars().count()
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
mod mac {
    use std::ffi::c_void;

    use objc::runtime::{BOOL, NO, Object};
    use objc::{Encode, Encoding, class, msg_send, sel, sel_impl};

    use super::{Misspelling, char_offset, utf16_offset};

    type Id = *mut Object;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NSRange {
        location: usize,
        length: usize,
    }

    unsafe impl Encode for NSRange {
        fn encode() -> Encoding {
            unsafe { Encoding::from_str("{_NSRange=QQ}") }
        }
    }

    #[link(name = "AppKit", kind = "framework")]
    #[link(name = "Foundation", kind = "framework")]
    unsafe extern "C" {}

    const NOT_FOUND: usize = isize::MAX as usize;

    fn string(text: &str) -> Id {
        unsafe {
            let s: Id = msg_send![class!(NSString), alloc];
            let s: Id = msg_send![s, initWithBytes: text.as_ptr() as *const c_void length: text.len() encoding: 4usize];
            msg_send![s, autorelease]
        }
    }

    fn rust_string(s: Id) -> String {
        unsafe {
            let bytes: *const std::os::raw::c_char = msg_send![s, UTF8String];
            if bytes.is_null() {
                return String::new();
            }
            std::ffi::CStr::from_ptr(bytes).to_string_lossy().into_owned()
        }
    }

    fn checker() -> Id {
        unsafe { msg_send![class!(NSSpellChecker), sharedSpellChecker] }
    }

    fn language_arg(language: Option<&str>) -> Id {
        language.map_or(std::ptr::null_mut(), string)
    }

    pub(super) fn check(text: &str, language: Option<&str>) -> Vec<Misspelling> {
        let mut found = Vec::new();
        if text.trim().is_empty() {
            return found;
        }
        unsafe {
            let pool: Id = msg_send![class!(NSAutoreleasePool), new];
            let checker = checker();
            let ns = string(text);
            let language = language_arg(language);
            let total = utf16_offset(text, usize::MAX);
            let mut at = 0usize;
            while at < total {
                let range: NSRange = msg_send![checker, checkSpellingOfString: ns startingAt: at as isize language: language wrap: NO inSpellDocumentWithTag: 0isize wordCount: std::ptr::null_mut::<isize>()];
                if range.location >= NOT_FOUND || range.length == 0 {
                    break;
                }
                let (start, end) = (char_offset(text, range.location), char_offset(text, range.location + range.length));
                let word: String = text.chars().skip(start).take(end - start).collect();
                found.push(Misspelling { start, end, word });
                at = range.location + range.length;
            }
            let _: () = msg_send![pool, drain];
        }
        found
    }

    pub(super) fn suggestions(text: &str, start: usize, end: usize, language: Option<&str>) -> Vec<String> {
        let mut out = Vec::new();
        unsafe {
            let pool: Id = msg_send![class!(NSAutoreleasePool), new];
            let checker = checker();
            let (a, b) = (utf16_offset(text, start), utf16_offset(text, end));
            let range = NSRange { location: a, length: b - a };
            let guesses: Id = msg_send![checker, guessesForWordRange: range inString: string(text) language: language_arg(language) inSpellDocumentWithTag: 0isize];
            if !guesses.is_null() {
                let count: usize = msg_send![guesses, count];
                for i in 0..count.min(8) {
                    let item: Id = msg_send![guesses, objectAtIndex: i];
                    out.push(rust_string(item));
                }
            }
            let _: () = msg_send![pool, drain];
        }
        out
    }

    #[cfg_attr(any(test, feature = "scenarios"), allow(dead_code))]
    pub(super) fn learn(word: &str) {
        unsafe {
            let pool: Id = msg_send![class!(NSAutoreleasePool), new];
            let _: () = msg_send![checker(), learnWord: string(word)];
            let _: () = msg_send![pool, drain];
        }
    }

    #[allow(dead_code)]
    const _: BOOL = NO;
}

#[cfg(target_os = "ios")]
#[allow(unexpected_cfgs)]
mod ios {
    use std::ffi::c_void;

    use objc::runtime::{BOOL, NO, Object};
    use objc::{Encode, Encoding, class, msg_send, sel, sel_impl};

    use super::{Misspelling, char_offset, utf16_offset};

    type Id = *mut Object;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NSRange {
        location: usize,
        length: usize,
    }

    unsafe impl Encode for NSRange {
        fn encode() -> Encoding {
            unsafe { Encoding::from_str("{_NSRange=QQ}") }
        }
    }

    #[link(name = "UIKit", kind = "framework")]
    #[link(name = "Foundation", kind = "framework")]
    unsafe extern "C" {}

    const NOT_FOUND: usize = isize::MAX as usize;

    fn string(text: &str) -> Id {
        unsafe {
            let s: Id = msg_send![class!(NSString), alloc];
            let s: Id = msg_send![s, initWithBytes: text.as_ptr() as *const c_void length: text.len() encoding: 4usize];
            msg_send![s, autorelease]
        }
    }

    fn rust_string(s: Id) -> String {
        unsafe {
            let bytes: *const std::os::raw::c_char = msg_send![s, UTF8String];
            if bytes.is_null() {
                return String::new();
            }
            std::ffi::CStr::from_ptr(bytes).to_string_lossy().into_owned()
        }
    }

    fn checker() -> Id {
        unsafe {
            let c: Id = msg_send![class!(UITextChecker), alloc];
            let c: Id = msg_send![c, init];
            msg_send![c, autorelease]
        }
    }

    fn language_arg(language: Option<&str>) -> Id {
        // UITextChecker requires a non-nil BCP-47/underscore language identifier.
        let lang = language.filter(|s| !s.is_empty()).unwrap_or("en_US");
        string(lang)
    }

    pub(super) fn check(text: &str, language: Option<&str>) -> Vec<Misspelling> {
        let mut found = Vec::new();
        if text.trim().is_empty() {
            return found;
        }
        unsafe {
            let pool: Id = msg_send![class!(NSAutoreleasePool), new];
            let checker = checker();
            let ns = string(text);
            let language = language_arg(language);
            let total = utf16_offset(text, usize::MAX);
            let full = NSRange { location: 0, length: total };
            let mut at = 0usize;
            while at < total {
                let range: NSRange = msg_send![checker, rangeOfMisspelledWordInString: ns range: full startingAt: at as isize wrap: NO language: language];
                if range.location >= NOT_FOUND || range.length == 0 {
                    break;
                }
                let next = range.location.saturating_add(range.length);
                if next <= at {
                    break;
                }
                let (start, end) = (char_offset(text, range.location), char_offset(text, next));
                let word: String = text.chars().skip(start).take(end - start).collect();
                found.push(Misspelling { start, end, word });
                at = next;
            }
            let _: () = msg_send![pool, drain];
        }
        found
    }

    pub(super) fn suggestions(text: &str, start: usize, end: usize, language: Option<&str>) -> Vec<String> {
        let mut out = Vec::new();
        unsafe {
            let pool: Id = msg_send![class!(NSAutoreleasePool), new];
            let checker = checker();
            let (a, b) = (utf16_offset(text, start), utf16_offset(text, end));
            let range = NSRange { location: a, length: b.saturating_sub(a) };
            let guesses: Id = msg_send![checker, guessesForWordRange: range inString: string(text) language: language_arg(language)];
            if !guesses.is_null() {
                let count: usize = msg_send![guesses, count];
                for i in 0..count.min(8) {
                    let item: Id = msg_send![guesses, objectAtIndex: i];
                    out.push(rust_string(item));
                }
            }
            let _: () = msg_send![pool, drain];
        }
        out
    }

    #[cfg_attr(any(test, feature = "scenarios"), allow(dead_code))]
    pub(super) fn learn(word: &str) {
        unsafe {
            let pool: Id = msg_send![class!(NSAutoreleasePool), new];
            let _: () = msg_send![class!(UITextChecker), learnWord: string(word)];
            let _: () = msg_send![pool, drain];
        }
    }

    #[allow(dead_code)]
    const _: BOOL = NO;
}

#[cfg(all(not(target_os = "macos"), not(target_os = "ios"), target_family = "wasm"))]
mod offline {
    use std::cell::RefCell;
    use std::collections::{HashMap, HashSet};

    use super::Misspelling;

    const MAX_CACHED_TEXTS: usize = 512;

    #[derive(Clone)]
    struct CachedIssue {
        start: usize,
        end: usize,
        word: String,
        suggestions: Vec<String>,
    }

    thread_local! {
        static CACHE: RefCell<HashMap<String, Vec<CachedIssue>>> = RefCell::new(HashMap::new());
        static LEARNED: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
        static PENDING: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    }

    fn is_learned(word: &str) -> bool {
        let lower = word.to_ascii_lowercase();
        LEARNED.with(|cell| {
            let set = cell.borrow();
            set.contains(word) || set.contains(&lower)
        })
    }

    pub(super) fn check(text: &str) -> Vec<Misspelling> {
        if text.trim().is_empty() {
            return Vec::new();
        }
        CACHE.with(|cell| {
            let map = cell.borrow();
            let Some(items) = map.get(text) else {
                return Vec::new();
            };
            items
                .iter()
                .filter(|item| !is_learned(&item.word))
                .map(|item| Misspelling {
                    start: item.start,
                    end: item.end,
                    word: item.word.clone(),
                })
                .collect()
        })
    }

    pub(super) fn suggestions(text: &str, start: usize, end: usize) -> Vec<String> {
        let target: String = text.chars().skip(start).take(end.saturating_sub(start)).collect();
        if target.is_empty() {
            return Vec::new();
        }
        CACHE.with(|cell| {
            let map = cell.borrow();
            if let Some(items) = map.get(text)
                && let Some(hit) = items.iter().find(|i| i.start == start && i.end == end)
            {
                return hit.suggestions.clone();
            }
            for items in map.values() {
                if let Some(hit) = items.iter().find(|i| i.word == target) {
                    return hit.suggestions.clone();
                }
            }
            Vec::new()
        })
    }

    pub(super) fn learn(word: &str) {
        let trimmed = word.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        LEARNED.with(|cell| {
            cell.borrow_mut().insert(trimmed.clone());
        });
        wasm_bindgen_futures::spawn_local(async move {
            let _ = crate::web::spelling_learn_word(&trimmed).await;
        });
    }

    pub(super) fn insert_cached(text: String, issues: Vec<crate::web::WebSpellingIssue>) {
        PENDING.with(|cell| {
            cell.borrow_mut().remove(&text);
        });
        CACHE.with(|cell| {
            let mut map = cell.borrow_mut();
            if map.len() >= MAX_CACHED_TEXTS {
                map.clear();
            }
            map.insert(
                text,
                issues
                    .into_iter()
                    .map(|i| CachedIssue {
                        start: i.start,
                        end: i.end,
                        word: i.word,
                        suggestions: i.suggestions,
                    })
                    .collect(),
            );
        });
    }

    pub(super) fn is_cached(text: &str) -> bool {
        text.trim().is_empty() || CACHE.with(|cell| cell.borrow().contains_key(text))
    }

    pub(super) fn request_background(text: &str) {
        if is_cached(text) {
            return;
        }
        let should_spawn = PENDING.with(|cell| {
            let mut set = cell.borrow_mut();
            if set.len() >= 64 {
                set.clear();
            }
            set.insert(text.to_string())
        });
        if !should_spawn {
            return;
        }
        let owned = text.to_string();
        wasm_bindgen_futures::spawn_local(async move {
            match crate::web::spelling_check_text(&owned).await {
                Ok(issues) => insert_cached(owned, issues),
                Err(_) => {
                    PENDING.with(|cell| {
                        cell.borrow_mut().remove(&owned);
                    });
                }
            }
        });
    }
}

/// Prefetch spell-check results (including suggestions) for a batch of text blocks
/// via the on-demand `spelling-worker` on WASM so subsequent synchronous `check_by_settings`
/// and `suggestions` calls hit the local cache immediately.
#[cfg(target_family = "wasm")]
pub async fn prefetch_texts(texts: &[String]) {
    let uncached: Vec<String> = texts
        .iter()
        .filter(|t| !offline::is_cached(t))
        .cloned()
        .collect();
    if uncached.is_empty() {
        return;
    }
    if let Ok(results) = crate::web::spelling_check_batch(&uncached).await {
        for (text, issues) in uncached.into_iter().zip(results.into_iter()) {
            offline::insert_cached(text, issues);
        }
    }
}

/// Returns `true` when `text` already has cached WASM spell-check results (or is blank).
#[cfg(target_family = "wasm")]
pub fn is_cached_for_wasm(text: &str) -> bool {
    offline::is_cached(text)
}

/// Schedule a deduplicated background spell-check in `spelling-worker` when `text` is not cached yet.
#[cfg(target_family = "wasm")]
pub fn request_check_for_wasm(text: &str) {
    offline::request_background(text);
}

#[cfg(all(not(any(target_os = "macos", target_os = "ios")), not(target_family = "wasm")))]
mod offline {
    use std::collections::HashSet;
    use std::sync::{Arc, OnceLock, RwLock};

    use harper_core::spell::{Dictionary, FstDictionary, suggest_correct_spelling_str};

    use super::Misspelling;

    static DICT: OnceLock<Arc<FstDictionary>> = OnceLock::new();
    static LEARNED_WORDS: OnceLock<RwLock<HashSet<String>>> = OnceLock::new();

    fn dict() -> &'static Arc<FstDictionary> {
        DICT.get_or_init(FstDictionary::curated)
    }

    fn learned_words() -> &'static RwLock<HashSet<String>> {
        LEARNED_WORDS.get_or_init(|| RwLock::new(HashSet::new()))
    }

    fn is_word_char(c: char) -> bool {
        c.is_ascii_alphabetic() || c == '\'' || c == '\u{2019}'
    }

    fn is_known(word: &str) -> bool {
        if word.len() <= 1 {
            return true;
        }
        if learned_words()
            .read()
            .is_ok_and(|set| set.contains(word) || set.contains(&word.to_ascii_lowercase()))
        {
            return true;
        }
        let d = dict();
        if d.contains_word_str(word) || d.contains_word_str(&word.to_ascii_lowercase()) {
            return true;
        }
        if let Some(stem) = word.strip_suffix("'s").or_else(|| word.strip_suffix("\u{2019}s")) {
            return d.contains_word_str(stem) || d.contains_word_str(&stem.to_ascii_lowercase());
        }
        false
    }

    pub(super) fn check(text: &str) -> Vec<Misspelling> {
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
                    // Skip words attached to digits or URLs/paths (handled by keeps(), but fast-path here too).
                    let prev_digit = start > 0 && chars[start - 1].is_ascii_digit();
                    let next_digit = end < chars.len() && chars[end].is_ascii_digit();
                    if !prev_digit && !next_digit {
                        let word: String = chars[start..end].iter().collect();
                        if !is_known(&word) {
                            found.push(Misspelling { start, end, word });
                        }
                    }
                }
            } else {
                i += 1;
            }
        }
        found
    }

    pub(super) fn suggestions(text: &str, start: usize, end: usize) -> Vec<String> {
        let word: String = text.chars().skip(start).take(end.saturating_sub(start)).collect();
        if word.is_empty() {
            return Vec::new();
        }
        suggest_correct_spelling_str(word, 8, 2, dict().as_ref())
    }

    pub(super) fn learn(word: &str) {
        if let Ok(mut set) = learned_words().write() {
            set.insert(word.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{char_offset, utf16_offset};

    #[test]
    fn offsets_between_characters_and_utf16() {
        // A character outside the BMP takes two UTF-16 units.
        let text = "a😀bc";
        assert_eq!(utf16_offset(text, 2), 3);
        assert_eq!(char_offset(text, 3), 2);
        assert_eq!(char_offset(text, 4), 3);
        assert_eq!(char_offset(text, 100), 4);
        assert_eq!(utf16_offset(text, usize::MAX), 5);
    }

    #[test]
    fn the_settings_leave_out_kinds_of_words() {
        let mut settings = crate::autocorrect::AutoCorrect::default();
        for (word, kept) in [("recieve", true), ("NASA", false), ("abc123", false), ("www.example.jp", false), ("me@example.jp", false), ("A", true)] {
            assert_eq!(super::keeps(&settings, word), kept, "{word}");
        }
        settings.spell_ignore_upper = false;
        settings.spell_ignore_numbers = false;
        settings.spell_ignore_internet = false;
        for word in ["NASA", "abc123", "www.example.jp"] {
            assert!(super::keeps(&settings, word), "{word}");
        }
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_misspelled_english_word_is_found() {
        let found = super::check("This is a recieve test", Some("en_US"));
        if let Some(first) = found.first() {
            assert_eq!((first.start, first.end, first.word.as_str()), (10, 17, "recieve"));
            assert!(super::suggestions("This is a recieve test", 10, 17, Some("en_US")).iter().any(|s| s == "receive"));
        } else {
            panic!("expected misspelling for 'recieve'");
        }
    }
}
