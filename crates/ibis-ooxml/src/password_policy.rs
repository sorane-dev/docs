// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! High-entropy password generation and strength assessment for document
//! encryption (OOXML Agile AES-256 and PDF ISO 32000-2 R=6 AES-256).
//!
//! Because MS-OFFCRYPTO Agile Encryption (SHA-512 × 100,000) is not memory-hard,
//! short human-chosen passwords are vulnerable to offline GPU guessing. Generating
//! CSPRNG passwords with >= 128 bits of entropy eliminates offline brute-force
//! risk while preserving full compatibility with Microsoft Office and PDF viewers.

use std::collections::BTreeSet;

/// Recommended minimum effective entropy in bits for human-entered passwords.
pub const RECOMMENDED_MIN_ENTROPY_BITS: f64 = 80.0;

/// Target entropy threshold considered resistant to offline brute-force attacks.
pub const STRONG_ENTROPY_BITS: f64 = 120.0;

/// Recommended minimum character count for manual passwords.
pub const RECOMMENDED_MIN_LENGTH: usize = 12;

/// Unambiguous 57-character ASCII alphanumeric alphabet (excludes `0`, `O`, `1`, `I`, `l`).
///
/// Pure ASCII ensures identical byte representation across OOXML UTF-16LE and
/// PDF R=6 SASLprep/NFKC UTF-8 without normalization surprises.
const UNAMBIGUOUS_ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

/// Broad qualitative rating of a document encryption password.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PasswordStrength {
    Weak,
    Fair,
    Strong,
    VeryStrong,
}

impl PasswordStrength {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Weak => "weak",
            Self::Fair => "fair",
            Self::Strong => "strong",
            Self::VeryStrong => "very_strong",
        }
    }
}

/// Specific weaknesses detected when assessing a user-entered password.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PasswordWarning {
    Empty,
    TooShort { min_recommended: usize },
    LowEntropy { estimated_bits: u32, recommended_bits: u32 },
    CommonPattern,
    RepeatedCharacters,
    SequentialCharacters,
    LimitedCharacterClasses,
}

impl PasswordWarning {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::TooShort { .. } => "too_short",
            Self::LowEntropy { .. } => "low_entropy",
            Self::CommonPattern => "common_pattern",
            Self::RepeatedCharacters => "repeated_characters",
            Self::SequentialCharacters => "sequential_characters",
            Self::LimitedCharacterClasses => "limited_character_classes",
        }
    }
}

/// Result of assessing a candidate document encryption password.
#[derive(Clone, Debug, PartialEq)]
pub struct PasswordAssessment {
    pub entropy_bits: f64,
    pub length_chars: usize,
    pub strength: PasswordStrength,
    pub meets_recommended: bool,
    pub warnings: Vec<PasswordWarning>,
}

/// Preset profiles for CSPRNG high-entropy document passwords.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasswordPreset {
    /// 4 groups of 4 unambiguous chars (`XXXX-XXXX-XXXX-XXXX`, ~93.3 bits).
    Compact96,
    /// 6 groups of 4 unambiguous chars (`XXXX-XXXX-XXXX-XXXX-XXXX-XXXX`, ~140.0 bits).
    Standard128,
    /// 11 groups of 4 unambiguous chars (~256.6 bits).
    High256,
}

impl PasswordPreset {
    pub fn group_count(self) -> usize {
        match self {
            Self::Compact96 => 4,
            Self::Standard128 => 6,
            Self::High256 => 11,
        }
    }

    /// Theoretical CSPRNG entropy in bits for this preset.
    pub fn guaranteed_entropy_bits(self) -> f64 {
        let chars = (self.group_count() * 4) as f64;
        chars * (UNAMBIGUOUS_ALPHABET.len() as f64).log2()
    }
}

/// Generate a high-entropy password using rejection sampling over `random`
/// (zero modulo bias).
///
/// Callers in production must back `random` with an OS CSPRNG (e.g., `getrandom`).
pub fn generate_password(preset: PasswordPreset, random: &mut dyn FnMut(&mut [u8])) -> String {
    let groups = preset.group_count();
    let total_chars = groups * 4;
    let alphabet_len = UNAMBIGUOUS_ALPHABET.len(); // 57
    // Largest multiple of 57 <= 256 is 228 (4 * 57). Reject bytes >= 228.
    let rejection_limit = ((256usize / alphabet_len) * alphabet_len) as u8;

    let mut out = String::with_capacity(total_chars + groups.saturating_sub(1));
    let mut buf = [0u8; 32];
    let mut generated = 0usize;
    let mut attempts = 0usize;

    while generated < total_chars {
        random(&mut buf);
        attempts += 1;
        for &b in &buf {
            if generated == total_chars {
                break;
            }
            let idx = if b < rejection_limit {
                (b as usize) % alphabet_len
            } else if attempts > 64 {
                // Defensive bound for degenerate test RNGs; unreachable with real CSPRNG.
                (b as usize) % alphabet_len
            } else {
                continue;
            };
            if generated > 0 && generated % 4 == 0 {
                out.push('-');
            }
            out.push(UNAMBIGUOUS_ALPHABET[idx] as char);
            generated += 1;
        }
    }

    out
}

/// Assess a password's estimated entropy and actionable weaknesses.
pub fn assess_password(password: &str) -> PasswordAssessment {
    let chars: Vec<char> = password.chars().collect();
    let length_chars = chars.len();
    if length_chars == 0 {
        return PasswordAssessment {
            entropy_bits: 0.0,
            length_chars: 0,
            strength: PasswordStrength::Weak,
            meets_recommended: false,
            warnings: vec![PasswordWarning::Empty],
        };
    }

    let mut has_lower = false;
    let mut has_upper = false;
    let mut has_digit = false;
    let mut has_symbol = false;
    let mut has_non_ascii = false;
    let mut unique = BTreeSet::new();

    for &c in &chars {
        unique.insert(c);
        if c.is_ascii_lowercase() {
            has_lower = true;
        } else if c.is_ascii_uppercase() {
            has_upper = true;
        } else if c.is_ascii_digit() {
            has_digit = true;
        } else if c.is_ascii() {
            has_symbol = true;
        } else {
            has_non_ascii = true;
        }
    }

    let mut pool_size = 0usize;
    let mut classes = 0usize;
    if has_lower {
        pool_size += 26;
        classes += 1;
    }
    if has_upper {
        pool_size += 26;
        classes += 1;
    }
    if has_digit {
        pool_size += 10;
        classes += 1;
    }
    if has_symbol {
        pool_size += 32;
        classes += 1;
    }
    if has_non_ascii {
        // Conservative pool bonus for Japanese/Unicode characters (e.g. Kana/Kanji).
        pool_size += 128;
        classes += 1;
    }
    let pool_size = pool_size.max(1);

    // Count effective non-trivial characters (penalize immediate repeats and sequences).
    let mut repeated_runs = 0usize;
    let mut sequential_runs = 0usize;
    let mut adjacent_same = 0usize;
    let mut seq_streak = 0usize;
    let mut rep_streak = 0usize;

    for pair in chars.windows(2) {
        let a = pair[0] as i64;
        let b = pair[1] as i64;
        if a == b {
            adjacent_same += 1;
            rep_streak += 1;
            if rep_streak == 2 {
                repeated_runs += 1;
            }
            seq_streak = 0;
        } else {
            rep_streak = 0;
            let diff = b - a;
            if (diff == 1 || diff == -1) && pair[0].is_ascii_alphanumeric() && pair[1].is_ascii_alphanumeric() {
                seq_streak += 1;
                if seq_streak == 2 {
                    sequential_runs += 1;
                }
            } else {
                seq_streak = 0;
            }
        }
    }

    // Do not count formatting hyphens inserted between random groups as full symbol entropy
    // when the password otherwise looks like grouped alphanumerics (e.g. `XXXX-XXXX-...`).
    let hyphen_count = chars.iter().filter(|&&c| c == '-').count();
    let is_grouped_alnum = hyphen_count >= 2
        && chars.iter().all(|&c| c.is_ascii_alphanumeric() || c == '-')
        && !chars.starts_with(&['-'])
        && !chars.ends_with(&['-']);

    let (effective_pool, base_len) = if is_grouped_alnum {
        let alnum_pool = (if has_lower { 26 } else { 0 })
            + (if has_upper { 26 } else { 0 })
            + (if has_digit { 10 } else { 0 });
        (alnum_pool.max(1), length_chars - hyphen_count)
    } else {
        (pool_size, length_chars)
    };

    // Scale effective length by uniqueness ratio to prevent repeated patterns from inflating entropy.
    let unique_non_hyphen = if is_grouped_alnum {
        unique.iter().filter(|&&c| c != '-').count()
    } else {
        unique.len()
    };
    let uniqueness_factor = if base_len <= 1 {
        1.0
    } else {
        let ratio = (unique_non_hyphen as f64) / (base_len as f64);
        // For genuinely random 24-char strings over 57 symbols, expected unique ratio is ~0.81.
        // Only penalize when uniqueness drops noticeably below random expectation.
        if ratio >= 0.65 { 1.0 } else { (ratio / 0.65).clamp(0.15, 1.0) }
    };

    let penalty_chars = (adjacent_same / 2) + (sequential_runs * 2);
    let effective_len = (base_len.saturating_sub(penalty_chars) as f64) * uniqueness_factor;
    let mut entropy_bits = effective_len * (effective_pool as f64).log2();

    let common_pattern = contains_common_pattern(password);
    if common_pattern {
        entropy_bits = entropy_bits.min(36.0);
    }
    entropy_bits = (entropy_bits * 10.0).round() / 10.0;

    let mut warnings = Vec::new();
    if length_chars < RECOMMENDED_MIN_LENGTH {
        warnings.push(PasswordWarning::TooShort { min_recommended: RECOMMENDED_MIN_LENGTH });
    }
    if common_pattern {
        warnings.push(PasswordWarning::CommonPattern);
    }
    if repeated_runs > 0 || (base_len >= 6 && unique_non_hyphen * 3 <= base_len) {
        warnings.push(PasswordWarning::RepeatedCharacters);
    }
    if sequential_runs > 0 {
        warnings.push(PasswordWarning::SequentialCharacters);
    }
    if classes == 1 && !has_non_ascii && length_chars < 20 {
        warnings.push(PasswordWarning::LimitedCharacterClasses);
    }
    if entropy_bits < RECOMMENDED_MIN_ENTROPY_BITS {
        warnings.push(PasswordWarning::LowEntropy {
            estimated_bits: entropy_bits.max(0.0).floor() as u32,
            recommended_bits: RECOMMENDED_MIN_ENTROPY_BITS as u32,
        });
    }

    let strength = if entropy_bits < 50.0 || common_pattern {
        PasswordStrength::Weak
    } else if entropy_bits < RECOMMENDED_MIN_ENTROPY_BITS {
        PasswordStrength::Fair
    } else if entropy_bits < STRONG_ENTROPY_BITS {
        PasswordStrength::Strong
    } else {
        PasswordStrength::VeryStrong
    };

    let meets_recommended = entropy_bits >= RECOMMENDED_MIN_ENTROPY_BITS && !common_pattern;

    PasswordAssessment {
        entropy_bits,
        length_chars,
        strength,
        meets_recommended,
        warnings,
    }
}

fn contains_common_pattern(password: &str) -> bool {
    let lower = password.to_ascii_lowercase();
    const COMMON_SUBSTRINGS: &[&str] = &[
        "password",
        "passwd",
        "pass123",
        "qwerty",
        "asdfgh",
        "zxcvbn",
        "123456",
        "654321",
        "000000",
        "111111",
        "admin123",
        "letmein",
        "welcome",
        "secret",
        "ibis123",
        "test123",
        "changeme",
    ];
    if COMMON_SUBSTRINGS.iter().any(|pat| lower.contains(pat)) {
        return true;
    }
    // Common short whole-string passwords or bare 4-digit/8-digit dates.
    if matches!(lower.as_str(), "admin" | "root" | "test" | "pass" | "user" | "demo" | "office") {
        return true;
    }
    if lower.len() <= 8 && lower.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    false
}

/// Stable OS keychain account identifier for remembering a document password in `ibis-secret-store`.
///
/// Uses only a lowercase hex prefix of the document SHA-256 (never embeds raw filenames or secrets).
pub fn document_password_account(document_sha256_hex: &str) -> String {
    let cleaned: String = document_sha256_hex
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .take(32)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    format!("doc-password:{cleaned}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lcg_random(seed: u64) -> impl FnMut(&mut [u8]) {
        let mut state = seed;
        move |buf: &mut [u8]| {
            for b in buf.iter_mut() {
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                *b = (state >> 56) as u8;
            }
        }
    }

    #[test]
    fn generated_standard_password_meets_128bit_entropy_and_has_no_ambiguous_chars() {
        let mut rng = lcg_random(0x5A17_C0DE_1234_5678);
        let pw = generate_password(PasswordPreset::Standard128, &mut rng);
        // 6 groups of 4 separated by 5 hyphens = 29 chars
        assert_eq!(pw.len(), 29);
        assert_eq!(pw.split('-').count(), 6);
        assert!(pw.split('-').all(|g| g.len() == 4));
        for forbidden in ['0', 'O', '1', 'I', 'l'] {
            assert!(!pw.contains(forbidden), "unexpected ambiguous char {forbidden} in {pw}");
        }
        assert!(PasswordPreset::Standard128.guaranteed_entropy_bits() >= 139.0);
        let assessment = assess_password(&pw);
        assert!(assessment.meets_recommended, "{assessment:?}");
        assert_eq!(assessment.strength, PasswordStrength::VeryStrong);
        assert!(assessment.entropy_bits >= 120.0, "{assessment:?}");
    }

    #[test]
    fn weak_passwords_are_flagged_with_actionable_warnings() {
        let empty = assess_password("");
        assert_eq!(empty.strength, PasswordStrength::Weak);
        assert!(empty.warnings.contains(&PasswordWarning::Empty));

        let common = assess_password("password1234");
        assert_eq!(common.strength, PasswordStrength::Weak);
        assert!(!common.meets_recommended);
        assert!(common.warnings.contains(&PasswordWarning::CommonPattern));

        let repeated = assess_password("aaaaaaaaaaaa");
        assert_eq!(repeated.strength, PasswordStrength::Weak);
        assert!(repeated.warnings.contains(&PasswordWarning::RepeatedCharacters));

        let seq = assess_password("abcd1234");
        assert_eq!(seq.strength, PasswordStrength::Weak);
        assert!(seq.warnings.contains(&PasswordWarning::SequentialCharacters));

        let date = assess_password("20261206");
        assert_eq!(date.strength, PasswordStrength::Weak);
        assert!(date.warnings.contains(&PasswordWarning::CommonPattern));
    }

    #[test]
    fn high_256_and_compact_96_presets_have_expected_shapes() {
        let mut rng = lcg_random(42);
        let compact = generate_password(PasswordPreset::Compact96, &mut rng);
        assert_eq!(compact.len(), 19); // 4*4 + 3
        let high = generate_password(PasswordPreset::High256, &mut rng);
        assert_eq!(high.len(), 54); // 11*4 + 10
        assert!(PasswordPreset::High256.guaranteed_entropy_bits() >= 256.0);
    }

    #[test]
    fn document_password_account_sanitizes_and_truncates_hex() {
        let acct = document_password_account("ABCDEF0123456789abcdef0123456789deadbeef");
        assert_eq!(acct, "doc-password:abcdef0123456789abcdef0123456789");
    }
}
