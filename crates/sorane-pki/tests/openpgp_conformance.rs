// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! RFC 4880 / 9580 OpenPGP ASCII Armor, packet framing, and Ed25519 signature conformance tests.

use sorane_pki::detached_sig::{
    crc24_openpgp, decode_ascii_armor, encode_ascii_armor, export_openpgp_ed25519_public_key,
    parse_cleartext_signed_message, parse_openpgp_packets, sign_openpgp_ed25519_cleartext,
    sign_openpgp_ed25519_detached, verify_openpgp_detached,
};

#[test]
fn openpgp_armor_crc24_roundtrip_and_malformed_rejection() {
    let payload = b"sorane-openpgp-armor-conformance-payload";
    let armored = encode_ascii_armor("PGP MESSAGE", payload);
    let decoded = decode_ascii_armor(armored.as_bytes()).unwrap();
    assert_eq!(decoded.label, "PGP MESSAGE");
    assert_eq!(decoded.body, payload);

    // Corrupted CRC-24 must fail
    let bad_crc = armored.replacen('=', "=AAAA", 1);
    assert!(decode_ascii_armor(bad_crc.as_bytes()).is_err());

    // Malformed short CRC-24 line must fail
    let mut short_crc = String::new();
    for line in armored.lines() {
        if line.starts_with('=') {
            short_crc.push_str("=AB\n");
        } else {
            short_crc.push_str(line);
            short_crc.push('\n');
        }
    }
    assert!(decode_ascii_armor(short_crc.as_bytes()).is_err());

    // Empty body must fail
    let empty_armor = "-----BEGIN PGP MESSAGE-----\n\n-----END PGP MESSAGE-----\n";
    assert!(decode_ascii_armor(empty_armor.as_bytes()).is_err());

    // RFC 4880 §6.1 CRC-24 determinism
    assert_ne!(crc24_openpgp(b"abc"), crc24_openpgp(b"abd"));
}

#[test]
fn openpgp_packet_framing_old_new_partial_and_truncation() {
    // New-format tag 11 (Literal Data), 1-byte length 3, body "abc"
    let new_pkt = [0xC0 | 11, 3, b'a', b'b', b'c'];
    let parsed = parse_openpgp_packets(&new_pkt).unwrap();
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].tag, 11);
    assert_eq!(parsed[0].body, b"abc");

    // New-format partial body: 224 (2^0 = 1 byte) + 2 (2 bytes)
    let partial_pkt = [0xC0 | 11, 224, b'x', 2, b'y', b'z'];
    let parsed_partial = parse_openpgp_packets(&partial_pkt).unwrap();
    assert_eq!(parsed_partial[0].body, b"xyz");

    // Old-format tag 2 (Signature), length-type 0 (1-byte length), len 2
    let old_pkt = [0x80 | (2 << 2), 2, 0x04, 0x00];
    let parsed_old = parse_openpgp_packets(&old_pkt).unwrap();
    assert_eq!(parsed_old[0].tag, 2);
    assert_eq!(parsed_old[0].body, &[0x04, 0x00]);

    // Invalid header bit (MSB 0) must fail
    assert!(parse_openpgp_packets(&[0x40, 0x01, 0x00]).is_err());
    // Truncated body must fail
    assert!(parse_openpgp_packets(&[0xC0 | 11, 10, b'a', b'b']).is_err());
}

#[test]
fn openpgp_ed25519_detached_and_cleartext_roundtrip_and_tamper_rejection() {
    let seed = [0x42u8; 32];
    let (pub_armored, _) =
        export_openpgp_ed25519_public_key(&seed, "conformance@sorane.dev", 1_700_000_000).unwrap();
    let msg_str = "Hello OpenPGP Conformance\n- dashed line";
    let msg = msg_str.as_bytes();

    let (sig_armored, _) = sign_openpgp_ed25519_detached(msg, &seed, 1_700_000_001).unwrap();
    let ok = verify_openpgp_detached(msg, sig_armored.as_bytes(), Some(pub_armored.as_bytes()));
    assert!(ok.crypto_valid, "detached signature should verify: {ok:?}");

    let tampered = verify_openpgp_detached(
        b"Hello OpenPGP Tampered\n",
        sig_armored.as_bytes(),
        Some(pub_armored.as_bytes()),
    );
    assert!(!tampered.crypto_valid, "tampered message must not verify");

    let (clear, _) = sign_openpgp_ed25519_cleartext(msg_str, &seed, 1_700_000_002).unwrap();
    let parsed_clear = parse_cleartext_signed_message(clear.as_bytes()).unwrap();
    assert!(clear.contains("- - dashed line"));
    assert_eq!(parsed_clear.message_text, msg_str);
}
