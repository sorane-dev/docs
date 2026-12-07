// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! My Number Card (JPKI-AP / Card-AP / Surface-AP) ISO 7816-4 APDU reader,
//! BER-TLV / ASN.1 parser, and native PC/SC transport (macOS / Windows / Linux).

use sorane_vc::{HolderPasskeyBindingPayload, HolderPasskeyBindingProof, MyNumberCardClaims, base64url_encode, rsa_public_jwk};

pub const AID_JPKI_AP: [u8; 10] = [0xD3, 0x92, 0xF0, 0x00, 0x26, 0x01, 0x00, 0x00, 0x00, 0x01];
pub const AID_CARD_AP: [u8; 10] = [0xD3, 0x92, 0x10, 0x00, 0x31, 0x00, 0x01, 0x01, 0x04, 0x08];
pub const AID_SURFACE_AP: [u8; 10] = [0xD3, 0x92, 0x10, 0x00, 0x31, 0x00, 0x01, 0x01, 0x04, 0x02];

/// Parsed ISO 7816-4 APDU response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApduResponse {
    pub data: Vec<u8>,
    pub sw1: u8,
    pub sw2: u8,
}

impl ApduResponse {
    pub fn sw(&self) -> u16 {
        ((self.sw1 as u16) << 8) | (self.sw2 as u16)
    }

    pub fn is_ok(&self) -> bool {
        self.sw() == 0x9000
    }
}

/// Abstract APDU transport (implemented by native PC/SC or mock readers in tests).
pub trait CardTransport {
    fn transmit(&mut self, apdu: &[u8]) -> Result<Vec<u8>, String>;
}

/// Transmits an APDU, automatically handling `61 XX` (GET RESPONSE) and `6C XX` (wrong Le).
pub fn transmit_auto(transport: &mut dyn CardTransport, apdu: &[u8]) -> Result<ApduResponse, String> {
    let mut raw = transport.transmit(apdu)?;
    if raw.len() < 2 {
        return Err("APDU response shorter than 2 bytes".into());
    }
    let mut sw1 = raw[raw.len() - 2];
    let mut sw2 = raw[raw.len() - 1];
    let mut data = raw[..raw.len() - 2].to_vec();

    if sw1 == 0x6C && apdu.len() == 5 {
        let mut retry = apdu.to_vec();
        let last = retry.len() - 1;
        retry[last] = sw2;
        raw = transport.transmit(&retry)?;
        if raw.len() < 2 {
            return Err("APDU retry response shorter than 2 bytes".into());
        }
        sw1 = raw[raw.len() - 2];
        sw2 = raw[raw.len() - 1];
        data = raw[..raw.len() - 2].to_vec();
    }

    let mut remaining = 128;
    while sw1 == 0x61 {
        if remaining == 0 {
            return Err("Too many GET RESPONSE continuations".into());
        }
        remaining -= 1;
        let le = sw2;
        let get_resp = [0x00, 0xC0, 0x00, 0x00, le];
        let next = transport.transmit(&get_resp)?;
        if next.len() < 2 {
            return Err("GET RESPONSE shorter than 2 bytes".into());
        }
        sw1 = next[next.len() - 2];
        sw2 = next[next.len() - 1];
        data.extend_from_slice(&next[..next.len() - 2]);
    }

    Ok(ApduResponse { data, sw1, sw2 })
}

pub(crate) fn check_sw(resp: &ApduResponse, context: &str) -> Result<(), String> {
    if resp.is_ok() {
        return Ok(());
    }
    if resp.sw1 == 0x63 && (resp.sw2 & 0xF0) == 0xC0 {
        let retries = resp.sw2 & 0x0F;
        return Err(format!("{context}: PIN verification failed (retries left: {retries})"));
    }
    Err(format!("{context}: APDU failed with SW={:04X}", resp.sw()))
}

pub fn select_df(transport: &mut dyn CardTransport, aid: &[u8]) -> Result<(), String> {
    check_sw(&select_df_response(transport, aid)?, "SELECT DF")
}

pub fn select_df_response(
    transport: &mut dyn CardTransport,
    aid: &[u8],
) -> Result<ApduResponse, String> {
    let mut apdu = Vec::with_capacity(5 + aid.len());
    apdu.extend_from_slice(&[0x00, 0xA4, 0x04, 0x0C, aid.len() as u8]);
    apdu.extend_from_slice(aid);
    transmit_auto(transport, &apdu)
}

pub fn select_ef(transport: &mut dyn CardTransport, fid: [u8; 2]) -> Result<(), String> {
    let apdu = [0x00, 0xA4, 0x02, 0x0C, 0x02, fid[0], fid[1]];
    let resp = transmit_auto(transport, &apdu)?;
    check_sw(&resp, &format!("SELECT EF {:02X}{:02X}", fid[0], fid[1]))
}

pub fn verify_pin(transport: &mut dyn CardTransport, pin: &[u8]) -> Result<(), String> {
    if pin.is_empty() || pin.len() > 255 {
        return Err("Invalid PIN length".into());
    }
    let mut apdu = Vec::with_capacity(5 + pin.len());
    apdu.extend_from_slice(&[0x00, 0x20, 0x00, 0x80, pin.len() as u8]);
    apdu.extend_from_slice(pin);
    #[cfg(not(target_family = "wasm"))]
    let apdu = zeroize::Zeroizing::new(apdu);
    let raw = transport.transmit(&apdu)?;
    let [.., sw1, sw2] = raw.as_slice() else {
        return Err("VERIFY response shorter than two bytes".into());
    };
    check_sw(&ApduResponse { data: Vec::new(), sw1: *sw1, sw2: *sw2 }, "VERIFY")
}

/// Reads an EF up to `max_bytes` using `READ BINARY` offset chaining.
pub fn read_binary_all(transport: &mut dyn CardTransport, max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut offset: usize = 0;

    while offset < max_bytes {
        let p1 = ((offset >> 8) & 0x7F) as u8;
        let p2 = (offset & 0xFF) as u8;
        let chunk = (max_bytes - offset).min(256);
        let le = if chunk == 256 { 0x00 } else { chunk as u8 };
        let apdu = [0x00, 0xB0, p1, p2, le];
        let resp = transmit_auto(transport, &apdu)?;
        match resp.sw() {
            0x9000 => {
                if resp.data.is_empty() {
                    break;
                }
                let got = resp.data.len();
                out.extend_from_slice(&resp.data);
                offset += got;
                if got < chunk {
                    break;
                }
            }
            0x6B00 | 0x6282 => {
                if !resp.data.is_empty() {
                    out.extend_from_slice(&resp.data);
                }
                break;
            }
            other => {
                return Err(format!("READ BINARY at offset {offset} failed with SW={other:04X}"));
            }
        }
    }
    Ok(out)
}

/// Computes the exact DER/BER-TLV total length from the first few bytes of a file, if valid.
fn tlv_total_len(data: &[u8]) -> Option<usize> {
    if data.len() < 2 {
        return None;
    }
    let mut i = 0usize;
    let first = data[i];
    i += 1;
    if (first & 0x1F) == 0x1F {
        while i < data.len() {
            let b = data[i];
            i += 1;
            if (b & 0x80) == 0 {
                break;
            }
        }
    }
    if i >= data.len() {
        return None;
    }
    let l0 = data[i];
    i += 1;
    let len = if (l0 & 0x80) == 0 {
        l0 as usize
    } else {
        let n = (l0 & 0x7F) as usize;
        if n == 0 || n > 4 || i + n > data.len() {
            return None;
        }
        let mut val = 0usize;
        for &b in &data[i..i + n] {
            val = (val << 8) | (b as usize);
        }
        i += n;
        val
    };
    Some(i + len)
}

pub(crate) fn read_tlv_ef(transport: &mut dyn CardTransport, fid: [u8; 2], max_bytes: usize) -> Result<Vec<u8>, String> {
    select_ef(transport, fid)?;
    let head = read_binary_all(transport, 16.min(max_bytes))?;
    if head.is_empty() {
        return Ok(head);
    }
    let target = tlv_total_len(&head).unwrap_or(max_bytes).min(max_bytes);
    if target <= head.len() {
        return Ok(head[..target].to_vec());
    }
    let mut full = head;
    let mut offset = full.len();
    while offset < target {
        let p1 = ((offset >> 8) & 0x7F) as u8;
        let p2 = (offset & 0xFF) as u8;
        let chunk = (target - offset).min(256);
        let le = if chunk == 256 { 0x00 } else { chunk as u8 };
        let resp = transmit_auto(transport, &[0x00, 0xB0, p1, p2, le])?;
        if resp.sw() == 0x9000 || resp.sw() == 0x6282 {
            if resp.data.is_empty() {
                break;
            }
            let take = resp.data.len().min(target - offset);
            full.extend_from_slice(&resp.data[..take]);
            offset += take;
            if resp.sw() == 0x6282 || resp.data.len() < chunk {
                break;
            }
        } else if resp.sw() == 0x6B00 {
            break;
        } else {
            return Err(format!("READ BINARY EF {:02X}{:02X} failed: SW={:04X}", fid[0], fid[1], resp.sw()));
        }
    }
    Ok(full)
}

// ---------------------------------------------------------------------------
// BER-TLV Parser & Card-AP / Surface-AP Decoders
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub(crate) struct BerTlv<'a> {
    pub(crate) tag: u32,
    pub(crate) value: &'a [u8],
}

pub(crate) fn parse_ber_tlvs(mut data: &[u8]) -> Vec<BerTlv<'_>> {
    let mut out = Vec::new();
    while !data.is_empty() {
        if data[0] == 0x00 {
            data = &data[1..];
            continue;
        }
        let first = data[0];
        let mut tag = first as u32;
        let mut idx = 1usize;
        if (first & 0x1F) == 0x1F {
            while idx < data.len() {
                let b = data[idx];
                tag = (tag << 8) | (b as u32);
                idx += 1;
                if (b & 0x80) == 0 {
                    break;
                }
            }
        }
        if idx >= data.len() {
            break;
        }
        let l0 = data[idx];
        idx += 1;
        let len = if (l0 & 0x80) == 0 {
            l0 as usize
        } else {
            let n = (l0 & 0x7F) as usize;
            if n == 0 || n > 4 || idx + n > data.len() {
                break;
            }
            let mut val = 0usize;
            for &b in &data[idx..idx + n] {
                val = (val << 8) | (b as usize);
            }
            idx += n;
            val
        };
        if idx + len > data.len() {
            break;
        }
        out.push(BerTlv {
            tag,
            value: &data[idx..idx + len],
        });
        data = &data[idx + len..];
    }
    out
}

/// Parses Card-AP `EF 0001` (My Number 12 digits).
pub fn parse_my_number_ef(raw: &[u8]) -> Result<String, String> {
    fn number(bytes: &[u8]) -> Option<&str> {
        std::str::from_utf8(bytes).ok().filter(|value| {
            value.len() == 12 && value.bytes().all(|byte| byte.is_ascii_digit())
        })
    }
    if let Some(value) = number(raw) {
        return Ok(value.to_owned());
    }
    let records = parse_ber_tlvs(raw);
    let elements = match records.as_slice() {
        [container] if matches!(container.tag, 0xFF10 | 0x10) => parse_ber_tlvs(container.value),
        _ => records,
    };
    let mut candidates = elements.iter()
        .filter(|item| matches!(item.tag, 0xDF11 | 0x01))
        .filter_map(|item| number(item.value));
    match (candidates.next(), candidates.next()) {
        (Some(value), None) => Ok(value.to_owned()),
        _ => Err("EF 0001 does not contain a single 12-digit My Number".into()),
    }
}

/// Basic 4 Info extracted from Card-AP `EF 0002`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Basic4Info {
    pub name: String,
    pub address: String,
    pub birth_date: String,
    pub gender: String,
}

/// Parses Card-AP `EF 0002` (ASN.1 / BER-TLV Basic 4 Info).
pub fn parse_basic_4_info_ef(raw: &[u8]) -> Result<Basic4Info, String> {
    let outer = parse_ber_tlvs(raw);
    let container = outer
        .iter()
        .find(|t| matches!(t.tag, 0xFF20 | 0x20 | 0x30))
        .map(|t| parse_ber_tlvs(t.value))
        .unwrap_or(outer);

    let mut name = None;
    let mut address = None;
    let mut birth_date = None;
    let mut gender = None;

    for t in container {
        let text = std::str::from_utf8(t.value).unwrap_or("").trim().to_string();
        match t.tag {
            0xDF22 => name = Some(text),
            0xDF23 => address = Some(text),
            0xDF24 => birth_date = text.get(..8).filter(|s| s.bytes().all(|b| b.is_ascii_digit())).map(str::to_owned),
            0xDF25 => gender = match t.value.first() {
                Some(b'1' | 1) => Some("1".into()),
                Some(b'2' | 2) => Some("2".into()),
                Some(b'9' | 9) => Some("9".into()),
                _ => None,
            },
            _ => {}
        }
    }

    Ok(Basic4Info {
        name: name.filter(|s| !s.is_empty()).ok_or("Basic 4 Info missing name")?,
        address: address.filter(|s| !s.is_empty()).ok_or("Basic 4 Info missing address")?,
        birth_date: birth_date.ok_or("Basic 4 Info missing birth date")?,
        gender: gender.unwrap_or_default(),
    })
}

fn surface_entries(ef0002: &[u8]) -> Vec<BerTlv<'_>> {
    let outer = parse_ber_tlvs(ef0002);
    outer
        .iter()
        .find(|t| t.tag == 0xFF20)
        .map(|t| parse_ber_tlvs(t.value))
        .unwrap_or(outer)
}

fn populate_surface_photo(claims: &mut MyNumberCardClaims, photo: &[u8]) {
    let media_type = if photo.starts_with(&[0xFF, 0xD8]) {
        "image/jpeg"
    } else {
        "image/jp2"
    };
    claims.face_photo_b64u = Some(base64url_encode(photo));
    claims.face_photo_media_type = Some(media_type.to_string());
}

/// Parses Surface-AP `EF 0002` (`FF20` container) into `MyNumberCardClaims` fields.
pub fn populate_surface_claims(claims: &mut MyNumberCardClaims, ef0002: &[u8]) {
    for t in surface_entries(ef0002) {
        match t.tag {
            0xDF22 if claims.birth_date.is_none() => {
                claims.birth_date = Some(String::from_utf8_lossy(t.value).trim().to_string());
            }
            0xDF23 if claims.gender.is_none() => {
                claims.gender = Some(String::from_utf8_lossy(t.value).trim().to_string());
            }
            0xDF24 => {
                let key_tlvs = parse_ber_tlvs(t.value);
                let exp = key_tlvs.iter().find(|k| k.tag == 0x90).map(|k| k.value);
                let mod_bytes = key_tlvs.iter().find(|k| k.tag == 0x91).map(|k| k.value);
                if let (Some(e), Some(n)) = (exp, mod_bytes) {
                    claims.surface_public_key_jwk = Some(rsa_public_jwk(n, e));
                }
            }
            0xDF25 => {
                claims.name_image_b64u = Some(base64url_encode(t.value));
            }
            0xDF26 => {
                claims.address_image_b64u = Some(base64url_encode(t.value));
            }
            0xDF27 => populate_surface_photo(claims, t.value),
            0xDF28 => {
                claims.surface_signature_b64u = Some(base64url_encode(t.value));
            }
            0xDF29 => {
                claims.surface_expiration = Some(String::from_utf8_lossy(t.value).trim().to_string());
            }
            0xDF2A => {
                claims.surface_additional_code =
                    Some(String::from_utf8_lossy(t.value).trim().to_string());
            }
            _ => {}
        }
    }
}

/// Read the JPKI signature certificate and its issuer certificate without verifying a PIN.
pub fn read_jpki_sign_certificates(
    transport: &mut dyn CardTransport,
) -> Result<(Vec<u8>, Option<Vec<u8>>), String> {
    select_df(transport, &AID_JPKI_AP)?;
    let sign_cert = read_tlv_ef(transport, [0x00, 0x01], 8192)?;
    let sign_ca = read_tlv_ef(transport, [0x00, 0x02], 8192).ok();
    Ok((sign_cert, sign_ca))
}

/// Signs `digest_info` (51-byte SHA-256 DigestInfo) using JPKI-AP's Signature Private Key
/// (`EF 001B` Sign PIN -> `EF 0017` Sign Key -> `80 2A 00 80`), also returning `EF 0001`
/// (Signature Certificate DER) and `EF 0002` (Sign CA Certificate DER).
pub fn sign_with_jpki_sign_key(
    transport: &mut dyn CardTransport,
    sign_pin: &str,
    digest_info: &[u8],
) -> Result<(Vec<u8>, Vec<u8>, Option<Vec<u8>>), String> {
    select_df(transport, &AID_JPKI_AP)?;
    select_ef(transport, [0x00, 0x1B])?;
    verify_pin(transport, sign_pin.as_bytes())?;

    let sign_cert = read_tlv_ef(transport, [0x00, 0x01], 8192)?;
    let sign_ca_cert = read_tlv_ef(transport, [0x00, 0x02], 8192).ok();

    select_ef(transport, [0x00, 0x17])?;
    let mut apdu = Vec::with_capacity(6 + digest_info.len());
    apdu.extend_from_slice(&[0x80, 0x2A, 0x00, 0x80, digest_info.len() as u8]);
    apdu.extend_from_slice(digest_info);
    apdu.push(0x00);

    let resp = transmit_auto(transport, &apdu)?;
    check_sw(&resp, "JPKI COMPUTE DIGITAL SIGNATURE")?;
    Ok((resp.data, sign_cert, sign_ca_cert))
}

pub fn validate_pin4(pin: &str) -> Result<(), String> {
    if pin.len() != 4 || !pin.bytes().all(|b| b.is_ascii_digit()) {
        return Err("The card PIN must be four ASCII digits".into());
    }
    Ok(())
}

// The Card-AP supports READ BINARY by short EF identifier. Offset-based
// reads continue on that EF, including the remainder of a long address.
fn read_card_ap_ef(transport: &mut dyn CardTransport, id: u8) -> Result<Vec<u8>, String> {
    let first = transmit_auto(transport, &[0, 0xB0, 0x80 | id, 0, 0])?;
    let mut sw = first.sw();
    if matches!(sw, 0x6A82 | 0x6A86 | 0x6B00) {
        select_ef(transport, [0, id])?;
        return read_binary_all(transport, 8192);
    }
    let mut last_size = first.data.len();
    let mut data = first.data;
    while sw == 0x9000 && last_size == 256 && data.len() < 8192 {
        let offset = (data.len() as u16).to_be_bytes();
        let response = transmit_auto(transport, &[0, 0xB0, offset[0], offset[1], 0])?;
        sw = response.sw();
        last_size = response.data.len();
        data.extend_from_slice(&response.data);
    }
    match sw {
        0x9000 | 0x6282 if last_size < 256 && !data.is_empty() => Ok(data),
        0x6B00 if !data.is_empty() => Ok(data),
        _ => Err(format!("Card-AP READ BINARY EF {id:02X}: SW={sw:04X}")),
    }
}

#[cfg(not(target_family = "wasm"))]
pub enum MyNumberPortrait<'a> {
    None,
    UseMyNumber,
    CodeB(&'a str),
}

#[cfg(not(target_family = "wasm"))]
pub fn read_mynumber_attributes(
    transport: &mut dyn CardTransport,
    pin: &str,
    retain_number: bool,
    portrait: MyNumberPortrait<'_>,
) -> Result<MyNumberCardClaims, String> {
    validate_pin4(pin)?;
    if let MyNumberPortrait::CodeB(code) = portrait {
        validate_surface_code_b(code)?;
    }
    select_df(transport, &AID_CARD_AP)?;
    select_ef(transport, [0, 0x11])?;
    verify_pin(transport, pin.as_bytes())?;
    let info = parse_basic_4_info_ef(&read_card_ap_ef(transport, 2)?)?;
    let mut claims = MyNumberCardClaims {
        name: Some(info.name),
        address: Some(info.address),
        birth_date: Some(info.birth_date),
        gender: (!info.gender.is_empty()).then_some(info.gender),
        ..Default::default()
    };
    let mut number = if retain_number || matches!(portrait, MyNumberPortrait::UseMyNumber) {
        let raw = zeroize::Zeroizing::new(read_card_ap_ef(transport, 1)?);
        Some(zeroize::Zeroizing::new(parse_my_number_ef(&raw)?))
    } else {
        None
    };
    let access = match portrait {
        MyNumberPortrait::None => None,
        MyNumberPortrait::UseMyNumber => Some((
            0x13,
            number.as_ref().ok_or("Missing My Number for the portrait")?.as_bytes(),
        )),
        MyNumberPortrait::CodeB(code) => Some((0x12, code.as_bytes())),
    };
    if let Some((reference, password)) = access {
        select_df(transport, &AID_SURFACE_AP)?;
        select_ef(transport, [0, reference])?;
        verify_pin(transport, password)?;
        let raw = zeroize::Zeroizing::new(read_tlv_ef(transport, [0, 2], 16384)?);
        let photo = surface_entries(&raw)
            .into_iter()
            .find(|field| field.tag == 0xDF27 && !field.value.is_empty())
            .ok_or("The card surface data did not contain a face image")?;
        populate_surface_photo(&mut claims, photo.value);
    }
    if retain_number {
        claims.my_number = number.as_mut().map(|number| std::mem::take(&mut **number));
    }
    Ok(claims)
}

#[cfg(not(target_family = "wasm"))]
pub fn validate_surface_code_b(code: &str) -> Result<(), String> {
    if code.len() != 14 || !code.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("Enter all 14 digits of My Number Card verification code B".into());
    }
    Ok(())
}

/// Reads all available My Number Card data (JPKI certs, Card-AP 4-info & My Number,
/// Surface-AP photo & public key/signature/CV cert) and optionally signs a
/// `HolderPasskeyBindingPayload` with the JPKI Signature Certificate.
pub fn read_mynumber_card(
    transport: &mut dyn CardTransport,
    input_pin_4: Option<&str>,
    read_surface: bool,
    sign_pin: Option<&str>,
    binding_payload: Option<HolderPasskeyBindingPayload>,
) -> Result<MyNumberCardClaims, String> {
    let mut claims = MyNumberCardClaims::default();

    // 1. JPKI-AP public certs (no PIN needed for auth cert)
    select_df(transport, &AID_JPKI_AP)?;
    if let Ok(auth_cert) = read_tlv_ef(transport, [0x00, 0x0A], 8192) {
        claims.jpki_auth_cert_b64u = Some(base64url_encode(&auth_cert));
    }
    if let Ok(auth_ca) = read_tlv_ef(transport, [0x00, 0x0B], 8192) {
        claims.jpki_auth_ca_cert_b64u = Some(base64url_encode(&auth_ca));
    }
    if let Ok(sign_cert) = read_tlv_ef(transport, [0x00, 0x01], 8192) {
        claims.jpki_sign_cert_b64u = Some(base64url_encode(&sign_cert));
    }
    if let Ok(sign_ca) = read_tlv_ef(transport, [0x00, 0x02], 8192) {
        claims.jpki_sign_ca_cert_b64u = Some(base64url_encode(&sign_ca));
    }

    // 2. Card-AP (4-digit PIN -> My Number + Basic 4 Info)
    if let Some(pin4) = input_pin_4 {
        select_df(transport, &AID_CARD_AP)?;
        select_ef(transport, [0x00, 0x11])?;
        verify_pin(transport, pin4.as_bytes())?;

        let mynum_raw = read_tlv_ef(transport, [0x00, 0x01], 64)?;
        let mynum = parse_my_number_ef(&mynum_raw)?;
        claims.my_number = Some(mynum.clone());

        let attrs_raw = read_tlv_ef(transport, [0x00, 0x02], 512)?;
        let info = parse_basic_4_info_ef(&attrs_raw)?;
        claims.name = Some(info.name);
        claims.address = Some(info.address);
        claims.birth_date = Some(info.birth_date);
        claims.gender = Some(info.gender);

        // 3. Surface-AP (12-digit My Number -> Face photo, surface public key & signature)
        if read_surface {
            select_df(transport, &AID_SURFACE_AP)?;
            select_ef(transport, [0x00, 0x13])?;
            verify_pin(transport, mynum.as_bytes())?;

            let ef0002 = read_tlv_ef(transport, [0x00, 0x02], 16384)?;
            populate_surface_claims(&mut claims, &ef0002);

            if let Ok(ef0003) = read_tlv_ef(transport, [0x00, 0x03], 1024) {
                claims.surface_issuer_info_b64u = Some(base64url_encode(&ef0003));
            }
            if let Ok(ef0004) = read_tlv_ef(transport, [0x00, 0x04], 2048) {
                claims.surface_cv_cert_b64u = Some(base64url_encode(&ef0004));
            }
        }
    }

    // 4. Optional Passkey + Holder Binding Proof signed by JPKI Sign Key
    if let (Some(pin), Some(payload)) = (sign_pin, binding_payload) {
        let digest_info = payload.digest_info_for_jpki_sign();
        let (sig, sign_cert, sign_ca) = sign_with_jpki_sign_key(transport, pin, &digest_info)?;
        let sign_cert_b64u = base64url_encode(&sign_cert);
        let sign_ca_b64u = sign_ca.map(|c| base64url_encode(&c));
        if claims.jpki_sign_cert_b64u.is_none() {
            claims.jpki_sign_cert_b64u = Some(sign_cert_b64u.clone());
        }
        if claims.jpki_sign_ca_cert_b64u.is_none() {
            claims.jpki_sign_ca_cert_b64u = sign_ca_b64u.clone();
        }
        claims.holder_binding_proof = Some(HolderPasskeyBindingProof {
            payload,
            signature_rs256_b64u: base64url_encode(&sig),
            sign_cert_der_b64u: sign_cert_b64u,
            sign_ca_cert_der_b64u: sign_ca_b64u,
        });
    }

    Ok(claims)
}

// ---------------------------------------------------------------------------
// Native PC/SC Transport (macOS PCSC.framework / Windows winscard / Linux dlopen)
// ---------------------------------------------------------------------------

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub mod pcsc_native {
    use std::ffi::{CStr, CString, c_char};
    use super::CardTransport;

    #[cfg(target_os = "macos")]
    mod sys {
        use super::*;
        use std::ffi::c_void;
        pub type SCardContext = u32;
        pub type SCardHandle = u32;
        pub type DWord = u32;
        pub type Long = i32;
        pub const SCARD_SCOPE_SYSTEM: DWord = 2;
        pub const SCARD_SHARE_EXCLUSIVE: DWord = 1;
        pub const SCARD_PROTOCOL_T0: DWord = 1;
        pub const SCARD_PROTOCOL_T1: DWord = 2;
        pub const SCARD_RESET_CARD: DWord = 1;
        pub const SCARD_SPECIFIC: DWord = 0x0040;
        pub const SCARD_E_NO_SMARTCARD: Long = 0x8010_000C_u32 as Long;

        #[repr(C)]
        pub struct SCardIoRequest {
            pub protocol: u32,
            pub pci_length: u32,
        }

        #[link(name = "PCSC", kind = "framework")]
        unsafe extern "C" {
            pub static g_rgSCardT0Pci: SCardIoRequest;
            pub static g_rgSCardT1Pci: SCardIoRequest;
            pub fn SCardEstablishContext(
                scope: DWord,
                reserved1: *const c_void,
                reserved2: *const c_void,
                context: *mut SCardContext,
            ) -> Long;
            pub fn SCardReleaseContext(context: SCardContext) -> Long;
            pub fn SCardListReaders(
                context: SCardContext,
                groups: *const c_char,
                readers: *mut c_char,
                pcch_readers: *mut DWord,
            ) -> Long;
            pub fn SCardConnect(
                context: SCardContext,
                reader: *const c_char,
                share_mode: DWord,
                preferred_protocols: DWord,
                card: *mut SCardHandle,
                active_protocol: *mut DWord,
            ) -> Long;
            pub fn SCardDisconnect(card: SCardHandle, disposition: DWord) -> Long;
            pub fn SCardStatus(
                card: SCardHandle,
                reader: *mut c_char,
                reader_len: *mut DWord,
                state: *mut DWord,
                protocol: *mut DWord,
                atr: *mut u8,
                atr_len: *mut DWord,
            ) -> Long;
            pub fn SCardTransmit(
                card: SCardHandle,
                send_pci: *const SCardIoRequest,
                send_buf: *const u8,
                send_len: DWord,
                recv_pci: *mut SCardIoRequest,
                recv_buf: *mut u8,
                recv_len: *mut DWord,
            ) -> Long;
        }
    }

    #[cfg(target_os = "windows")]
    mod sys {
        use super::*;
        use std::ffi::c_void;
        pub type SCardContext = usize;
        pub type SCardHandle = usize;
        pub type DWord = u32;
        pub type Long = i32;
        pub const SCARD_SCOPE_SYSTEM: DWord = 2;
        pub const SCARD_SHARE_EXCLUSIVE: DWord = 1;
        pub const SCARD_PROTOCOL_T0: DWord = 1;
        pub const SCARD_PROTOCOL_T1: DWord = 2;
        pub const SCARD_RESET_CARD: DWord = 1;

        #[repr(C)]
        pub struct SCardIoRequest {
            pub protocol: u32,
            pub pci_length: u32,
        }

        #[link(name = "winscard")]
        unsafe extern "C" {
            pub static g_rgSCardT0Pci: SCardIoRequest;
            pub static g_rgSCardT1Pci: SCardIoRequest;
            pub fn SCardEstablishContext(
                scope: DWord,
                reserved1: *const c_void,
                reserved2: *const c_void,
                context: *mut SCardContext,
            ) -> Long;
            pub fn SCardReleaseContext(context: SCardContext) -> Long;
            #[link_name = "SCardListReadersA"]
            pub fn SCardListReaders(
                context: SCardContext,
                groups: *const c_char,
                readers: *mut c_char,
                pcch_readers: *mut DWord,
            ) -> Long;
            #[link_name = "SCardConnectA"]
            pub fn SCardConnect(
                context: SCardContext,
                reader: *const c_char,
                share_mode: DWord,
                preferred_protocols: DWord,
                card: *mut SCardHandle,
                active_protocol: *mut DWord,
            ) -> Long;
            pub fn SCardDisconnect(card: SCardHandle, disposition: DWord) -> Long;
            pub fn SCardTransmit(
                card: SCardHandle,
                send_pci: *const SCardIoRequest,
                send_buf: *const u8,
                send_len: DWord,
                recv_pci: *mut SCardIoRequest,
                recv_buf: *mut u8,
                recv_len: *mut DWord,
            ) -> Long;
        }
    }

    #[cfg(target_os = "linux")]
    #[path = "linux.rs"]
    mod sys;

    pub struct PcscCardTransport {
        ctx: sys::SCardContext,
        card: sys::SCardHandle,
        protocol: sys::DWord,
    }

    impl PcscCardTransport {
        pub fn list_readers() -> Result<Vec<String>, String> {
            unsafe {
                let mut ctx: sys::SCardContext = 0;
                let rc = sys::SCardEstablishContext(
                    sys::SCARD_SCOPE_SYSTEM,
                    std::ptr::null(),
                    std::ptr::null(),
                    &mut ctx,
                );
                if rc != 0 {
                    return Err(format!("SCardEstablishContext failed: 0x{rc:08X}"));
                }
                let mut len: sys::DWord = 0;
                let rc2 = sys::SCardListReaders(ctx, std::ptr::null(), std::ptr::null_mut(), &mut len);
                if rc2 != 0 || len == 0 {
                    sys::SCardReleaseContext(ctx);
                    return Ok(Vec::new());
                }
                let mut buf = vec![0u8; len as usize];
                let rc3 = sys::SCardListReaders(
                    ctx,
                    std::ptr::null(),
                    buf.as_mut_ptr() as *mut c_char,
                    &mut len,
                );
                sys::SCardReleaseContext(ctx);
                if rc3 != 0 {
                    return Err(format!("SCardListReaders failed: 0x{rc3:08X}"));
                }
                buf.truncate(len as usize);
                Ok(buf.split(|&b| b == 0).take_while(|name| !name.is_empty())
                    .map(|name| String::from_utf8_lossy(name).into_owned()).collect())
            }
        }

        pub fn connect(reader_name: Option<&str>) -> Result<Self, String> {
            let target = match reader_name {
                Some(r) => r.to_string(),
                None => Self::list_readers()?
                    .into_iter()
                    .next()
                    .ok_or_else(|| "No PC/SC smart card readers found".to_string())?,
            };
            let c_reader = CString::new(target).map_err(|_| "Invalid reader name".to_string())?;
            Self::connect_named(&c_reader)
                .map_err(|(operation, rc)| format!("{operation} failed: 0x{rc:08X}"))
        }

        /// Connect to the named reader, returning `None` when it has no card.
        #[cfg(target_os = "macos")]
        pub fn connect_if_present(reader: &str) -> Result<Option<Self>, String> {
            let reader = CString::new(reader).map_err(|_| "Invalid reader name".to_string())?;
            match Self::connect_named(&reader) {
                Ok(card) => Ok(Some(card)),
                Err(("SCardConnect", sys::SCARD_E_NO_SMARTCARD)) => Ok(None),
                Err((operation, rc)) => Err(format!("{operation} failed: 0x{rc:08X}")),
            }
        }

        /// Check whether the connected card session is still active.
        #[cfg(target_os = "macos")]
        pub fn is_present(&self) -> bool {
            let mut reader = [0; 256];
            let mut reader_len = reader.len() as sys::DWord;
            let mut state = 0;
            let mut protocol = 0;
            let mut atr = [0; 64];
            let mut atr_len = atr.len() as sys::DWord;
            let rc = unsafe {
                sys::SCardStatus(
                    self.card,
                    reader.as_mut_ptr(),
                    &mut reader_len,
                    &mut state,
                    &mut protocol,
                    atr.as_mut_ptr(),
                    &mut atr_len,
                )
            };
            rc == 0 && state & sys::SCARD_SPECIFIC != 0 && protocol == self.protocol
        }

        fn connect_named(c_reader: &CStr) -> Result<Self, (&'static str, sys::Long)> {
            unsafe {
                let mut ctx: sys::SCardContext = 0;
                let rc = sys::SCardEstablishContext(
                    sys::SCARD_SCOPE_SYSTEM,
                    std::ptr::null(),
                    std::ptr::null(),
                    &mut ctx,
                );
                if rc != 0 {
                    return Err(("SCardEstablishContext", rc));
                }
                let mut card: sys::SCardHandle = 0;
                let mut proto: sys::DWord = 0;
                let rc2 = sys::SCardConnect(
                    ctx,
                    c_reader.as_ptr(),
                    sys::SCARD_SHARE_EXCLUSIVE,
                    sys::SCARD_PROTOCOL_T0 | sys::SCARD_PROTOCOL_T1,
                    &mut card,
                    &mut proto,
                );
                if rc2 != 0 {
                    sys::SCardReleaseContext(ctx);
                    return Err(("SCardConnect", rc2));
                }
                Ok(Self {
                    ctx,
                    card,
                    protocol: proto,
                })
            }
        }
    }

    impl CardTransport for PcscCardTransport {
        fn transmit(&mut self, apdu: &[u8]) -> Result<Vec<u8>, String> {
            unsafe {
                let pci = if self.protocol == sys::SCARD_PROTOCOL_T0 {
                    &raw const sys::g_rgSCardT0Pci
                } else {
                    &raw const sys::g_rgSCardT1Pci
                };
                let mut recv = vec![0u8; 65538];
                let mut recv_len = recv.len() as sys::DWord;
                let rc = sys::SCardTransmit(
                    self.card,
                    pci,
                    apdu.as_ptr(),
                    apdu.len() as sys::DWord,
                    std::ptr::null_mut(),
                    recv.as_mut_ptr(),
                    &mut recv_len,
                );
                if rc != 0 {
                    return Err(format!("SCardTransmit failed: 0x{rc:08X}"));
                }
                recv.truncate(recv_len as usize);
                Ok(recv)
            }
        }
    }

    impl Drop for PcscCardTransport {
        fn drop(&mut self) {
            unsafe {
                sys::SCardDisconnect(self.card, sys::SCARD_RESET_CARD);
                sys::SCardReleaseContext(self.ctx);
            }
        }
    }


}

// ---------------------------------------------------------------------------
// Mobile NFC Transports (iOS CoreNFC / Android IsoDep)
// ---------------------------------------------------------------------------

#[cfg(target_os = "ios")]
pub mod mobile_nfc {
    use super::CardTransport;

    pub struct IosNfcCardTransport {
        error_on_close: Option<String>,
    }

    impl IosNfcCardTransport {
        pub fn is_available() -> bool {
            gpui_ios::nfc_is_available()
        }

        pub fn connect(alert_msg: Option<&str>) -> Result<Self, String> {
            gpui_ios::nfc_wait_for_tag(alert_msg)?;
            Ok(Self {
                error_on_close: None,
            })
        }

        pub fn set_close_error(&mut self, msg: impl Into<String>) {
            self.error_on_close = Some(msg.into());
        }
    }

    impl CardTransport for IosNfcCardTransport {
        fn transmit(&mut self, apdu: &[u8]) -> Result<Vec<u8>, String> {
            gpui_ios::nfc_transceive(apdu)
        }
    }

    impl Drop for IosNfcCardTransport {
        fn drop(&mut self) {
            gpui_ios::nfc_close(self.error_on_close.as_deref());
        }
    }
}

#[cfg(target_os = "android")]
pub mod mobile_nfc {
    use super::CardTransport;

    pub struct AndroidNfcCardTransport;

    impl AndroidNfcCardTransport {
        pub fn is_available() -> bool {
            gpui_android::nfc_is_available()
        }

        pub fn connect(timeout_ms: i32) -> Result<Self, String> {
            gpui_android::nfc_wait_for_tag(timeout_ms)?;
            Ok(Self)
        }
    }

    impl CardTransport for AndroidNfcCardTransport {
        fn transmit(&mut self, apdu: &[u8]) -> Result<Vec<u8>, String> {
            gpui_android::nfc_transceive(apdu)
        }
    }

    impl Drop for AndroidNfcCardTransport {
        fn drop(&mut self) {
            gpui_android::nfc_close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sorane_vc::{Es256KeyPair, sha256_digest_info};

    struct MockCard {
        selected_df: Vec<u8>,
        selected_ef: [u8; 2],
        pin_verified: bool,
        my_number: Vec<u8>,
        basic_4: Vec<u8>,
        surface_ef0002: Vec<u8>,
        sign_cert: Vec<u8>,
        fake_sig: Vec<u8>,
    }

    impl CardTransport for MockCard {
        fn transmit(&mut self, apdu: &[u8]) -> Result<Vec<u8>, String> {
            if apdu.len() < 4 {
                return Ok(vec![0x67, 0x00]);
            }
            let (cla, ins, p1, p2) = (apdu[0], apdu[1], apdu[2], apdu[3]);
            match (cla, ins, p1, p2) {
                (0x00, 0xA4, 0x04, 0x0C) => {
                    let lc = apdu[4] as usize;
                    self.selected_df = apdu[5..5 + lc].to_vec();
                    self.pin_verified = false;
                    Ok(vec![0x90, 0x00])
                }
                (0x00, 0xA4, 0x02, 0x0C) => {
                    self.selected_ef = [apdu[5], apdu[6]];
                    Ok(vec![0x90, 0x00])
                }
                (0x00, 0x20, 0x00, 0x80) => {
                    self.pin_verified = true;
                    Ok(vec![0x90, 0x00])
                }
                (0x00, 0xB0, p1, p2, ) => {
                    let offset = (((p1 & 0x7F) as usize) << 8) | (p2 as usize);
                    let le = if apdu[4] == 0 { 256 } else { apdu[4] as usize };
                    let file: &[u8] = if self.selected_df == AID_CARD_AP {
                        if self.selected_ef == [0x00, 0x01] {
                            &self.my_number
                        } else {
                            &self.basic_4
                        }
                    } else if self.selected_df == AID_SURFACE_AP {
                        &self.surface_ef0002
                    } else if self.selected_df == AID_JPKI_AP && self.selected_ef == [0x00, 0x01] {
                        &self.sign_cert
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
                (0x80, 0x2A, 0x00, 0x80) => {
                    let mut out = self.fake_sig.clone();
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

    fn tlv2(tag1: u8, tag2: u8, val: &[u8]) -> Vec<u8> {
        let mut out = vec![tag1, tag2, val.len() as u8];
        out.extend_from_slice(val);
        out
    }

    #[test]
    fn mock_mynumber_card_read_and_binding_sign_populates_all_claims() {
        let mut basic_inner = Vec::new();
        basic_inner.extend_from_slice(&tlv2(0xDF, 0x22, "山田 太郎".as_bytes()));
        basic_inner.extend_from_slice(&tlv2(0xDF, 0x23, "東京都千代田区1-1".as_bytes()));
        basic_inner.extend_from_slice(&tlv2(0xDF, 0x24, b"19900101"));
        basic_inner.extend_from_slice(&tlv2(0xDF, 0x25, b"1"));
        let basic_4 = tlv(0x20, &basic_inner);

        let mut df24 = Vec::new();
        df24.extend_from_slice(&tlv(0x90, &[0x01, 0x00, 0x01]));
        df24.extend_from_slice(&tlv(0x91, &[0xAB; 8]));
        let mut surf_inner = Vec::new();
        surf_inner.extend_from_slice(&tlv2(0xDF, 0x24, &df24));
        surf_inner.extend_from_slice(&tlv2(0xDF, 0x27, b"\x00\x00\x00\x0CjP  "));
        surf_inner.extend_from_slice(&tlv2(0xDF, 0x28, &[0xCD; 8]));
        let surface_ef0002 = tlv2(0xFF, 0x20, &surf_inner);

        let mut card = MockCard {
            selected_df: Vec::new(),
            selected_ef: [0, 0],
            pin_verified: false,
            my_number: tlv(0x10, &tlv(0x01, b"123456789012")),
            basic_4,
            surface_ef0002,
            sign_cert: vec![0x30, 0x03, 0x01, 0x01, 0x00],
            fake_sig: vec![0xEE; 256],
        };

        let holder = Es256KeyPair::demo_holder_key();
        let passkey_jwk = Es256KeyPair::from_secret_bytes([9u8; 32]).unwrap().to_public_jwk();
        let payload = HolderPasskeyBindingPayload::new(
            &holder.to_public_jwk(),
            "docs.sorane.dev",
            "passkey-cred-1",
            passkey_jwk,
            1_700_000_000,
            "nonce-1",
        )
        .unwrap();
        let expected_di = sha256_digest_info(payload.to_canonical_json().as_bytes());
        assert_eq!(payload.digest_info_for_jpki_sign(), expected_di);

        let claims = read_mynumber_card(
            &mut card,
            Some("1234"),
            true,
            Some("SIGNPIN1"),
            Some(payload),
        )
        .unwrap();

        assert_eq!(claims.my_number.as_deref(), Some("123456789012"));
        assert_eq!(claims.name.as_deref(), Some("山田 太郎"));
        assert_eq!(claims.address.as_deref(), Some("東京都千代田区1-1"));
        assert_eq!(claims.birth_date.as_deref(), Some("19900101"));
        assert_eq!(claims.gender.as_deref(), Some("1"));
        assert!(claims.face_photo_b64u.is_some());
        assert_eq!(claims.face_photo_media_type.as_deref(), Some("image/jp2"));
        assert!(claims.surface_public_key_jwk.is_some());
        assert!(claims.surface_signature_b64u.is_some());
        assert!(claims.holder_binding_proof.is_some());
    }
}
