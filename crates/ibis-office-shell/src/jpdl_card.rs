// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Japanese IC Driver's License (JPDL) APDU reader and TLV decoder.

use std::collections::BTreeMap;

use ibis_doc_model::{DriversLicenseClaims, base64url_encode};

use crate::jpki_card::{
    CardTransport, parse_ber_tlvs, read_binary_all, select_df, select_ef, transmit_auto, verify_pin,
};

pub const AID_JPDL_DF1: [u8; 16] = [
    0xA0, 0x00, 0x00, 0x02, 0x31, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];
pub const AID_JPDL_DF2: [u8; 16] = [
    0xA0, 0x00, 0x00, 0x02, 0x31, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

fn decode_jis(bytes: &[u8]) -> String {
    #[cfg(not(target_family = "wasm"))]
    {
        // The chip stores JIS X 0208 row/cell pairs. EUC-JP sets bit 7
        // on each of the two JIS bytes.
        let mut euc = Vec::with_capacity(bytes.len());
        let mut remaining = bytes;
        while let Some((&first, rest)) = remaining.split_first() {
            if let (0x21..=0x7e, [second @ 0x21..=0x7e, tail @ ..]) = (first, rest) {
                euc.extend([first | 0x80, second | 0x80]);
                remaining = tail;
            } else {
                euc.push(first);
                remaining = rest;
            }
        }
        let (value, _, errors) = encoding_rs::EUC_JP.decode(&euc);
        if errors { return String::new(); }
        value.trim_matches(['\0', ' ', '\u{3000}']).to_owned()
    }
    #[cfg(target_family = "wasm")]
    {
        String::from_utf8_lossy(bytes).trim_matches(['\0', ' ', '\u{3000}']).to_owned()
    }
}

fn ascii(bytes: &[u8]) -> String {
    std::str::from_utf8(bytes).unwrap_or("").trim_matches(['\0', ' ']).to_owned()
}

fn category_name(tag: u32) -> Option<&'static str> {
    match tag {
        0x22 => Some("二・小・原"),
        0x23 => Some("他"),
        0x24 => Some("二種"),
        0x25 => Some("大型"),
        0x26 => Some("普通"),
        0x27 => Some("大特"),
        0x28 => Some("大自二"),
        0x29 => Some("普自二"),
        0x2A => Some("小特"),
        0x2B => Some("原付"),
        0x2C => Some("け引"),
        0x2D => Some("大二"),
        0x2E => Some("普二"),
        0x2F => Some("大特二"),
        0x30 => Some("け引二"),
        0x31 => Some("中型"),
        0x32 => Some("中二"),
        0x33 => Some("準中型"),
        _ => None,
    }
}

/// Parses `DF1/EF01` (License Info) into `DriversLicenseClaims`.
pub fn parse_jpdl_ef01(claims: &mut DriversLicenseClaims, raw: &[u8]) {
    let mut conditions = Vec::new();
    let mut categories = BTreeMap::new();
    let tlvs = parse_ber_tlvs(raw);
    let fields = match tlvs.as_slice() {
        [container] if container.tag == 0x11 => parse_ber_tlvs(container.value),
        _ => tlvs,
    };
    for t in fields {
        let text = if matches!(t.tag, 0x12..=0x15 | 0x17 | 0x1A | 0x1C..=0x20) {
            decode_jis(t.value)
        } else {
            ascii(t.value)
        };
        match t.tag {
            0x12 => claims.name = Some(text),
            0x13 => claims.kana_name = Some(text),
            0x14 if !text.is_empty() => claims.alias_name = Some(text),
            0x15 if !text.is_empty() => claims.unified_kana_name = Some(text),
            0x16 => claims.birth_date = Some(text),
            0x17 => claims.address = Some(text),
            0x18 => claims.issue_date = Some(text),
            0x19 => claims.inquiry_number = Some(text),
            0x1A => claims.color_class = Some(text),
            0x1B => claims.expiry_date = Some(text),
            0x1C..=0x1F if !text.is_empty() => conditions.push(text),
            0x20 => claims.psc_name = Some(text),
            0x21 => claims.license_number = Some(text),
            tag => {
                if let Some(cat) = category_name(tag)
                    && !text.is_empty()
                    && !text.ends_with("000000")
                {
                    categories.insert(cat.to_string(), text);
                }
            }
        }
    }
    claims.conditions = conditions;
    claims.categories = categories;
}

/// Reads a Japanese IC Driver's License using PIN1 (4 digits) and optional PIN2 (4 digits).
pub fn read_drivers_license(
    transport: &mut dyn CardTransport,
    pin1: &str,
    pin2: Option<&str>,
) -> Result<DriversLicenseClaims, String> {
    let mut claims = DriversLicenseClaims::default();

    crate::jpki_card::validate_pin4(pin1)?;
    if let Some(pin) = pin2 {
        crate::jpki_card::validate_pin4(pin)?;
    }

    // Identify the licence application before sending a PIN to an IEF.
    select_df(transport, &AID_JPDL_DF1)?;
    let master = transmit_auto(transport, &[0, 0xA4, 0, 0x0C, 2, 0x3F, 0])?;
    crate::jpki_card::check_sw(&master, "SELECT MF")?;
    // Verify PIN1 on MF IEF 0001
    select_ef(transport, [0x00, 0x01])?;
    verify_pin(transport, pin1.as_bytes())?;

    // If PIN2 is provided, verify on MF IEF 0002 as well
    if let Some(p2) = pin2 {
        select_ef(transport, [0x00, 0x02])?;
        verify_pin(transport, p2.as_bytes())?;
    }

    // DF1: License info + optional Domicile + Electronic Signature
    select_df(transport, &AID_JPDL_DF1)?;
    select_ef(transport, [0x00, 0x01])?;
    let ef01 = read_binary_all(transport, 1024)?;
    parse_jpdl_ef01(&mut claims, &ef01);
    if claims.name.as_deref().is_none_or(str::is_empty)
        || claims.license_number.as_deref().is_none_or(|n| n.len() != 12 || !n.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err("The licence record lacks a valid name or licence number".into());
    }

    if pin2.is_some() {
        select_ef(transport, [0x00, 0x02])?;
        if let Ok(ef02) = read_binary_all(transport, 128) {
            for t in parse_ber_tlvs(&ef02) {
                if t.tag == 0x41 {
                    claims.registered_domicile = Some(decode_jis(t.value));
                }
            }
        }
    }

    if let Ok(ef07) = select_ef(transport, [0x00, 0x07]).and_then(|()| read_binary_all(transport, 1024))
        && !ef07.is_empty()
    {
        claims.electronic_signature_b64u = Some(base64url_encode(&ef07));
    }

    // DF2: Face Photo (requires PIN1 & PIN2)
    if pin2.is_some() {
        select_df(transport, &AID_JPDL_DF2)?;
        select_ef(transport, [0x00, 0x01])?;
        if let Ok(photo_raw) = read_binary_all(transport, 4096) {
            let photo_bytes = parse_ber_tlvs(&photo_raw)
                .into_iter()
                .find(|t| t.tag == 0x5F40 || t.tag == 0x5A)
                .map(|t| t.value.to_vec())
                .unwrap_or(photo_raw);
            if !photo_bytes.is_empty() {
                let media_type = if photo_bytes.starts_with(&[0xFF, 0xD8]) {
                    "image/jpeg"
                } else {
                    "image/jp2"
                };
                claims.face_photo_b64u = Some(base64url_encode(&photo_bytes));
                claims.face_photo_media_type = Some(media_type.to_string());
            }
        }
    }

    Ok(claims)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockJpdlCard {
        selected_df: Vec<u8>,
        selected_ef: [u8; 2],
        ef01: Vec<u8>,
        ef02: Vec<u8>,
        ef07: Vec<u8>,
        photo: Vec<u8>,
    }

    impl CardTransport for MockJpdlCard {
        fn transmit(&mut self, apdu: &[u8]) -> Result<Vec<u8>, String> {
            match (apdu[0], apdu[1], apdu[2], apdu[3]) {
                (0, 0xA4, 0, 0x0C) => {
                    self.selected_df.clear();
                    Ok(vec![0x90, 0])
                }
                (0x00, 0xA4, 0x04, 0x0C) => {
                    let lc = apdu[4] as usize;
                    self.selected_df = apdu[5..5 + lc].to_vec();
                    Ok(vec![0x90, 0x00])
                }
                (0x00, 0xA4, 0x02, 0x0C) => {
                    self.selected_ef = [apdu[5], apdu[6]];
                    Ok(vec![0x90, 0x00])
                }
                (0x00, 0x20, 0x00, 0x80) => Ok(vec![0x90, 0x00]),
                (0x00, 0xB0, p1, p2) => {
                    let offset = (((p1 & 0x7F) as usize) << 8) | (p2 as usize);
                    let le = if apdu[4] == 0 { 256 } else { apdu[4] as usize };
                    let file: &[u8] = if self.selected_df == AID_JPDL_DF1 {
                        match self.selected_ef {
                            [0x00, 0x01] => &self.ef01,
                            [0x00, 0x02] => &self.ef02,
                            [0x00, 0x07] => &self.ef07,
                            _ => return Ok(vec![0x6A, 0x82]),
                        }
                    } else if self.selected_df == AID_JPDL_DF2 {
                        &self.photo
                    } else {
                        return Ok(vec![0x6A, 0x82]);
                    };
                    if offset >= file.len() {
                        return Ok(vec![0x6B, 0x00]);
                    }
                    let end = (offset + le).min(file.len());
                    let mut out = file[offset..end].to_vec();
                    out.extend_from_slice(&[0x90, 0x00]);
                    Ok(out)
                }
                _ => Ok(vec![0x6D, 0x00]),
            }
        }
    }

    fn tlv(tag: u8, val: &[u8]) -> Vec<u8> {
        let mut out = vec![tag, val.len() as u8];
        out.extend_from_slice(val);
        out
    }

    #[test]
    fn mock_drivers_license_read_populates_claims() {
        let (name_sjis, _, _) = encoding_rs::EUC_JP.encode("運転 太郎");
        let (dom_sjis, _, _) = encoding_rs::EUC_JP.encode("東京都");
        let jis = |euc: &[u8]| euc.iter().map(|byte| byte & 0x7f).collect::<Vec<_>>();
        let mut ef01 = Vec::new();
        ef01.extend_from_slice(&tlv(0x12, &jis(&name_sjis)));
        ef01.extend_from_slice(&tlv(0x16, b"4020101"));
        let (color, _, _) = encoding_rs::EUC_JP.encode("優良");
        ef01.extend_from_slice(&tlv(0x1A, &jis(&color)));
        ef01.extend_from_slice(&tlv(0x1B, b"5100101"));
        ef01.extend_from_slice(&tlv(0x21, b"123456789012"));
        ef01.extend_from_slice(&tlv(0x26, b"4200101"));
        ef01.extend_from_slice(&tlv(0x25, b"5000000")); // not obtained

        let mut card = MockJpdlCard {
            selected_df: Vec::new(),
            selected_ef: [0, 0],
            ef01: tlv(0x11, &ef01),
            ef02: tlv(0x41, &jis(&dom_sjis)),
            ef07: vec![0xAA; 256],
            photo: b"\x00\x00\x00\x0CjP  ".to_vec(),
        };

        let claims = read_drivers_license(&mut card, "1234", Some("5678")).unwrap();
        assert_eq!(claims.name.as_deref(), Some("運転 太郎"));
        assert_eq!(claims.color_class.as_deref(), Some("優良"));
        assert_eq!(claims.license_number.as_deref(), Some("123456789012"));
        assert_eq!(claims.registered_domicile.as_deref(), Some("東京都"));
        assert_eq!(claims.categories.get("普通").map(String::as_str), Some("4200101"));
        assert!(!claims.categories.contains_key("大型"));
        assert!(claims.face_photo_b64u.is_some());
        assert!(claims.electronic_signature_b64u.is_some());
    }
}
