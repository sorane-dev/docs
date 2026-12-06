// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Integration tests for high-entropy password generation, strength assessment,
//! and OOXML Agile AES-256 roundtrip with generated passwords.

use ibis_ooxml::encryption::{DecryptError, decrypt, encrypt, is_encrypted};
use ibis_ooxml::password_policy::{
    PasswordPreset, PasswordStrength, PasswordWarning, assess_password,
    document_password_account, generate_password,
};

fn lcg_random(seed: u64) -> impl FnMut(&mut [u8]) {
    let mut state = seed;
    move |buf: &mut [u8]| {
        for b in buf.iter_mut() {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            *b = (state >> 56) as u8;
        }
    }
}

#[test]
fn generated_high_entropy_password_roundtrips_with_ooxml_agile_encryption() {
    let mut rng = lcg_random(0x9E37_79B9_7F4A_7C15);
    let password = generate_password(PasswordPreset::Standard128, &mut rng);
    let assessment = assess_password(&password);
    assert_eq!(assessment.strength, PasswordStrength::VeryStrong);
    assert!(assessment.meets_recommended);
    assert!(assessment.entropy_bits >= 128.0, "{assessment:?}");

    let payload = b"PK\x03\x04synthetic-ooxml-payload-for-agile-test".repeat(120);
    let encrypted = encrypt(&payload, &password, &mut rng);
    assert!(is_encrypted(&encrypted));
    assert_eq!(decrypt(&encrypted, &password).unwrap(), payload);
    assert_eq!(decrypt(&encrypted, "wrong-password"), Err(DecryptError::WrongPassword));
}

#[test]
fn password_assessment_detects_weak_human_choices() {
    let weak_cases = [
        ("password1234", PasswordWarning::CommonPattern),
        ("aaaaaaaaaaaa", PasswordWarning::RepeatedCharacters),
        ("abcdef123456", PasswordWarning::SequentialCharacters),
        ("short1", PasswordWarning::TooShort { min_recommended: 12 }),
    ];
    for (pw, expected) in weak_cases {
        let assessment = assess_password(pw);
        assert!(
            assessment.warnings.contains(&expected),
            "expected {expected:?} for {pw:?}, got {:?}",
            assessment.warnings
        );
        assert!(!assessment.meets_recommended, "{pw:?} should not pass");
    }
    assert_eq!(
        document_password_account("0123456789ABCDEF0123456789abcdef9999"),
        "doc-password:0123456789abcdef0123456789abcdef"
    );
}
